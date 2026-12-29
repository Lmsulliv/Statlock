//! The drain loop: fetch queued matches one at a time.
//!
//! What a failure costs depends on whose fault it is (docs/ingestion-spec.md):
//! - the match's fault (a real 4xx, or a 200 with an unusable body) spends one of its
//!   five attempts;
//! - ours (429) or the world's (5xx, timeout, no network) never does, or one bad night
//!   would mark good matches unavailable;
//! - "no replay salts yet" is nobody's fault. Such a match is deferred: retried hourly,
//!   after all other work, without spending attempts, and given up after 14 days.

use std::collections::BTreeSet;

use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::types::Value;
use rusqlite::{Connection, ErrorCode, params_from_iter};
use tracker::db::{placeholders, query_all};
use tracker::http::{BASE_URL, HttpGet, HttpResponse, archive_response, rate_limit_wait_s};
use tracker::time::{Clock, iso_to_unix, to_iso};

use crate::parse::{ParsedMatch, insert_match, parse_body};
use crate::{Error, Result};

const MAX_ATTEMPTS: i64 = 5;
const BACKOFF_BASE_S: f64 = 600.0;
const BACKOFF_CAP_S: f64 = 86_400.0;
const BACKOFF_JITTER_S: f64 = 30.0;
/// Flat retry after a 5xx, a timeout or a network error.
pub const TRANSIENT_RETRY_S: i64 = 300;
const DEFAULT_RATE_LIMIT_SLEEP_S: f64 = 300.0;
/// Transient failures in a row before the loop pauses (a circuit breaker: stop calling
/// a service that is clearly down).
const STRIKE_LIMIT: u32 = 5;
pub const STRIKE_PAUSE_S: f64 = 900.0;
/// Slow enough to stay in the background, yet a match parsed today is found today.
pub const DEFERRED_RETRY_S: i64 = 3_600;
/// A match still not parsed after this long is almost certainly deleted or private.
pub const MAX_DEFER_AGE_S: i64 = 14 * 24 * 3_600;
/// `last_error` of a match given up on after deferral. The nightly revive skips these.
pub const GAVE_UP_ERROR: &str = "not parsed (gave up)";

/// What became of one queued match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Fetched,
    /// The match's fault; retried after a growing backoff.
    Failed,
    /// Not parsed upstream yet; retried hourly.
    Deferred,
    /// Given up on.
    Unavailable,
    /// A 429. The queue row is untouched.
    RateLimited,
    /// A 5xx or no response; retried in five minutes.
    Transient,
}

/// Reloads heroes, items and ranks from the assets API.
pub type RefreshAssets = fn(&Connection, &dyn HttpGet, DateTime<Utc>) -> Result<()>;

/// The parts of a `DrainWorker` that tests replace.
pub struct DrainParts {
    /// Seconds added to each backoff.
    pub jitter: Box<dyn FnMut() -> f64>,
    pub refresh_assets: RefreshAssets,
}

impl Default for DrainParts {
    fn default() -> Self {
        DrainParts {
            jitter: Box::new(|| rand::random_range(0.0..BACKOFF_JITTER_S)),
            refresh_assets: refresh_not_available,
        }
    }
}

// TODO(integration): replace with `crate::maintenance::refresh_assets` once it exists.
// Until then a match with a new hero is stored with a placeholder name.
fn refresh_not_available(_conn: &Connection, _client: &dyn HttpGet, _now: DateTime<Utc>) -> Result<()> {
    tracing::warn!("asset refresh is not wired into the drain loop yet");
    Ok(())
}

pub struct DrainWorker<'a> {
    conn: &'a Connection,
    client: &'a dyn HttpGet,
    clock: &'a dyn Clock,
    parts: DrainParts,
    // These two are pacing, not progress, so they may live in memory: losing them in a
    // crash costs a few extra requests at most.
    transient_strikes: u32,
    assets_refreshed: bool,
}

/// The queue columns a step needs.
struct QueueRow {
    match_id: i64,
    attempts: i64,
    deferred_since: Option<String>,
    account_id: Option<i64>,
}

/// A row that is new, or failed with its retry due. Takes the current time.
const FRESH: &str = "(status = 'pending' OR (status = 'failed' AND next_retry_at <= ?))";

impl<'a> DrainWorker<'a> {
    pub fn new(conn: &'a Connection, client: &'a dyn HttpGet, clock: &'a dyn Clock) -> Self {
        Self::with_parts(conn, client, clock, DrainParts::default())
    }

    /// A worker with its random jitter and asset refresh supplied.
    pub fn with_parts(conn: &'a Connection, client: &'a dyn HttpGet, clock: &'a dyn Clock, parts: DrainParts) -> Self {
        DrainWorker { conn, client, clock, parts, transient_strikes: 0, assets_refreshed: false }
    }

