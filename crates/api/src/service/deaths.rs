//! Who kills you, and when in the game.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use serde::Serialize;
use stats::VerdictReason;
use stats::deaths::{DEATH_TIMELINE_CAP_MIN, build_timeline, no_deaths_bound, no_deaths_verdict};
use stats::mix::{BaselineSize, FieldGames, Mix};
use stats::num::round_to;

use super::common::{METRIC_DP, empty_reason};
use super::metrics::{MetricFields, image_of, live_baseline_key, metric_fields};
use super::scoping::resolved;
use crate::queries::deaths::PopulationDeaths;
use crate::queries::field::{HeroCell, count_cells};
use crate::scope::Scope;
use crate::{Ctx, Result, queries};

/// Decimal places for damage per game.
const DAMAGE_DP: usize = 1;

/// Raw counts: there is no per-matchup death baseline, so there is no verdict either.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Killer {
    pub enemy_hero_id: i64,
    pub enemy_hero_name: String,
    pub enemy_hero_image_url: Option<String>,
    pub deaths: i64,
    pub games_faced: i64,
}

/// Gross damage, good only for ranking heroes against each other: no verdict.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DamageSource {
    pub enemy_hero_id: i64,
    pub enemy_hero_name: String,
    pub enemy_hero_image_url: Option<String>,
    pub total_damage: i64,
    pub games_faced: i64,
    pub avg_per_game: f64,
}

/// Deaths in one game minute, per game, against everyone else at this scope.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DeathBin {
    pub minute: i64,
    pub label: String,
    pub deaths: i64,
    #[serde(flatten)]
    pub fields: MetricFields,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct DeathPatterns {
    /// Worst killer first.
    pub by_enemy_hero: Vec<Killer>,
    /// Hardest hitter first.
    pub by_damage_source: Vec<DamageSource>,
    pub timeline: Vec<DeathBin>,
    /// Deaths on the timeline, so without the untimed ones.
    pub total_deaths: i64,
    pub games: i64,
    /// Games on heroes that nobody else played here. The timeline leaves them out.
    pub timeline_left_out_games: i64,
}

pub fn death_patterns(ctx: &Ctx<'_>, scope: &Scope) -> Result<DeathPatterns> {
    let Some(scope) = resolved(ctx, scope)? else { return Ok(DeathPatterns::default()) };
    let games = queries::deaths::scoped_matches(ctx.conn, &scope)?;
    if games.is_empty() {
        return Ok(DeathPatterns::default());
    }
    let (timeline, timeline_left_out_games) = timeline(ctx, &scope, &games)?;
    Ok(DeathPatterns {
        by_enemy_hero: killers(ctx, &scope)?,
        by_damage_source: damage_sources(ctx, &scope)?,
        total_deaths: timeline.iter().map(|bin| bin.deaths).sum(),
        timeline,
        games: games.len() as i64,
        timeline_left_out_games,
    })
}

fn killers(ctx: &Ctx<'_>, scope: &Scope) -> Result<Vec<Killer>> {
    let names = queries::hero_names(ctx.conn)?;
    let images = queries::hero_images(ctx.conn)?;
    let mut rows: Vec<Killer> = queries::deaths::death_by_enemy_hero(ctx.conn, scope)?
        .into_iter()
        .map(|row| Killer {
            enemy_hero_id: row.enemy_hero_id,
            enemy_hero_name: queries::name_or_id(&names, row.enemy_hero_id),
            enemy_hero_image_url: image_of(&images, row.enemy_hero_id),
            deaths: row.total,
            games_faced: row.games_faced,
        })
        .collect();
    rows.sort_by_cached_key(|r| (Reverse(r.deaths), Reverse(r.games_faced), r.enemy_hero_name.to_lowercase()));
    Ok(rows)
}

