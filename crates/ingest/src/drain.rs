//! The drain loop: fetch queued matches one at a time.
//!
//! What a failure costs depends on whose fault it is (docs/ingestion-spec.md):
//! - the match's fault (a real 4xx, or a 200 with an unusable body) spends one of its
//!   five attempts;
//! - ours (429) or the world's (5xx, timeout, no network) never does, or one bad night
//!   would mark good matches unavailable. Enough of those in a row pause the loop;
//! - "no replay salts yet" is nobody's fault. Such a match is deferred: retried hourly,
//!   after all other work, without spending attempts, and given up after 14 days.
//!
//! deadlock-api answers from its own store, or else asks Steam, which has a quota of a few
//! matches an hour. So every match is first looked up in the store only. The ones that are
//! not there are deferred too, and use the Steam quota in order of importance.
//!
//! A pause is a time in `worker_meta`, never a sleep: discovery, maintenance and
//! baselines go on meanwhile, and a restart doesn't forget it.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use rusqlite::types::Value;
use rusqlite::{Connection, params_from_iter};
use tracker::db::{placeholders, query_all};
use tracker::http::{BASE_URL, HttpGet, HttpResponse, archive_response, rate_limit_wait_s};
use tracker::time::{Clock, iso_to_unix, to_iso};

use crate::maintenance::{after, paused_until, set_worker_meta, worker_meta};
use crate::parse::{ParsedMatch, insert_match, parse_body};
use crate::{Error, Result};

const MAX_ATTEMPTS: i64 = 5;
const BACKOFF_BASE_S: f64 = 600.0;
const BACKOFF_CAP_S: f64 = 86_400.0;
const BACKOFF_JITTER_S: f64 = 30.0;
/// First retry after a 5xx, a timeout or a network error. It doubles up to the cap while
/// the same match keeps failing that way.
pub const TRANSIENT_RETRY_S: i64 = 300;
const TRANSIENT_CAP_S: f64 = 3_600.0;
const TRANSIENT_ERROR: &str = "transient";
/// The wait after a 429 that names no time: the API's quota window.
const RATE_LIMIT_WAIT_S: f64 = 3_600.0;
/// Added to a metadata URL: answer from deadlock-api's store, never ask Steam.
pub const STORED_ONLY: &str = "?disable_steam=true";
const NOT_STORED_ERROR: &str = "not stored";
/// How long after its discovery an urgent match is looked up in the store every hour while
/// Steam can't be asked: other players' uploads of a game mostly come soon after it.
const RECENT_S: f64 = 2.0 * 24.0 * 3_600.0;
const RATE_LIMITED_ERROR: &str = "rate limited";
/// `worker_meta` key: until when no call that may ask Steam is made.
const STEAM_QUOTA_KEY: &str = "steam_quota_paused_until";
/// `worker_meta` key: until when no metadata call is made at all.
const METADATA_KEY: &str = "metadata_paused_until";
/// Transient failures, or 429s, in a row before the loop pauses (a circuit breaker: stop
/// calling a service that is clearly down or refusing).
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
    /// Not in deadlock-api's store; waits for its turn to ask Steam.
    NotStored,
    /// Not parsed upstream yet; retried hourly.
    Deferred,
    /// Given up on.
    Unavailable,
    /// A 429; retried when the quota is back.
    RateLimited,
    /// A 5xx or no response; retried in five minutes, then less often.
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
            refresh_assets: crate::maintenance::refresh_assets,
        }
    }
}

pub struct DrainWorker<'a> {
    conn: &'a Connection,
    client: &'a dyn HttpGet,
    clock: &'a dyn Clock,
    parts: DrainParts,
    // These are pacing, not progress, so they may live in memory: losing them in a
    // crash costs a few extra requests at most.
    transient_strikes: u32,
    rate_limit_strikes: u32,
    assets_refreshed: bool,
}

/// Where a metadata call may look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Store,
    StoreThenSteam,
}

/// The queue columns a step needs.
struct QueueRow {
    match_id: i64,
    attempts: i64,
    deferred_since: Option<String>,
    account_id: Option<i64>,
    last_attempt_at: Option<String>,
    next_retry_at: Option<String>,
    last_error: Option<String>,
}

/// A row that is new, or failed with its retry due. Takes the current time.
const FRESH: &str = "(status = 'pending' OR (status = 'failed' AND next_retry_at <= ?))";

