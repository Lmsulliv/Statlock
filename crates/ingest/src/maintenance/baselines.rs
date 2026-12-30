//! Global baselines: which era spans are due, and refreshing them.
//!
//! All spans share one snapshot that is updated in place, a call at a time and only on
//! success, so the newest snapshot is always complete for the read layer. A finished
//! span is recorded in `baseline_refresh_state`, so an interrupted rebuild carries on.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use rusqlite::Connection;
use tracker::http::HttpGet;
use tracker::time::{Clock, iso_to_unix, to_iso};

pub use super::baseline_calls::{BaselineCall, CallOutcome, Endpoint};
use super::{after, paused_until, set_worker_meta};
use crate::{Error, Result};

/// The era id of the all-time span. Not NULL, which would not deduplicate inside a
/// composite primary key.
pub const ALL_TIME_ERA_ID: i64 = 0;

/// Badges are fetched in decades: a narrower filter loses matches whose fractional
/// average badge falls between two edges (docs/api-findings.md, finding 6). The read
/// layer snaps badge ranges to these same edges.
pub const DECADE_BRACKETS: [(i64, i64); 12] = [
    (0, 9),
    (10, 19),
    (20, 29),
    (30, 39),
    (40, 49),
    (50, 59),
    (60, 69),
    (70, 79),
    (80, 89),
    (90, 99),
    (100, 109),
    (110, 116),
];

// How stale a span may get: the open era changes every day, a recently closed one only
// through late matches, an old one hardly at all.
pub const DAY_S: i64 = 24 * 3600;
pub const WEEKLY_S: i64 = 7 * DAY_S;
pub const MONTHLY_S: i64 = 30 * DAY_S;
pub const RECENTLY_CLOSED_S: i64 = 30 * DAY_S;

/// First wait after a failed call. An hour, because these queries time out under load
/// and stale baselines are not urgent.
pub const BASELINE_RETRY_BASE_S: f64 = 3600.0;
pub const BASELINE_RETRY_CAP_S: f64 = 86_400.0;
/// The pause after a 429 that names no time: the API's quota window.
pub const BASELINE_RATE_LIMIT_PAUSE_S: f64 = 3600.0;
/// Calls in a row without any response before a refresh stops. With no network, a span
/// of timeouts would only hold up the other loops.
const UNREACHABLE_LIMIT: u32 = 3;

/// One baseline time window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EraSpan {
    pub era_id: i64,
    pub min_unix: i64,
    pub max_unix: i64,
    /// The live era, which ends now.
    pub is_open: bool,
    /// When a finished era ended. None for the open era and the all-time span.
    pub closed_at: Option<i64>,
}

/// Every patch era, each ending where the next begins, plus the all-time span.
fn era_spans(conn: &Connection, now_unix: i64) -> Result<Vec<EraSpan>> {
    let eras: Vec<(i64, String)> = conn
        .prepare("SELECT era_id, started_at FROM patch_eras ORDER BY started_at")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut spans = Vec::with_capacity(eras.len() + 1);
    for (i, (era_id, started_at)) in eras.iter().enumerate() {
        let closed_at = eras.get(i + 1).map(|(_, next_start)| iso_to_unix(next_start)).transpose()?;
        spans.push(EraSpan {
            era_id: *era_id,
            min_unix: iso_to_unix(started_at)?,
            max_unix: closed_at.unwrap_or(now_unix),
            is_open: closed_at.is_none(),
            closed_at,
        });
    }
    spans.push(EraSpan { era_id: ALL_TIME_ERA_ID, min_unix: 0, max_unix: now_unix, is_open: false, closed_at: None });
    Ok(spans)
}

/// Whether a span is stale enough to fetch again. One never fetched always is.
pub fn refresh_due(span: &EraSpan, now_unix: i64, last_refreshed_unix: Option<i64>) -> bool {
    let Some(last) = last_refreshed_unix else { return true };
    let recently_closed = span.closed_at.is_some_and(|closed_at| now_unix - closed_at <= RECENTLY_CLOSED_S);
    let max_age_s = if span.is_open {
        DAY_S
    } else if recently_closed {
        WEEKLY_S
    } else {
        MONTHLY_S
    };
    now_unix - last >= max_age_s
}