fn damage_sources(ctx: &Ctx<'_>, scope: &Scope) -> Result<Vec<DamageSource>> {
    let names = queries::hero_names(ctx.conn)?;
    let images = queries::hero_images(ctx.conn)?;
    let mut rows: Vec<DamageSource> = queries::deaths::damage_taken_by_enemy_hero(ctx.conn, scope)?
        .into_iter()
        .map(|row| DamageSource {
            enemy_hero_id: row.enemy_hero_id,
            enemy_hero_name: queries::name_or_id(&names, row.enemy_hero_id),
            enemy_hero_image_url: image_of(&images, row.enemy_hero_id),
            total_damage: row.total,
            games_faced: row.games_faced,
            // Every hero in the list was faced at least once.
            avg_per_game: round_to(row.total as f64 / row.games_faced as f64, DAMAGE_DP),
        })
        .collect();
    rows.sort_by(|a, b| {
        b.avg_per_game
            .total_cmp(&a.avg_per_game)
            .then(b.games_faced.cmp(&a.games_faced))
            .then_with(|| a.enemy_hero_name.to_lowercase().cmp(&b.enemy_hero_name.to_lowercase()))
    });
    Ok(rows)
}

pub fn cached_population_deaths(ctx: &Ctx<'_>, scope: &Scope) -> Result<Arc<PopulationDeaths>> {
    ctx.caches.live.get_or_load(ctx.conn, live_baseline_key("death_timeline", scope), || {
        Ok(queries::deaths::population_death_timeline(ctx.conn, scope)?)
    })
}

/// Deaths per game in each minute for the field, weighted to the player's games.
fn matched_rates(mix: &Mix<i64>, population: &PopulationDeaths) -> HashMap<i64, f64> {
    let minutes: BTreeSet<i64> = population.values().flat_map(|field| field.data.keys().copied()).collect();
    let rate = |minute: i64| {
        mix.mean(|cell| {
            let field = &population[cell];
            field.data.get(&minute).copied().unwrap_or(0) as f64 / field.games() as f64
        })
    };
    minutes.into_iter().map(|minute| (minute, rate(minute))).collect()
}

/// The bins, and how many games were left out for want of anyone else on that hero.
fn timeline(ctx: &Ctx<'_>, scope: &Scope, games: &BTreeMap<i64, HeroCell>) -> Result<(Vec<DeathBin>, i64)> {
    let population = cached_population_deaths(ctx, scope)?;
    let field = population
        .iter()
        .map(|(cell, field)| (*cell, FieldGames { games: field.games(), players: Some(&field.players) }))
        .collect();
    let mix = Mix::new(&count_cells(games.values().copied()), &field);
    let compared = |cell: &HeroCell| mix.as_ref().is_none_or(|mix| mix.covers(cell.group));
    let used = games.values().filter(|cell| compared(cell)).count() as i64;

    let mut deaths = queries::deaths::personal_death_times(ctx.conn, scope)?;
    deaths.retain(|(match_id, _)| games.get(match_id).is_some_and(compared));
    let rates = mix.as_ref().map(|mix| matched_rates(mix, &population));
    let size = mix.as_ref().map(|mix| mix.size).unwrap_or_default();
    let empty = empty_reason(scope);
    let bins = build_timeline(used, &deaths, rates.as_ref(), DEATH_TIMELINE_CAP_MIN);
    let bins = bins.into_iter().map(|bin| DeathBin {
        minute: bin.minute,
        label: bin.label,
        deaths: bin.deaths,
        fields: bin_fields(bin.minute, bin.deaths, &bin.per_game_counts, bin.baseline_mean.map(|m| (m, size)), empty),
    });
    Ok((bins.collect(), games.len() as i64 - used))
}

/// A minute without a single death has no spread for `metric_fields` to measure, but the
/// number of clean games is evidence too.
fn bin_fields(
    minute: i64,
    deaths: i64,
    per_game: &[f64],
    baseline: Option<(f64, BaselineSize)>,
    empty: Option<VerdictReason>,
) -> MetricFields {
    let mut fields = metric_fields(per_game, baseline, false, empty);
    if deaths == 0 && minute < DEATH_TIMELINE_CAP_MIN && fields.games > 0 {
        fields.ci_low = Some(0.0);
        fields.ci_high = Some(round_to(no_deaths_bound(fields.games), METRIC_DP));
        if let Some((mean, size)) = baseline {
            fields.verdict = no_deaths_verdict(fields.games, mean, size).flipped();
        }
    }
    fields
}