    /// Transient failures since the last success or pause.
    pub fn transient_strikes(&self) -> u32 {
        self.transient_strikes
    }

    /// Process eligible matches until none remain or `max_steps` is reached. Returns the
    /// number of steps taken.
    pub fn drain(&mut self, max_steps: Option<usize>) -> Result<usize> {
        let mut steps = 0;
        while max_steps.is_none_or(|max| steps < max) && self.step()?.is_some() {
            steps += 1;
        }
        Ok(steps)
    }

    /// Process one eligible match, or None if nothing is eligible.
    pub fn step(&mut self) -> Result<Option<Outcome>> {
        let Some(row) = self.next_row()? else { return Ok(None) };
        let outcome = self.fetch_and_handle(&row)?;
        self.stamp_last_drained(&row)?;
        Ok(Some(outcome))
    }

    // ── Choosing a match ─────────────────────────────────────────────────────

    /// The match the next step would fetch.
    pub fn next_match_id(&self) -> Result<Option<i64>> {
        Ok(self.next_row()?.map(|row| row.match_id))
    }

    /// The first non-empty of four tiers: prioritized work, other fresh work (oldest
    /// discovery first), the backfill of a first import, deferred matches. Within an
    /// account the newest match goes first: it is what the user came for, and the oldest
    /// are the likeliest to have no replay salts.
    fn next_row(&self) -> Result<Option<QueueRow>> {
        let now = Value::from(to_iso(self.clock.now()));
        if let Some(row) = self.fair_pick(&format!("{FRESH} AND priority > 0"), std::slice::from_ref(&now))? {
            return Ok(Some(row));
        }
        let unprioritized = format!("{FRESH} AND priority = 0 ORDER BY discovered_at, match_id DESC");
        if let Some(row) = self.first_row(&unprioritized, std::slice::from_ref(&now))? {
            return Ok(Some(row));
        }
        if let Some(row) = self.fair_pick("status = 'backfill'", &[])? {
            return Ok(Some(row));
        }
        self.first_row("status = 'deferred' AND next_retry_at <= ? ORDER BY next_retry_at, match_id", &[now])
    }

    /// The first queue row for a WHERE condition, with an optional ORDER BY after it.
    fn first_row(&self, condition: &str, params: &[Value]) -> Result<Option<QueueRow>> {
        let sql = format!(
            "SELECT match_id, attempts, deferred_since, discovered_for_account
             FROM fetch_queue WHERE {condition} LIMIT 1"
        );
        let rows = query_all(self.conn, &sql, params, |row| {
            Ok(QueueRow {
                match_id: row.get(0)?,
                attempts: row.get::<_, Option<i64>>(1)?.unwrap_or(0),
                deferred_since: row.get(2)?,
                account_id: row.get(3)?,
            })
        })?;
        Ok(rows.into_iter().next())
    }

    /// Round-robin: of the accounts with rows matching `condition`, take the one served
    /// longest ago, then its newest match. Two bulk imports then alternate instead of
    /// the first starving the second. Never served is NULL, which sorts first.
    fn fair_pick(&self, condition: &str, params: &[Value]) -> Result<Option<QueueRow>> {
        let sql = format!(
            "SELECT fq.discovered_for_account
             FROM fetch_queue fq
             LEFT JOIN sync_state ss ON ss.account_id = fq.discovered_for_account
             WHERE {condition}
             GROUP BY fq.discovered_for_account
             ORDER BY ss.last_drained_at, fq.discovered_for_account
             LIMIT 1"
        );
        let accounts = query_all(self.conn, &sql, params, |row| row.get::<_, Option<i64>>(0))?;
        let Some(account_id) = accounts.first() else { return Ok(None) };
        let mut params = params.to_vec();
        params.push(Value::from(*account_id));
        // IS, not =, so that rows without an owner (NULL) match too.
        self.first_row(&format!("{condition} AND discovered_for_account IS ? ORDER BY match_id DESC"), &params)
    }

    /// Move the account's round-robin cursor. After every fetch, successful or not: what
    /// is being shared is requests, and a 404 spent one too.
    fn stamp_last_drained(&self, row: &QueueRow) -> Result<()> {
        if let Some(account_id) = row.account_id {
            self.conn.execute(
                "UPDATE sync_state SET last_drained_at = ? WHERE account_id = ?",
                (to_iso(self.clock.now()), account_id),
            )?;
        }
        Ok(())
    }

    // ── Fetching ─────────────────────────────────────────────────────────────