impl<'a> DrainWorker<'a> {
    pub fn new(conn: &'a Connection, client: &'a dyn HttpGet, clock: &'a dyn Clock) -> Self {
        Self::with_parts(conn, client, clock, DrainParts::default())
    }

    /// A worker with its random jitter and asset refresh supplied.
    pub fn with_parts(conn: &'a Connection, client: &'a dyn HttpGet, clock: &'a dyn Clock, parts: DrainParts) -> Self {
        DrainWorker { conn, client, clock, parts, transient_strikes: 0, rate_limit_strikes: 0, assets_refreshed: false }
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
        let Some((row, source)) = self.next_row()? else { return Ok(None) };
        let outcome = self.fetch_and_handle(&row, source)?;
        self.stamp_last_drained(&row)?;
        Ok(Some(outcome))
    }

    // ── Choosing a match ─────────────────────────────────────────────────────

    /// The match the next step would fetch.
    pub fn next_match_id(&self) -> Result<Option<i64>> {
        Ok(self.next_row()?.map(|(row, _)| row.match_id))
    }

    /// The first non-empty of these tiers, and where to look:
    /// 1. prioritized work, then other fresh work (oldest discovery first): the store;
    /// 2. deferred matches, unless Steam can't be asked: the store, then Steam;
    /// 3. recent deferred matches, if Steam can't be asked: the store;
    /// 4. the backfill of a first import: the store.
    ///
    /// Within an account the newest match goes first: it is what the user came for, and
    /// the oldest are the likeliest to have no replay salts.
    fn next_row(&self) -> Result<Option<(QueueRow, Source)>> {
        let time = self.clock.now();
        if paused_until(self.conn, METADATA_KEY, time)? {
            return Ok(None);
        }
        let now = Value::from(to_iso(time));
        if let Some(row) = self.fair_pick(&format!("{FRESH} AND priority > 0"), std::slice::from_ref(&now))? {
            return Ok(Some((row, Source::Store)));
        }
        let unprioritized = format!("{FRESH} AND priority = 0 ORDER BY discovered_at, match_id DESC");
        if let Some(row) = self.first_row(&unprioritized, std::slice::from_ref(&now))? {
            return Ok(Some((row, Source::Store)));
        }
        if paused_until(self.conn, STEAM_QUOTA_KEY, time)? {
            let recent = Value::from(to_iso(after(time, -RECENT_S)));
            let condition = "status = 'deferred' AND next_retry_at <= ? AND priority > 0 AND discovered_at >= ?
                             ORDER BY next_retry_at, match_id DESC";
            if let Some(row) = self.first_row(condition, &[now, recent])? {
                return Ok(Some((row, Source::Store)));
            }
        } else {
            // Those Steam has not refused yet come first. Behind them, the many old matches
            // it always refuses would use up the quota for days.
            let condition = "status = 'deferred' AND next_retry_at <= ?
                             ORDER BY deferred_since IS NOT NULL, priority DESC, next_retry_at, match_id DESC";
            if let Some(row) = self.first_row(condition, &[now])? {
                return Ok(Some((row, Source::StoreThenSteam)));
            }
        }
        Ok(self.fair_pick("status = 'backfill'", &[])?.map(|row| (row, Source::Store)))
    }

