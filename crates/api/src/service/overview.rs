//! The Overview, the worker's status, and the era timeline.

use std::collections::BTreeMap;

use chrono::TimeDelta;
use rusqlite::ErrorCode;
use serde::Serialize;
use tracker::time::to_iso;

use super::accounts::AnalysisState;
use super::common::SOURCE_SUMMARY;
use super::ranks::{RankTimeline, rank_timeline};
use super::scoping::resolved;
use crate::queries::overview::{self as rows, EraCandidate, RecentRow};
use crate::queries::{Era, accounts as account_rows};
use crate::scope::Scope;
use crate::{Ctx, Error, Result, queries};

/// How old an account's last discovery may be before viewing it asks for a new one. The
/// worker checks active accounts this often anyway.
pub const STALE_DISCOVERY_S: i64 = 30 * 60;

const RECENT_MATCHES: i64 = 10;

// ── Sync status ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SyncStatus {
    pub queue: BTreeMap<String, i64>,
    /// Matches a user is waiting for. The backfill of an old history and the matches not
    /// yet parsed upstream are background work, so they don't count.
    pub queue_depth: i64,
    pub fetched: i64,
    pub backfill: i64,
    pub unavailable: i64,
    pub last_discovery_at: Option<String>,
    pub last_maintenance_at: Option<String>,
    pub pending_era_candidates: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<&'static str>,
}

pub fn sync_status(ctx: &Ctx<'_>) -> Result<SyncStatus> {
    let queue = rows::queue_counts(ctx.conn)?;
    let count = |status: &str| queue.get(status).copied().unwrap_or(0);
    Ok(SyncStatus {
        queue_depth: count("pending") + count("failed"),
        fetched: count("fetched"),
        backfill: count("backfill"),
        unavailable: count("unavailable"),
        last_discovery_at: rows::last_discovery_at(ctx.conn)?,
        last_maintenance_at: rows::last_maintenance_at(ctx.conn)?,
        pending_era_candidates: rows::pending_candidate_count(ctx.conn)?,
        message: queue.is_empty().then_some("Nothing queued yet. Add an account and run the worker."),
        queue,
    })
}

/// Ask the worker to check an account that was last checked a while ago, so coming back
/// after some days doesn't show old data. This only files a row; the web server never
/// calls the rate-limited API. A never-synced account needs no request, since the worker
/// imports it as soon as it can.
///
/// If another connection keeps the write lock past the busy timeout, the request is
/// skipped: it must not fail the page that triggered it, and the next view files it.
pub fn maybe_request_discovery(ctx: &Ctx<'_>, account_id: i64) -> Result<()> {
    let Some(last_synced_at) = account_rows::sync_info(ctx.conn, account_id)?.last_synced_at else {
        return Ok(());
    };
    if last_synced_at >= to_iso(ctx.now - TimeDelta::seconds(STALE_DISCOVERY_S)) {
        return Ok(());
    }
    match account_rows::file_discovery_request(ctx.conn, account_id, &to_iso(ctx.now)) {
        Err(e) if e.sqlite_error_code() == Some(ErrorCode::DatabaseBusy) => {
            tracing::warn!("discovery request for account {account_id} skipped: database is locked");
            Ok(())
        }
        other => Ok(other?),
    }
}

// ── Overview ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RecentMatch {
    pub match_id: i64,
    pub hero_id: Option<i64>,
    pub hero_name: String,
    pub image_url: Option<String>,
    pub won: bool,
    pub kills: Option<i64>,
    pub deaths: Option<i64>,
    pub assists: Option<i64>,
    pub net_worth: Option<i64>,
    pub start_time: String,
    pub game_mode: Option<String>,
    pub source: String,
    pub analysis_state: AnalysisState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Overview {
    pub account_id: Option<i64>,
    #[serde(flatten)]
    pub timeline: RankTimeline,
    pub last_matches: Vec<RecentMatch>,
    pub sync: SyncStatus,
    /// Whether any recent match is still only a discovery summary.
    pub provisional: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<&'static str>,
}

