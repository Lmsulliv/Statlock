//! Nightly maintenance: second chances for unavailable matches, reference data,
//! personas and era candidates. The expensive baseline refresh lives in `baselines`
//! and runs in the daemon's idle gaps instead (docs/ingestion-spec.md, Loop 3).

pub mod archive;
mod baseline_calls;
pub mod baselines;

use std::collections::BTreeMap;

use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;
use tracker::config::Config;
use tracker::http::{BASE_URL, HttpGet, archive_response};
use tracker::reference::{load_abilities, load_heroes, load_items, load_ranks};
use tracker::time::{Clock, to_iso};

use crate::drain::GAVE_UP_ERROR;
use crate::eras::detect_era_candidates;
use crate::personas::refresh_personas_if_configured;
use crate::{Error, Result};

pub const REQUEUE_WINDOW_S: i64 = 24 * 3600;
/// How often matches that were given up on get another chance.
pub const MONTHLY_REVIVE_S: i64 = 30 * 24 * 3600;

/// Re-queue unavailable matches last tried over 24 h ago: Valve releases old match
/// reports in batches, so yesterday's failure may work today.
///
/// Given-up matches are left out. Their old `deferred_since` would send them straight
/// back to unavailable, wasting a request each night; see `revive_gave_up`.
pub fn revive_unavailable(conn: &Connection, now: DateTime<Utc>) -> Result<usize> {
    let cutoff = to_iso(now - TimeDelta::seconds(REQUEUE_WINDOW_S));
    // COALESCE because `NULL != x` is NULL, which would drop every row without an error.
    let revived = conn.execute(
        "UPDATE fetch_queue SET status = 'pending', attempts = 0, next_retry_at = NULL
          WHERE status = 'unavailable' AND last_attempt_at < ?
            AND COALESCE(last_error, '') != ?",
        (cutoff, GAVE_UP_ERROR),
    )?;
    if revived > 0 {
        tracing::info!("maintenance: revived {revived} unavailable match(es)");
    }
    Ok(revived)
}

/// Monthly second chance for given-up matches. Clearing `deferred_since` is the point:
/// it restarts the patient deferral clock. Returns 0 when it is not due yet.
pub fn revive_gave_up(conn: &Connection, now: DateTime<Utc>) -> Result<usize> {
    let due_at = to_iso(now - TimeDelta::seconds(MONTHLY_REVIVE_S));
    if worker_meta(conn, "last_gave_up_revive_at")?.is_some_and(|last_run| last_run >= due_at) {
        return Ok(0);
    }
    let tx = conn.unchecked_transaction()?;
    let revived = tx.execute(
        "UPDATE fetch_queue
            SET status = 'pending', attempts = 0, next_retry_at = NULL,
                deferred_since = NULL, last_error = NULL
          WHERE status = 'unavailable' AND last_error = ?",
        [GAVE_UP_ERROR],
    )?;
    set_worker_meta(&tx, "last_gave_up_revive_at", &to_iso(now))?;
    tx.commit()?;
    if revived > 0 {
        tracing::info!("maintenance: monthly pass revived {revived} gave-up match(es)");
    }
    Ok(revived)
}

/// Delete every expired login session. A session is otherwise only removed when its
/// own token is presented again, so abandoned ones would stay forever.
pub fn delete_expired_sessions(conn: &Connection, now: DateTime<Utc>) -> rusqlite::Result<usize> {
    conn.execute("DELETE FROM sessions WHERE expires_at <= ?", [to_iso(now)])
}

/// Let SQLite count the rows behind its indexes again where tables have grown a lot, so
/// that its query planner picks the right one. 0x2 runs the counting, 0x10 samples large
/// tables instead of reading them whole (a third of a second on the real database), and
/// 0x10000 looks at every table and not only those this connection has used.
pub fn refresh_planner_statistics(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("PRAGMA optimize = 0x10012")
}

/// A value the worker keeps between runs.
pub(crate) fn worker_meta(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM worker_meta WHERE key = ?", [key], |row| row.get(0)).optional()
}

pub(crate) fn set_worker_meta(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO worker_meta(key, value) VALUES(?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (key, value),
    )?;
    Ok(())
}

/// Whether the pause kept under `key` is still on. Pauses live in the database, so that a
/// restart does not go back to a quota that is used up.
pub(crate) fn paused_until(conn: &Connection, key: &str, now: DateTime<Utc>) -> rusqlite::Result<bool> {
    Ok(worker_meta(conn, key)?.is_some_and(|until| to_iso(now) < until))
}

/// `seconds` after `now`, limited to 30 days so that no value a server sends can
/// overflow a date.
pub(crate) fn after(now: DateTime<Utc>, seconds: f64) -> DateTime<Utc> {
    now + TimeDelta::microseconds((seconds.min(MONTHLY_REVIVE_S as f64) * 1e6).round() as i64)
}

type Loader = fn(&Connection, &[Value], &str) -> rusqlite::Result<()>;