    fn fetch_and_handle(&mut self, row: &QueueRow) -> Result<Outcome> {
        let match_id = row.match_id;
        let url = format!("{BASE_URL}/v1/matches/{match_id}/metadata");
        let fetched_at = to_iso(self.clock.now());
        let response = match self.client.get(&url) {
            Ok(response) => response,
            Err(e) => {
                tracing::warn!("match {match_id}: network error ({e}) -> transient");
                return self.transient_failure(match_id, &fetched_at);
            }
        };
        if response.status == 200 {
            return self.handle_success(row, &url, &response.body, &fetched_at);
        }
        archive_response(self.conn, &url, response.status, &response.body, &fetched_at)?;
        match response.status {
            429 => Ok(self.rate_limited(match_id, &response)),
            500.. => {
                tracing::warn!("match {match_id}: HTTP {} -> transient", response.status);
                self.transient_failure(match_id, &fetched_at)
            }
            _ if is_not_parsed(&response) => self.defer(row, &fetched_at),
            status => self.match_fault(row, &format!("HTTP {status}"), &fetched_at),
        }
    }

    /// Store a 200. Its archive is matches.raw_json, so it is not archived a second time,
    /// unless the body turns out to be unusable and never gets there (hard rule 2).
    fn handle_success(&mut self, row: &QueueRow, url: &str, body: &str, fetched_at: &str) -> Result<Outcome> {
        match self.store(row.match_id, body, fetched_at) {
            Ok(()) => {
                self.transient_strikes = 0;
                tracing::info!("match {} pending -> fetched", row.match_id);
                Ok(Outcome::Fetched)
            }
            // Passing this on would end the pass with the row still pending, and the same
            // body would stop every later pass as well.
            Err(e) if is_bad_payload(&e) => {
                archive_response(self.conn, url, 200, body, fetched_at)?;
                let error: String = format!("bad payload: {e}").chars().take(200).collect();
                tracing::warn!("match {}: {error} -> fault", row.match_id);
                self.match_fault(row, &error, fetched_at)
            }
            Err(e) => Err(e),
        }
    }