/// `nudge` off means this read must not write, which the public player page asks for.
pub fn overview(ctx: &Ctx<'_>, scope: &Scope, nudge: bool) -> Result<Overview> {
    let sync = sync_status(ctx)?;
    let Some(account_id) = resolved(ctx, scope)?.and_then(|scope| scope.account_id) else {
        return Ok(Overview {
            account_id: None,
            timeline: RankTimeline { mmr_series: Vec::new(), seasons: Vec::new(), current_rank: None },
            last_matches: Vec::new(),
            sync,
            provisional: false,
            message: Some("No tracked account yet. Add one with: statlock ingest add-account <id> --self"),
        });
    };
    if nudge {
        maybe_request_discovery(ctx, account_id)?;
    }
    let last_matches = recent_matches(ctx, account_id)?;
    Ok(Overview {
        account_id: Some(account_id),
        timeline: rank_timeline(ctx, account_id)?,
        sync,
        provisional: last_matches.iter().any(|m| m.source == SOURCE_SUMMARY),
        message: last_matches.is_empty().then_some("No matches ingested yet — the worker may still be syncing."),
        last_matches,
    })
}

fn recent_matches(ctx: &Ctx<'_>, account_id: i64) -> Result<Vec<RecentMatch>> {
    let names = queries::hero_names(ctx.conn)?;
    let images = queries::hero_images(ctx.conn)?;
    let recent = rows::last_matches(ctx.conn, account_id, RECENT_MATCHES)?;
    Ok(recent
        .into_iter()
        .map(|row: RecentRow| RecentMatch {
            hero_name: super::matches::hero_name(&names, row.hero_id),
            image_url: row.hero_id.and_then(|id| images.get(&id).cloned().flatten()),
            won: row.won.unwrap_or(false),
            analysis_state: if row.source == SOURCE_SUMMARY {
                AnalysisState::of_queue_status(row.queue_status.as_deref())
            } else {
                AnalysisState::Analyzed
            },
            match_id: row.match_id,
            hero_id: row.hero_id,
            kills: row.kills,
            deaths: row.deaths,
            assists: row.assists,
            net_worth: row.net_worth,
            start_time: row.start_time,
            game_mode: row.game_mode,
            source: row.source,
        })
        .collect())
}

// ── Eras ─────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Eras {
    pub eras: Vec<Era>,
    pub pending_candidates: Vec<EraCandidate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<&'static str>,
}

pub fn eras(ctx: &Ctx<'_>) -> Result<Eras> {
    let eras = queries::list_eras(ctx.conn)?;
    Ok(Eras {
        message: eras.is_empty().then_some("No eras defined yet."),
        eras,
        pending_candidates: rows::list_pending_candidates(ctx.conn)?,
    })
}

/// Assign every match to its era again after a boundary moved. No match is fetched again.
/// Returns how many matches moved.
pub fn rebin_eras(ctx: &Ctx<'_>) -> Result<usize> {
    Ok(rows::rebin_matches(ctx.conn)?)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Confirmed {
    pub ok: bool,
    pub era_id: Option<i64>,
    /// Matches that changed era.
    pub rebinned: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Dismissed {
    pub ok: bool,
}

/// Set a pending candidate's status and return it. A decided one stays as it is.
fn decide(ctx: &Ctx<'_>, candidate_id: i64, status: &str) -> Result<EraCandidate> {
    let decided = rows::decide_candidate(ctx.conn, candidate_id, status)?;
    let candidate =
        rows::get_candidate(ctx.conn, candidate_id)?.ok_or_else(|| Error::NotFound("candidate not found".into()))?;
    if !decided {
        return Err(Error::Conflict(format!("This candidate was already {}.", candidate.status)));
    }
    Ok(candidate)
}

/// Start a new era at the candidate's patch, which ends the one before it, and re-bin the
/// matches in the same transaction so no reader sees the new era without its games.
pub fn confirm_candidate(ctx: &Ctx<'_>, candidate_id: i64) -> Result<Confirmed> {
    let tx = ctx.conn.unchecked_transaction()?;
    let candidate = decide(&Ctx { conn: &tx, ..*ctx }, candidate_id, "confirmed")?;
    let label = candidate
        .post_title
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| format!("Era from candidate {candidate_id}"));
    let era_id = rows::add_era(&tx, &label, &candidate.posted_at)?;
    let rebinned = rows::rebin_matches(&tx)?;
    tx.commit()?;
    Ok(Confirmed { ok: true, era_id, rebinned })
}

pub fn dismiss_candidate(ctx: &Ctx<'_>, candidate_id: i64) -> Result<Dismissed> {
    decide(ctx, candidate_id, "dismissed")?;
    Ok(Dismissed { ok: true })
}