fn due_spans(conn: &Connection, now_unix: i64) -> Result<Vec<EraSpan>> {
    let refreshed: BTreeMap<i64, String> = conn
        .prepare("SELECT era_id, last_refreshed_at FROM baseline_refresh_state")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut due = Vec::new();
    for span in era_spans(conn, now_unix)? {
        let last = refreshed.get(&span.era_id).map(|at| iso_to_unix(at)).transpose()?;
        if refresh_due(&span, now_unix, last) {
            due.push(span);
        }
    }
    Ok(due)
}

fn latest_snapshot_id(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    conn.query_row("SELECT MAX(snapshot_id) FROM baseline_snapshots", [], |row| row.get(0))
}

/// The snapshot to update. A database with no refresh state starts a new one, which the
/// spans then fill, since without that state all of them are due. One that is still
/// empty, because the first span never got an answer, is used again.
fn working_snapshot(conn: &Connection, fetched_at: &str) -> rusqlite::Result<i64> {
    let has_state: bool =
        conn.query_row("SELECT EXISTS (SELECT 1 FROM baseline_refresh_state)", [], |row| row.get(0))?;
    if let Some(snapshot_id) = latest_snapshot_id(conn)?
        && (has_state || is_empty_snapshot(conn, snapshot_id)?)
    {
        return Ok(snapshot_id);
    }
    conn.execute("INSERT INTO baseline_snapshots(fetched_at, notes) VALUES (?, 'staggered baselines')", [fetched_at])?;
    Ok(conn.last_insert_rowid())
}

fn is_empty_snapshot(conn: &Connection, snapshot_id: i64) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT NOT EXISTS (SELECT 1 FROM baseline_hero_matchups WHERE snapshot_id = ?1)
            AND NOT EXISTS (SELECT 1 FROM baseline_hero_item_stats WHERE snapshot_id = ?1)
            AND NOT EXISTS (SELECT 1 FROM baseline_hero_totals WHERE snapshot_id = ?1)",
        [snapshot_id],
        |row| row.get(0),
    )
}

/// Refresh the era spans that are due, at most `max_spans` of them (None = all).
/// Returns how many were refreshed: 0 when nothing is due or a 429 has baselines paused.
///
/// A span counts as refreshed even if some of its calls failed, because those are
/// retried on their own. A 429, or no network, leaves the span due, to start again.
pub fn refresh_baselines(
    conn: &Connection,
    client: &dyn HttpGet,
    clock: &dyn Clock,
    max_spans: Option<usize>,
) -> Result<usize> {
    let now = clock.now();
    if baselines_paused(conn, now)? {
        return Ok(0);
    }
    let mut due = due_spans(conn, now.timestamp())?;
    due.truncate(max_spans.unwrap_or(usize::MAX));
    if due.is_empty() {
        return Ok(0);
    }
    let fetched_at = to_iso(now);
    let snapshot_id = working_snapshot(conn, &fetched_at)?;

    let mut unreachable = 0;
    for (done, span) in due.iter().enumerate() {
        let calls = BaselineCall::all_for(*span);
        let mut succeeded = 0;
        for call in &calls {
            match call.fetch(conn, client, snapshot_id, clock)? {
                CallOutcome::Stored => succeeded += 1,
                CallOutcome::Failed => {}
                CallOutcome::RateLimited => return Ok(done),
                CallOutcome::Unreachable => {
                    unreachable += 1;
                    if unreachable >= UNREACHABLE_LIMIT {
                        tracing::warn!("baselines: {unreachable} calls in a row got no response, stopping");
                        return Ok(done);
                    }
                    continue;
                }
            }
            unreachable = 0;
        }
        conn.execute(
            "INSERT INTO baseline_refresh_state(era_id, last_refreshed_at) VALUES (?, ?)
             ON CONFLICT(era_id) DO UPDATE SET last_refreshed_at = excluded.last_refreshed_at",
            (span.era_id, &fetched_at),
        )?;
        tracing::info!(
            "baselines: era {} refreshed into snapshot {snapshot_id} ({succeeded}/{} calls succeeded)",
            span.era_id,
            calls.len(),
        );
    }
    Ok(due.len())
}