    /// The first queue row for a WHERE condition, with an optional ORDER BY after it.
    fn first_row(&self, condition: &str, params: &[Value]) -> Result<Option<QueueRow>> {
        let sql = format!(
            "SELECT match_id, attempts, deferred_since, discovered_for_account, last_attempt_at, next_retry_at, last_error
             FROM fetch_queue WHERE {condition} LIMIT 1"
        );
        let rows = query_all(self.conn, &sql, params, |row| {
            Ok(QueueRow {
                match_id: row.get(0)?,
                attempts: row.get::<_, Option<i64>>(1)?.unwrap_or(0),
                deferred_since: row.get(2)?,
                account_id: row.get(3)?,
                last_attempt_at: row.get(4)?,
                next_retry_at: row.get(5)?,
                last_error: row.get(6)?,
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

    fn fetch_and_handle(&mut self, row: &QueueRow, source: Source) -> Result<Outcome> {
        let match_id = row.match_id;
        let ask_steam = source == Source::StoreThenSteam;
        let url = format!("{BASE_URL}/v1/matches/{match_id}/metadata{}", if ask_steam { "" } else { STORED_ONLY });
        let fetched_at = to_iso(self.clock.now());
        let response = match self.client.get(&url) {
            Ok(response) => response,
            Err(e) => {
                tracing::warn!("match {match_id}: network error ({e}) -> transient");
                if ask_steam {
                    return self.steam_unavailable(row, TRANSIENT_ERROR, TRANSIENT_RETRY_S as f64, &fetched_at);
                }
                return self.transient_failure(row, 0.0, &fetched_at);
            }
        };
        // Any answer but a 5xx shows that the service is up.
        if response.status < 500 {
            self.transient_strikes = 0;
        }
        if response.status != 429 {
            self.rate_limit_strikes = 0;
        }
        if response.status == 200 {
            return self.handle_success(row, &url, &response.body, &fetched_at);
        }
        archive_response(self.conn, &url, response.status, &response.body, &fetched_at)?;
        match response.status {
            429 if ask_steam => {
                self.steam_unavailable(row, RATE_LIMITED_ERROR, quota_wait_s(&response), &fetched_at)?;
                Ok(Outcome::RateLimited)
            }
            429 => self.rate_limited(row, &response, &fetched_at),
            500.. if ask_steam => {
                let wait_s = rate_limit_wait_s(&response, 0.0).max(TRANSIENT_RETRY_S as f64);
                self.steam_unavailable(row, TRANSIENT_ERROR, wait_s, &fetched_at)
            }
            500.. => {
                tracing::warn!("match {match_id}: HTTP {} -> transient", response.status);
                self.transient_failure(row, rate_limit_wait_s(&response, 0.0), &fetched_at)
            }
            // Whatever the store says, Steam has the last word.
            _ if !ask_steam => self.not_stored(row, &fetched_at),
            _ if is_not_parsed(&response) => self.defer(row, &fetched_at),
            status => self.match_fault(row, &format!("HTTP {status}"), &fetched_at),
        }
    }

    /// Store a 200. Its archive is matches.raw_json, so it is not archived a second time,
    /// unless the body turns out to be unusable and never gets there (hard rule 2).
    fn handle_success(&mut self, row: &QueueRow, url: &str, body: &str, fetched_at: &str) -> Result<Outcome> {
        match self.store(row.match_id, body, fetched_at) {
            Ok(()) => {
                tracing::info!("match {} pending -> fetched", row.match_id);
                Ok(Outcome::Fetched)
            }
            // Passing this on would end the pass with the row still pending, and the same
            // body would stop every later pass as well.
            Err(e) if e.is_bad_data() => {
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
            Err(e) if matches!(e, Error::Network(_)) || e.is_bad_data() => {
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

    /// Not in the store. It waits for its turn to ask Steam, or for the next look-up.
    /// `deferred_since` stays unset: the 14 days start when Steam has said no.
    fn not_stored(&self, row: &QueueRow, fetched_at: &str) -> Result<Outcome> {
        let now = to_iso(self.clock.now());
        let steam_back = worker_meta(self.conn, STEAM_QUOTA_KEY)?.unwrap_or_default();
        // Its turn may come as soon as Steam can be asked. Text order is time order.
        let next_try = steam_back.max(now).min(self.after(DEFERRED_RETRY_S as f64));
        self.set_deferred(row, &next_try, NOT_STORED_ERROR, fetched_at)?;
        tracing::info!("match {} -> deferred (not stored, next try at {next_try})", row.match_id);
        Ok(Outcome::NotStored)
    }

    /// The Steam quota is used up, or Steam is in trouble. Nobody asks it for `wait_s`;
    /// look-ups in the store go on.
    fn steam_unavailable(&self, row: &QueueRow, error: &str, wait_s: f64, fetched_at: &str) -> Result<Outcome> {
        let until = self.after(wait_s);
        // A used up quota says nothing about this match. Any other failure might be about it,
        // so it waits an hour at least, or it could be first in line every time.
        let match_wait_s = if error == RATE_LIMITED_ERROR { wait_s } else { wait_s.max(DEFERRED_RETRY_S as f64) };
        self.set_deferred(row, &self.after(match_wait_s), error, fetched_at)?;
        set_worker_meta(self.conn, STEAM_QUOTA_KEY, &until)?;
        tracing::warn!("match {}: Steam unavailable ({error}), not asking until {until}", row.match_id);
        Ok(Outcome::Transient)
    }

    fn set_deferred(&self, row: &QueueRow, next_try: &str, error: &str, fetched_at: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE fetch_queue SET status = 'deferred', last_attempt_at = ?, next_retry_at = ?, last_error = ?
             WHERE match_id = ?",
            (fetched_at, next_try, error, row.match_id),
        )?;
        Ok(())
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

    /// A 429 for a look-up in the store, which has a generous limit of its own. Retry when
    /// it is back, without spending an attempt. Too many in a row pause the loop.
    fn rate_limited(&mut self, row: &QueueRow, response: &HttpResponse, fetched_at: &str) -> Result<Outcome> {
        let match_id = row.match_id;
        let until = self.after(quota_wait_s(response));
        self.conn.execute(
            "UPDATE fetch_queue SET status = CASE status WHEN 'deferred' THEN 'deferred' ELSE 'failed' END,
                                    last_attempt_at = ?, next_retry_at = ?, last_error = ?
             WHERE match_id = ?",
            (fetched_at, &until, RATE_LIMITED_ERROR, match_id),
        )?;
        tracing::warn!("match {match_id}: HTTP 429, retry at {until} (attempts unchanged)");
        self.rate_limit_strikes += 1;
        if self.rate_limit_strikes >= STRIKE_LIMIT {
            tracing::warn!("{STRIKE_LIMIT} HTTP 429s in a row, pausing metadata calls until {until}");
            set_worker_meta(self.conn, METADATA_KEY, &until)?;
            self.rate_limit_strikes = 0;
        }
        Ok(Outcome::RateLimited)
    }

    /// Retry without spending an attempt, no sooner than the server asks. Too many in a
    /// row pause the loop.
    fn transient_failure(&mut self, row: &QueueRow, asked_wait_s: f64, fetched_at: &str) -> Result<Outcome> {
        let match_id = row.match_id;
        let next_retry = self.after(transient_backoff_s(row)?.max(asked_wait_s));
        self.conn.execute(
            "UPDATE fetch_queue SET status = 'failed', last_attempt_at = ?, next_retry_at = ?, last_error = ?
             WHERE match_id = ?",
            (fetched_at, &next_retry, TRANSIENT_ERROR, match_id),
        )?;
        self.transient_strikes += 1;
        let strikes = self.transient_strikes;
        tracing::info!(
            "match {match_id} -> failed (transient, strike {strikes}/{STRIKE_LIMIT}, retry at {next_retry}, \
             attempts unchanged)"
        );
        if strikes >= STRIKE_LIMIT {
            let until = self.after(STRIKE_PAUSE_S);
            tracing::warn!("circuit breaker: {strikes} transient failures in a row, pausing metadata until {until}");
            set_worker_meta(self.conn, METADATA_KEY, &until)?;
            self.transient_strikes = 0;
        }
        Ok(Outcome::Transient)
    }

    fn after(&self, seconds: f64) -> String {
        to_iso(after(self.clock.now(), seconds))
    }
}

/// deadlock-api answers 400, or since 2026-06-29 also 404, with a body about replay "salts"
/// when it has no data for a match (docs/api-findings.md). Any other 4xx is a real one.
fn is_not_parsed(response: &HttpResponse) -> bool {
    matches!(response.status, 400 | 404) && response.body.to_lowercase().contains("salts")
}

/// Seconds until the quota behind a 429 is back.
///
/// Refused calls count against the per-IP quota, this one too, so its countdown is not
/// enough: retrying when it ended kept the quota used up for days (docs/api-findings.md).
/// Only a whole quiet window clears it. Everyone shares the "Global" one, so there the
/// server's own time is the best guess.
fn quota_wait_s(response: &HttpResponse) -> f64 {
    let window_s = || {
        let body: serde_json::Value = serde_json::from_str(&response.body).ok()?;
        let error = body.get("error")?;
        if error.get("type")? != "IP" {
            return None;
        }
        error.get("quota")?.get("period")?.as_f64()
    };
    rate_limit_wait_s(response, RATE_LIMIT_WAIT_S).max(window_s().unwrap_or(0.0))
}

/// Twice the wait before, if this match's last answer was a transient failure too.
fn transient_backoff_s(row: &QueueRow) -> Result<f64> {
    let first = TRANSIENT_RETRY_S as f64;
    let (Some(TRANSIENT_ERROR), Some(tried), Some(retry)) =
        (row.last_error.as_deref(), &row.last_attempt_at, &row.next_retry_at)
    else {
        return Ok(first);
    };
    let waited = iso_to_unix(retry)? - iso_to_unix(tried)?;
    Ok((waited as f64 * 2.0).clamp(first, TRANSIENT_CAP_S))
}