    /// The match rows, any placeholder heroes and the queue status, in one transaction.
    fn store(&mut self, match_id: i64, body: &str, fetched_at: &str) -> Result<()> {
        let parsed = parse_body(self.conn, body, fetched_at)?;
        let unknown = self.unknown_heroes(&parsed)?;
        let tx = self.conn.unchecked_transaction()?;
        for hero_id in unknown {
            tx.execute(
                "INSERT OR IGNORE INTO heroes(hero_id, name, image_url, fetched_at) VALUES (?, ?, NULL, ?)",
                (hero_id, format!("Unknown hero {hero_id}"), fetched_at),
            )?;
        }
        insert_match(&tx, &parsed)?;
        tx.execute(
            "UPDATE fetch_queue SET status = 'fetched', last_attempt_at = ?, next_retry_at = NULL, last_error = NULL
             WHERE match_id = ?",
            (fetched_at, match_id),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The match's heroes that the heroes table lacks, which the foreign key would reject.
    /// A hero newer than the last nightly refresh is usual on patch days, so the assets
    /// are refreshed, but only once per run. Who is still unknown gets a placeholder row,
    /// which the next refresh renames.
    fn unknown_heroes(&mut self, parsed: &ParsedMatch<'_>) -> Result<BTreeSet<i64>> {
        let heroes: BTreeSet<i64> = parsed.players.iter().map(|player| player.hero_id).collect();
        let missing = self.missing_heroes(&heroes)?;
        if missing.is_empty() || self.assets_refreshed {
            return Ok(missing);
        }
        self.assets_refreshed = true;
        match (self.parts.refresh_assets)(self.conn, self.client, self.clock.now()) {
            Ok(()) => {}
            // Not this match's fault, so it is stored anyway.
            Err(e @ (Error::Network(_) | Error::Shape(_))) => {
                tracing::warn!("unknown-hero asset refresh failed ({e}); using placeholders");
            }
            Err(e) => return Err(e),
        }
        self.missing_heroes(&heroes)
    }

    fn missing_heroes(&self, heroes: &BTreeSet<i64>) -> Result<BTreeSet<i64>> {
        let sql = format!("SELECT hero_id FROM heroes WHERE hero_id IN ({})", placeholders(heroes.len()));
        let known: BTreeSet<i64> = self
            .conn
            .prepare(&sql)?
            .query_map(params_from_iter(heroes), |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(heroes - &known)
    }

    // ── Failures ─────────────────────────────────────────────────────────────

    /// Spend one attempt: retry later, or give up after the last one.
    fn match_fault(&mut self, row: &QueueRow, error: &str, fetched_at: &str) -> Result<Outcome> {
        let match_id = row.match_id;
        let attempts = row.attempts + 1;
        if attempts >= MAX_ATTEMPTS {
            self.conn.execute(
                "UPDATE fetch_queue SET status = 'unavailable', attempts = ?, last_attempt_at = ?, last_error = ?
                 WHERE match_id = ?",
                (attempts, fetched_at, error, match_id),
            )?;
            tracing::info!("match {match_id} -> unavailable (gave up after {attempts} attempts)");
            return Ok(Outcome::Unavailable);
        }
        let backoff_s = (BACKOFF_BASE_S * 2f64.powi(attempts as i32)).min(BACKOFF_CAP_S) + (self.parts.jitter)();
        let next_retry = self.after(backoff_s);
        self.conn.execute(
            "UPDATE fetch_queue SET status = 'failed', attempts = ?, last_attempt_at = ?, next_retry_at = ?,
                                    last_error = ?
             WHERE match_id = ?",
            (attempts, fetched_at, &next_retry, error, match_id),
        )?;
        tracing::info!("match {match_id} -> failed (attempt {attempts}, retry at {next_retry})");
        Ok(Outcome::Failed)
    }

    /// Not parsed upstream yet. `deferred_since` is set once, so the 14 days count from
    /// the first deferral.
    fn defer(&self, row: &QueueRow, fetched_at: &str) -> Result<Outcome> {
        let match_id = row.match_id;
        let deferred_since = row.deferred_since.as_deref().unwrap_or(fetched_at);
        if iso_to_unix(fetched_at)? - iso_to_unix(deferred_since)? >= MAX_DEFER_AGE_S {
            self.conn.execute(
                "UPDATE fetch_queue SET status = 'unavailable', deferred_since = ?, last_attempt_at = ?, last_error = ?
                 WHERE match_id = ?",
                (deferred_since, fetched_at, GAVE_UP_ERROR, match_id),
            )?;
            tracing::info!("match {match_id} -> unavailable (deferred past max age)");
            return Ok(Outcome::Unavailable);
        }
        let next_retry = self.after(DEFERRED_RETRY_S as f64);
        self.conn.execute(
            "UPDATE fetch_queue SET status = 'deferred', deferred_since = ?, last_attempt_at = ?, next_retry_at = ?,
                                    last_error = 'not parsed'
             WHERE match_id = ?",
            (deferred_since, fetched_at, &next_retry, match_id),
        )?;
        tracing::info!("match {match_id} -> deferred (not parsed yet, retry at {next_retry})");
        Ok(Outcome::Deferred)
    }

    /// Slow down. The queue row stays exactly as it was.
    fn rate_limited(&self, match_id: i64, response: &HttpResponse) -> Outcome {
        let wait_s = rate_limit_wait_s(response, DEFAULT_RATE_LIMIT_SLEEP_S);
        tracing::warn!("match {match_id}: HTTP 429, sleeping {wait_s:.0}s (row untouched)");
        self.clock.sleep(wait_s);
        Outcome::RateLimited
    }

    /// Retry in five minutes without spending an attempt, and pause after too many in a row.
    fn transient_failure(&mut self, match_id: i64, fetched_at: &str) -> Result<Outcome> {
        self.conn.execute(
            "UPDATE fetch_queue SET status = 'failed', last_attempt_at = ?, next_retry_at = ?, last_error = 'transient'
             WHERE match_id = ?",
            (fetched_at, self.after(TRANSIENT_RETRY_S as f64), match_id),
        )?;
        self.transient_strikes += 1;
        let strikes = self.transient_strikes;
        tracing::info!("match {match_id} -> failed (transient, strike {strikes}/{STRIKE_LIMIT}, attempts unchanged)");
        if strikes >= STRIKE_LIMIT {
            tracing::warn!("circuit breaker: {strikes} transient failures in a row, pausing {STRIKE_PAUSE_S}s");
            self.clock.sleep(STRIKE_PAUSE_S);
            self.transient_strikes = 0;
        }
        Ok(Outcome::Transient)
    }

    fn after(&self, seconds: f64) -> String {
        to_iso(self.clock.now() + TimeDelta::microseconds((seconds * 1e6).round() as i64))
    }
}

/// deadlock-api answers 400 with a body about replay "salts" when it has no data for a
/// match (docs/api-findings.md). Any other 400 is a real one.
fn is_not_parsed(response: &HttpResponse) -> bool {
    response.status == 400 && response.body.to_lowercase().contains("salts")
}

/// Whether the body is to blame: it has the wrong shape, or its rows break a constraint.
/// A locked or full database is not the match's fault.
fn is_bad_payload(error: &Error) -> bool {
    match error {
        Error::Shape(_) => true,
        Error::Db(rusqlite::Error::SqliteFailure(e, _)) => e.code == ErrorCode::ConstraintViolation,
        _ => false,
    }
}
