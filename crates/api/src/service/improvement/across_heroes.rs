//! For a player with few games on every hero: a few numbers pooled over all of them.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Serialize;
use stats::{Verdict, VerdictReason};

use crate::queries::metrics::{EarlyDeaths, baseline_early_deaths, personal_early_deaths};
use crate::scope::Scope;
use crate::service::common::{Baseline, games_needed, stat_fields};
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
    pub rate: Option<f64>,
    pub ci_low: f64,
    pub ci_high: f64,
    pub baseline_rate: Option<f64>,
    pub baseline_games: i64,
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

/// Per hero.
pub fn cached_baseline_early_deaths(ctx: &Ctx<'_>, scope: &Scope) -> Result<Arc<HashMap<i64, EarlyDeaths>>> {
    ctx.caches
        .live
        .get_or_load(ctx.conn, live_baseline_key("early_deaths", scope), || Ok(baseline_early_deaths(ctx.conn, scope)?))
}

/// None when no game can be judged: an unknown share is not a share of zero.
fn early_deaths(ctx: &Ctx<'_>, scope: &Scope, hero_ids: &[i64]) -> Result<Option<EarlyDeathShare>> {
    let mine = personal_early_deaths(ctx.conn, scope)?;
    if mine.games == 0 {
        return Ok(None);
    }
    let by_hero = cached_baseline_early_deaths(ctx, scope)?;
    let field: EarlyDeaths = hero_ids.iter().filter_map(|id| by_hero.get(id)).copied().sum();
    let stat = stat_fields(mine.games_with, mine.games, field.games_with, field.games, Baseline::population(scope));
    Ok(Some(EarlyDeathShare {
        games: mine.games,
        games_with: mine.games_with,
        rate: stat.winrate,
        ci_low: stat.ci_low,
        ci_high: stat.ci_high,
        baseline_rate: stat.global_rate,
        baseline_games: stat.global_matches,
        // Dying early is bad, so a high share is the weakness.
        verdict: stat.verdict.flipped(),
        verdict_reason: stat.verdict_reason,
        games_needed: games_needed(mine.games, field.games),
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

    let hero_ids: Vec<i64> = heroes.iter().filter_map(|row| row.hero.hero_id).collect();
    let pick = |key: &&str| overall.metrics.iter().find(|metric| metric.key == *key).cloned();
    Ok(Some(AcrossHeroes {
        games: overall.games,
        heroes: heroes.len(),
        provisional: performance.provisional,
        metrics: METRICS.iter().filter_map(pick).collect(),
        early_deaths: early_deaths(ctx, &scope, &hero_ids)?,
    }))
}
