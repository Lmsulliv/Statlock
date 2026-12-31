//! Turning a requested scope into one the queries can use: whose account, which dates,
//! which comparison group. Also the two endpoints that print what a scope resolved to.

use chrono::{Days, NaiveDate};
use serde::Serialize;
use stats::sessions::{RETURN_GAP_S, current_run_start};

use super::ranks::{RankPoint, badge_tier_name, current_rank, season_for};
use crate::scope::{
    CompareTo, DateWindow, GAME_MODE_NORMAL, NoComparison, NoWindow, ResolvedComparison, ResolvedWindow, Scope,
    bracket_above, overlapped_era_ids,
};
use crate::{Ctx, Result, queries};

/// The viewer's own account: what a read without `account_id` is about.
pub fn own_account_id(ctx: &Ctx<'_>) -> Result<Option<i64>> {
    let Some(user_id) = ctx.user_id else { return Ok(None) };
    Ok(queries::resolve_self_account_id(ctx.conn, user_id)?)
}

/// The scope with its account, date window and comparison group filled in. None when there
/// is no account (nobody is logged in, or the database is empty); callers then return their
/// empty state.
pub fn resolved(ctx: &Ctx<'_>, scope: &Scope) -> Result<Option<Scope>> {
    let mut scope = scope.clone();
    if scope.account_id.is_none() {
        scope.account_id = own_account_id(ctx)?;
        if scope.account_id.is_none() {
            return Ok(None);
        }
    }
    with_comparison(ctx, with_window(ctx, scope)?).map(Some)
}

/// Like `resolved`, for callers that print the scope: with no account at all, the fixed
/// date presets still have dates to print.
pub fn resolve_scope(ctx: &Ctx<'_>, scope: &Scope) -> Result<Scope> {
    match resolved(ctx, scope)? {
        Some(scope) => Ok(scope),
        None => with_comparison(ctx, with_window(ctx, scope.clone())?),
    }
}

/// Turn the date preset into dates and baseline eras. Does nothing without a preset, or
/// when that is already done.
pub fn with_window(ctx: &Ctx<'_>, mut scope: Scope) -> Result<Scope> {
    let Some(window) = scope.date_window.filter(|_| scope.resolved_window.is_none()) else {
        return Ok(scope);
    };
    let today = ctx.now.date_naive();
    let date_from = window_start(ctx, &scope, window, today)?;
    let baseline_era_ids = match date_from {
        Ok(day) => overlapped_era_ids(&queries::list_eras(ctx.conn)?, day, scope.era_ids.as_deref())?,
        // With nothing to filter on, the baselines stay as they are without a window.
        Err(_) => scope.era_ids.clone(),
    };
    scope.resolved_window = Some(ResolvedWindow { date_from, date_to: today, baseline_era_ids });
    Ok(scope)
}

fn window_start(
    ctx: &Ctx<'_>,
    scope: &Scope,
    window: DateWindow,
    today: NaiveDate,
) -> Result<std::result::Result<NaiveDate, NoWindow>> {
    match window {
        DateWindow::Last30Days => return Ok(Ok(today - Days::new(30))),
        DateWindow::Last90Days => return Ok(Ok(today - Days::new(90))),
        DateWindow::SinceReturn => {}
    }
    // An untracked account's gaps are holes in our data, not breaks from the game.
    let Some(account_id) = scope.account_id else { return Ok(Err(NoWindow::Untracked)) };
    if !queries::is_tracked(ctx.conn, account_id)? {
        return Ok(Err(NoWindow::Untracked));
    }
    let played = queries::account_match_times(ctx.conn, account_id)?;
    Ok(current_run_start(&played, RETURN_GAP_S).map(|at| at.date_naive()).ok_or(NoWindow::NoBreak))
}

/// Turn the comparison group into a bracket. Does nothing without one, or when that is
/// already done.
fn with_comparison(ctx: &Ctx<'_>, mut scope: Scope) -> Result<Scope> {
    if scope.compare_to.is_some() && scope.resolved_comparison.is_none() {
        scope.resolved_comparison = Some(ResolvedComparison { badges: bracket_above_me(ctx, &scope)? });
    }
    Ok(scope)
}