/// Each assets endpoint and what is loaded from it. Items and abilities share a response.
const ASSETS: [(&str, &[Loader]); 3] =
    [("heroes", &[load_heroes]), ("items", &[load_items, load_abilities]), ("ranks", &[load_ranks])];

/// Reload heroes, items, abilities and ranks from the assets API, archiving each answer
/// first. An endpoint that fails, or sends something unusable, keeps its old rows until
/// tomorrow and does not hold up the others, unlike in the `statlock refresh-assets` command, where
/// somebody is there to read the failure.
pub fn refresh_assets(conn: &Connection, client: &dyn HttpGet, now: DateTime<Utc>) -> Result<()> {
    let fetched_at = to_iso(now);
    for (what, loaders) in ASSETS {
        let url = format!("{BASE_URL}/v1/assets/{what}");
        let response = match client.get(&url) {
            Ok(response) => response,
            Err(e) => {
                tracing::warn!("assets: {what} network error ({e})");
                continue;
            }
        };
        archive_response(conn, &url, response.status, &response.body, &fetched_at)?;
        if response.status != 200 {
            tracing::warn!("assets: {what} HTTP {}", response.status);
            continue;
        }
        match load_assets(conn, &response.body, loaders, &fetched_at) {
            Err(e) if e.is_bad_data() => tracing::warn!("assets: {what} unusable 200 body ({e})"),
            result => result?,
        }
    }
    Ok(())
}

fn load_assets(conn: &Connection, body: &str, loaders: &[Loader], fetched_at: &str) -> Result<()> {
    let rows: Vec<Value> = serde_json::from_str(body).map_err(|e| Error::Shape(e.to_string()))?;
    for load in loaders {
        load(conn, &rows, fetched_at)?;
    }
    Ok(())
}

/// What one maintenance run did, and the queue it left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaintenanceSummary {
    pub revived: usize,
    pub revived_gave_up: usize,
    pub expired_sessions: usize,
    pub era_candidates: usize,
    pub personas: usize,
    /// Rows per fetch_queue status.
    pub queue: BTreeMap<String, i64>,
}

impl MaintenanceSummary {
    fn queued(&self, status: &str) -> i64 {
        self.queue.get(status).copied().unwrap_or(0)
    }

    fn log(&self) {
        tracing::info!(
            "maintenance summary: fetched {}, failed {}, backfill {}, deferred {}, unavailable {}, \
             queue depth {}, revived {} (+{} gave-up), new era candidates {}, personas {}, expired sessions {}",
            self.queued("fetched"),
            self.queued("failed"),
            self.queued("backfill"),
            self.queued("deferred"),
            self.queued("unavailable"),
            queue_depth(&self.queue),
            self.revived,
            self.revived_gave_up,
            self.era_candidates,
            self.personas,
            self.expired_sessions,
        );
    }
}

/// Rows per fetch_queue status.
pub fn queue_counts(conn: &Connection) -> rusqlite::Result<BTreeMap<String, i64>> {
    conn.prepare("SELECT status, COUNT(*) FROM fetch_queue GROUP BY status")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect()
}

/// The fresh backlog a user is waiting on. Backfill and deferred rows are background
/// work and do not count.
pub fn queue_depth(counts: &BTreeMap<String, i64>) -> i64 {
    ["pending", "failed"].iter().filter_map(|status| counts.get(*status)).sum()
}

/// The nightly job without the baselines. A step that fails is logged and left for
/// tomorrow. Stopping there would start the whole job again on every pass, and nothing
/// else would run until the cause was gone.
pub fn run_fast_maintenance(
    conn: &Connection,
    client: &dyn HttpGet,
    config: &Config,
    clock: &dyn Clock,
) -> Result<MaintenanceSummary> {
    let revived = or_tomorrow("revive", revive_unavailable(conn, clock.now()));
    let revived_gave_up = or_tomorrow("monthly revive", revive_gave_up(conn, clock.now()));
    let expired_sessions =
        or_tomorrow("expired sessions", delete_expired_sessions(conn, clock.now()).map_err(Error::from));
    or_tomorrow("assets", refresh_assets(conn, client, clock.now()));
    let personas = or_tomorrow("personas", refresh_personas_if_configured(conn, config, clock.now()));
    let era_candidates = or_tomorrow("era candidates", detect_era_candidates(conn, client, clock.now()));
    or_tomorrow("planner statistics", refresh_planner_statistics(conn).map_err(Error::from));
    let queue = queue_counts(conn)?;
    set_worker_meta(conn, "last_maintenance_at", &to_iso(clock.now()))?;

    let summary = MaintenanceSummary { revived, revived_gave_up, expired_sessions, era_candidates, personas, queue };
    summary.log();
    Ok(summary)
}

fn or_tomorrow<T: Default>(step: &str, result: Result<T>) -> T {
    result.unwrap_or_else(|e| {
        tracing::error!("maintenance: {step} failed ({e}); trying again tomorrow");
        T::default()
    })
}
