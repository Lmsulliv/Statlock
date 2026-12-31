//! For a player with few games on every hero: a few numbers pooled over all of them.

use std::sync::Arc;

use serde::Serialize;
use stats::{RateComparison, Verdict, VerdictReason};

use crate::queries::field::{MetricBaseline, count_cells};
use crate::queries::metrics::{baseline_early_deaths, personal_early_deaths};
use crate::scope::Scope;
use crate::service::common::{StatFields, empty_reason, games_needed};
use crate::service::metrics::{MetricEntry, RowScope, live_baseline_key, performance};
use crate::service::scoping::resolved;
use crate::{Ctx, Result};

/// The metrics of Performance's overall row that the block shows, in order.
const METRICS: [&str; 2] = ["deaths", "net_worth_per_min"];

/// The share of games with a death before the lane-end mark.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EarlyDeathShare {
    /// Only games whose death records can tell.
    pub games: i64,
    pub games_with: i64,
    /// Games on heroes that nobody else played here, which are not in the share.
    pub left_out_games: i64,
    pub rate: Option<f64>,
    pub ci_low: f64,
    pub ci_high: f64,
    pub baseline_rate: Option<f64>,
    pub baseline_games: i64,
    pub baseline_players: Option<i64>,
    pub verdict: Verdict,
    pub verdict_reason: Option<VerdictReason>,
    pub games_needed: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AcrossHeroes {
    pub games: i64,
    pub heroes: usize,
    pub provisional: bool,
    pub metrics: Vec<MetricEntry>,
    pub early_deaths: Option<EarlyDeathShare>,
}

pub fn cached_baseline_early_deaths(ctx: &Ctx<'_>, scope: &Scope) -> Result<Arc<MetricBaseline>> {
    ctx.caches
        .live
        .get_or_load(ctx.conn, live_baseline_key("early_deaths", scope), || Ok(baseline_early_deaths(ctx.conn, scope)?))
}

/// None when no game can be judged: an unknown share is not a share of zero.
fn early_deaths(ctx: &Ctx<'_>, scope: &Scope) -> Result<Option<EarlyDeathShare>> {
    let mut mine = personal_early_deaths(ctx.conn, scope)?;
    if mine.is_empty() {
        return Ok(None);
    }
    let judged = mine.len();
    let baseline = cached_baseline_early_deaths(ctx, scope)?;
    let matched = baseline.metric(0).matched(&count_cells(mine.iter().map(|(cell, _)| *cell)));
    mine.retain(|(cell, _)| matched.as_ref().is_none_or(|matched| matched.covers(cell.group)));

    let games = mine.len() as i64;
    let games_with = mine.iter().filter(|(_, early)| *early).count() as i64;
    let size = matched.as_ref().map(|matched| matched.size).unwrap_or_default();
    let stat = match &matched {
        None => StatFields::alone(games_with, games, empty_reason(scope)),
        Some(matched) => {
            let compared = RateComparison::plain(games_with, games, matched.mean);
            StatFields::against_population(games_with, games, compared, size)
        }
    };
    Ok(Some(EarlyDeathShare {
        games,
        games_with,
        left_out_games: judged as i64 - games,
        rate: stat.winrate,
        ci_low: stat.ci_low,
        ci_high: stat.ci_high,
        baseline_rate: stat.global_rate,
        baseline_games: size.games,
        baseline_players: size.players,
        // Dying early is bad, so a high share is the weakness.
        verdict: stat.verdict.flipped(),
        verdict_reason: stat.verdict_reason,
        games_needed: games_needed(games, size),
    }))
}

/// None once any hero has enough games to be judged on its own, or with no games at all.
pub(super) fn across_heroes(ctx: &Ctx<'_>, scope: &Scope) -> Result<Option<AcrossHeroes>> {
    let Some(scope) = resolved(ctx, scope)? else { return Ok(None) };
    let performance = performance(ctx, &scope)?;
    let (overall, heroes): (Vec<_>, Vec<_>) =
        performance.rows.into_iter().partition(|row| row.scope == RowScope::Overall);
    let Some(overall) = overall.into_iter().next() else { return Ok(None) };
    if heroes.iter().any(|row| stats::games_to_floor(row.games) == 0) {
        return Ok(None);
    }

    let pick = |key: &&str| overall.metrics.iter().find(|metric| metric.key == *key).cloned();
    Ok(Some(AcrossHeroes {
        games: overall.games,
        heroes: heroes.len(),
        provisional: performance.provisional,
        metrics: METRICS.iter().filter_map(pick).collect(),
        early_deaths: early_deaths(ctx, &scope)?,
    }))
}