/// Repeat the failed calls whose wait is over, at most `max_calls` of them (None =
/// all). Returns how many were made: 0 when none is due or baselines are paused.
pub fn retry_failed_baselines(
    conn: &Connection,
    client: &dyn HttpGet,
    clock: &dyn Clock,
    max_calls: Option<usize>,
) -> Result<usize> {
    let now = clock.now();
    if baselines_paused(conn, now)? {
        return Ok(0);
    }
    let Some(snapshot_id) = latest_snapshot_id(conn)? else { return Ok(0) };
    // Editing the eras gives them new ids, so a failure for an old one is moot.
    conn.execute(
        "DELETE FROM baseline_fetch_failures
          WHERE era_id != ? AND era_id NOT IN (SELECT era_id FROM patch_eras)",
        [ALL_TIME_ERA_ID],
    )?;

    let mut attempted = 0;
    let mut recovered = 0;
    let mut unreachable = 0;
    for call in due_retries(conn, now, max_calls)? {
        match call.fetch(conn, client, snapshot_id, clock)? {
            CallOutcome::RateLimited => break,
            CallOutcome::Failed => unreachable = 0,
            CallOutcome::Unreachable => {
                unreachable += 1;
                if unreachable >= UNREACHABLE_LIMIT {
                    break;
                }
            }
            CallOutcome::Stored => {
                unreachable = 0;
                recovered += 1;
                // The API's baseline cache watches this stamp. The era's own
                // last_refreshed_at must not move: it decides when the era is due.
                set_worker_meta(conn, "last_baseline_retry_at", &to_iso(clock.now()))?;
            }
        }
        attempted += 1;
    }
    if attempted > 0 {
        tracing::info!("baselines: retried {attempted} failed call(s), {recovered} recovered");
    }
    Ok(attempted)
}

fn due_retries(conn: &Connection, now: DateTime<Utc>, max_calls: Option<usize>) -> Result<Vec<BaselineCall>> {
    let limit = max_calls.map_or(-1, |n| n as i64); // SQLite reads -1 as no limit
    let failures: Vec<(i64, String, i64, bool)> = conn
        .prepare(
            "SELECT era_id, endpoint, badge_min, same_lane FROM baseline_fetch_failures
              WHERE next_retry_at <= ? ORDER BY next_retry_at, era_id, badge_min LIMIT ?",
        )?
        .query_map((to_iso(now), limit), |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let spans = era_spans(conn, now.timestamp())?;
    failures
        .into_iter()
        .map(|(era_id, endpoint, badge_min, same_lane)| {
            let unknown = || Error::Shape(format!("baseline_fetch_failures: era {era_id}, endpoint {endpoint}"));
            Ok(BaselineCall {
                span: *spans.iter().find(|span| span.era_id == era_id).ok_or_else(unknown)?,
                endpoint: Endpoint::from_name(&endpoint).ok_or_else(unknown)?,
                badge_min,
                same_lane,
            })
        })
        .collect()
}

/// Stop all baseline calls for `wait_s`. Kept in the database, so that a restart does
/// not go back to a quota that is used up.
pub(super) fn pause_baselines(conn: &Connection, wait_s: f64, now: DateTime<Utc>) -> rusqlite::Result<()> {
    let until = to_iso(after(now, wait_s));
    set_worker_meta(conn, "baselines_paused_until", &until)?;
    tracing::warn!("baselines: HTTP 429, pausing baseline calls until {until}");
    Ok(())
}

fn baselines_paused(conn: &Connection, now: DateTime<Utc>) -> rusqlite::Result<bool> {
    paused_until(conn, "baselines_paused_until", now)
}
