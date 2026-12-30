//! How the three loops run: once and exit, or as a daemon.
//!
//! All progress lives in SQLite, so both shapes are the same code, and killing either
//! at any moment loses nothing: the next start carries on from the database.

use std::panic::{AssertUnwindSafe, catch_unwind};

use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::Connection;
use tracker::config::Config;
use tracker::http::{HttpGet, HttpResponse, NetworkError};
use tracker::paths::worker_heartbeat_path;
use tracker::time::{Clock, to_iso};

use crate::Result;
use crate::discovery::{discover_account, discover_all, discover_due};
use crate::drain::DrainWorker;
use crate::maintenance::baselines::{refresh_baselines, retry_failed_baselines};
use crate::maintenance::{run_fast_maintenance, worker_meta};

const MAINTENANCE_INTERVAL_S: i64 = 24 * 3600;
pub const IDLE_SLEEP_S: f64 = 60.0;
/// The daemon's pause after an iteration that failed unexpectedly.
pub const UNEXPECTED_ERROR_SLEEP_S: f64 = 30.0;
/// Failed baseline calls repeated in one idle pass: about a minute's worth.
const BASELINE_RETRY_CHUNK: usize = 12;

pub fn maintenance_due(conn: &Connection, now: DateTime<Utc>) -> Result<bool> {
    let cutoff = to_iso(now - TimeDelta::seconds(MAINTENANCE_INTERVAL_S));
    Ok(worker_meta(conn, "last_maintenance_at")?.is_none_or(|last_run| last_run < cutoff))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunSummary {
    pub discovered: i64,
    pub drained: usize,
}

/// Catch up and exit: maintenance if due, discovery for everyone, drain until nothing
/// is eligible, then baselines.
///
/// Baselines go last because they share an hourly quota with match-history: run first,
/// they left discovery nothing but 429s. They are checked on every run, so a rebuild
/// that a 429 cut short carries on next time.
pub fn run_once(conn: &Connection, client: &dyn HttpGet, config: &Config, clock: &dyn Clock) -> Result<RunSummary> {
    if maintenance_due(conn, clock.now())? {
        tracing::info!("run-once: maintenance is due");
        run_fast_maintenance(conn, client, config, clock)?;
    }
    let discovered = discover_all(conn, client, clock)?.values().sum();
    let drained = DrainWorker::new(conn, client, clock).drain(None)?;
    refresh_baselines(conn, client, clock, None)?;
    retry_failed_baselines(conn, client, clock, None)?;
    tracing::info!("run-once: discovered {discovered}, drained {drained}");
    Ok(RunSummary { discovered, drained })
}

/// Run every loop until the process is stopped, or for `max_iterations`.
pub fn run_daemon(
    conn: &Connection,
    client: &dyn HttpGet,
    config: &Config,
    clock: &dyn Clock,
    max_iterations: Option<u64>,
) -> Result<()> {
    let client = &Beating { client, config, clock };
    let mut worker = DrainWorker::new(conn, client, clock);
    let mut iterations = 0;
    tracing::info!("daemon started");
    while max_iterations.is_none_or(|max| iterations < max) {
        iterations += 1;
        touch_heartbeat(config, clock.now());
        // One bad iteration must not stop ingestion until somebody notices. A panic is
        // caught like an error because a restart would only meet the same match again.
        // AssertUnwindSafe holds: a pass keeps its state in the database, and an open
        // transaction rolls back as the panic unwinds.
        let failure = match catch_unwind(AssertUnwindSafe(|| run_pass(conn, client, config, clock, &mut worker))) {
            Ok(Ok(())) => continue,
            Ok(Err(e)) => e.to_string(),
            Err(_) => "it panicked".to_string(),
        };
        tracing::error!("daemon iteration failed ({failure}); backing off {UNEXPECTED_ERROR_SLEEP_S}s");
        // Sleeping on an open transaction would block every API write for the whole pause.
        if !conn.is_autocommit() {
            conn.execute_batch("ROLLBACK")?;
        }
        clock.sleep(UNEXPECTED_ERROR_SLEEP_S);
    }
    Ok(())
}

/// A client that renews the heartbeat before every request. One iteration can take dozens
/// of slow requests, far longer than the healthcheck waits.
struct Beating<'a> {
    client: &'a dyn HttpGet,
    config: &'a Config,
    clock: &'a dyn Clock,
}

impl HttpGet for Beating<'_> {
    fn get(&self, url: &str) -> std::result::Result<HttpResponse, NetworkError> {
        touch_heartbeat(self.config, self.clock.now());
        self.client.get(url)
    }
}

/// One daemon iteration: whatever is due, then one step of draining.
fn run_pass(
    conn: &Connection,
    client: &dyn HttpGet,
    config: &Config,
    clock: &dyn Clock,
    worker: &mut DrainWorker<'_>,
) -> Result<()> {
    if maintenance_due(conn, clock.now())? {
        run_fast_maintenance(conn, client, config, clock)?;
    }
    // Every pass, so a refresh asked for on the website is picked up on the next one.
    // It costs one small query when no account is due.
    discover_due(conn, client, clock)?;
    // A new account gets its first import at once instead of waiting for a schedule.
    for account_id in never_synced_accounts(conn, clock.now())? {
        discover_account(conn, client, account_id, clock.now())?;
    }
    if worker.step()?.is_some() {
        return Ok(());
    }
    // Nothing to drain. Fill the gap with one baseline span, or failing that some
    // retries, then look for new work again before doing more.
    if refresh_baselines(conn, client, clock, Some(1))? == 0
        && retry_failed_baselines(conn, client, clock, Some(BASELINE_RETRY_CHUNK))? == 0
    {
        clock.sleep(IDLE_SLEEP_S);
    }
    Ok(())
}

/// Accounts without a first import, unless a failed one is waiting for its next try. The
/// LEFT JOIN also finds an account without a sync_state row.
fn never_synced_accounts(conn: &Connection, now: DateTime<Utc>) -> rusqlite::Result<Vec<i64>> {
    conn.prepare_cached(
        "SELECT ta.account_id FROM tracked_accounts ta
           LEFT JOIN sync_state ss ON ss.account_id = ta.account_id
          WHERE ss.last_synced_at IS NULL
            AND (ss.next_discovery_at IS NULL OR ss.next_discovery_at <= ?)",
    )?
    .query_map([to_iso(now)], |row| row.get(0))?
    .collect()
}

/// Update the file the container healthcheck looks at. It reveals a daemon that is
/// running but stuck, which restarting on a crash never would. Best effort: failing to
/// write it is no reason to stop ingesting.
fn touch_heartbeat(config: &Config, now: DateTime<Utc>) {
    let path = worker_heartbeat_path(config);
    let written = std::fs::create_dir_all(&config.state_dir).and_then(|()| std::fs::write(&path, to_iso(now)));
    if let Err(e) = written {
        tracing::warn!("could not write the worker heartbeat {}: {e}", path.display());
    }
}