fn bracket_above_me(ctx: &Ctx<'_>, scope: &Scope) -> Result<std::result::Result<(i64, i64), NoComparison>> {
    if scope.game_mode != GAME_MODE_NORMAL {
        return Ok(Err(NoComparison::StreetBrawl));
    }
    let seasons = queries::list_ranked_seasons(ctx.conn)?;
    let current_system = season_for(&seasons, ctx.now)?.map(|season| season.rank_system.as_str());
    // The same badge names a different rank in the old system, so an old-system rank
    // can't place the account on today's ladder.
    let rank =
        current_rank(ctx, scope.account_id)?.filter(|rank| Some(rank.rank.rank_system.as_str()) == current_system);
    Ok(match rank {
        None => Err(NoComparison::NoRank),
        Some(rank) => bracket_above(rank.rank.badge).ok_or(NoComparison::TopBracket),
    })
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ComparisonBracket {
    pub tier: i64,
    pub name: Option<String>,
    pub badge_min: i64,
    pub badge_max: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ScopeComparison {
    pub compare_to: Option<CompareTo>,
    pub reason: Option<NoComparison>,
    pub current_rank: Option<RankPoint>,
    pub bracket: Option<ComparisonBracket>,
    pub local_games: Option<i64>,
    pub local_newest_match_at: Option<String>,
    pub local_bracket_name: Option<String>,
}

/// Who the baselines describe when comparing with the bracket above, or why there is no
/// such bracket. The live baselines rest on matches recorded here, which can be much
/// older than the stored ones, so their size and newest match are part of the answer.
pub fn scope_comparison(ctx: &Ctx<'_>, scope: &Scope) -> Result<ScopeComparison> {
    if scope.compare_to.is_none() {
        return Ok(ScopeComparison::default());
    }
    let scope = resolve_scope(ctx, scope)?;
    let mut out = ScopeComparison {
        compare_to: scope.compare_to,
        current_rank: current_rank(ctx, scope.account_id)?,
        ..Default::default()
    };
    let (badge_min, badge_max) = match scope.resolved_comparison.map(|c| c.badges) {
        Some(Ok(badges)) => badges,
        Some(Err(reason)) => {
            out.reason = Some(reason);
            return Ok(out);
        }
        None => return Ok(out),
    };
    let Some(system) = out.current_rank.as_ref().map(|point| point.rank.rank_system.clone()) else { return Ok(out) };

    let tiers = queries::list_ranks(ctx.conn)?;
    let local = queries::population_size(ctx.conn, &scope)?;
    out.bracket = Some(ComparisonBracket {
        tier: badge_min / 10,
        name: badge_tier_name(&tiers, &system, badge_min),
        badge_min,
        badge_max,
    });
    out.local_games = Some(local.games);
    if let Some(newest) = &local.newest_at {
        let seasons = queries::list_ranked_seasons(ctx.conn)?;
        let played_in = season_for(&seasons, tracker::time::parse_instant(newest)?)?;
        if let Some(season) = played_in.filter(|season| season.rank_system != system) {
            out.local_bracket_name = badge_tier_name(&tiers, &season.rank_system, badge_min);
        }
    }
    out.local_newest_match_at = local.newest_at;
    Ok(out)
}

/// An era with its end, None for the one still running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EraSpan {
    pub era_id: i64,
    pub label: String,
    pub started_at: String,
    pub ended_at: Option<String>,
}

/// The given eras, oldest first, each ending where the next era begins.
pub fn eras_with_ends(ctx: &Ctx<'_>, era_ids: &[i64]) -> Result<Vec<EraSpan>> {
    let eras = queries::list_eras(ctx.conn)?;
    let ends: Vec<Option<String>> = eras.iter().skip(1).map(|era| Some(era.started_at.clone())).chain([None]).collect();
    Ok(eras
        .into_iter()
        .zip(ends)
        .filter(|(era, _)| era_ids.contains(&era.era_id))
        .map(|(era, ended_at)| EraSpan { era_id: era.era_id, label: era.label, started_at: era.started_at, ended_at })
        .collect())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScopeWindow {
    pub date_window: Option<DateWindow>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub reason: Option<NoWindow>,
    pub gap_days: i64,
    pub baseline_all_time: bool,
    pub baseline_eras: Vec<EraSpan>,
}

/// What the scope's date window means right now: its dates, and the whole eras the
/// population baselines cover. Several screens return bare lists that can't carry it.
pub fn scope_window(ctx: &Ctx<'_>, scope: &Scope) -> Result<ScopeWindow> {
    let scope = resolve_scope(ctx, scope)?;
    let window = scope.resolved_window.as_ref();
    Ok(ScopeWindow {
        date_window: scope.date_window,
        date_from: scope.date_from().map(|day| day.to_string()),
        date_to: window.map(|w| w.date_to.to_string()),
        reason: window.and_then(|w| w.date_from.err()),
        gap_days: RETURN_GAP_S / (24 * 60 * 60),
        baseline_all_time: scope.baseline_era_ids().is_none(),
        baseline_eras: eras_with_ends(ctx, scope.baseline_era_ids().unwrap_or_default())?,
    })
}

/// With no account, settings that are relative to one can't be resolved. Drop them, and
/// return their names so the page can say they were not applied.
pub fn drop_account_settings(scope: &Scope) -> (Scope, Vec<&'static str>) {
    let mut scope = scope.clone();
    let mut dropped = Vec::new();
    if scope.account_id.is_none() {
        if let Some(window) = scope.date_window.take_if(|window| *window == DateWindow::SinceReturn) {
            dropped.push(window.as_str());
        }
        if let Some(group) = scope.compare_to.take() {
            dropped.push(group.as_str());
        }
    }
    (scope, dropped)
}
