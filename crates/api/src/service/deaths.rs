//! Who kills you, and when in the game.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::Arc;

use serde::Serialize;
use stats::deaths::{DEATH_TIMELINE_CAP_MIN, build_timeline};
use stats::num::round_to;

use super::common::empty_reason;
use super::metrics::{MetricFields, image_of, live_baseline_key, metric_fields};
use super::scoping::resolved;
use crate::queries::deaths::PopulationDeaths;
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
}

pub fn death_patterns(ctx: &Ctx<'_>, scope: &Scope) -> Result<DeathPatterns> {
    let Some(scope) = resolved(ctx, scope)? else { return Ok(DeathPatterns::default()) };
    let games = queries::deaths::scoped_match_count(ctx.conn, &scope)?;
    if games == 0 {
        return Ok(DeathPatterns::default());
    }
    let timeline = timeline(ctx, &scope, games)?;
    Ok(DeathPatterns {
        by_enemy_hero: killers(ctx, &scope)?,
        by_damage_source: damage_sources(ctx, &scope)?,
        total_deaths: timeline.iter().map(|bin| bin.deaths).sum(),
        timeline,
        games,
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

/// Per hero.
pub fn cached_population_deaths(ctx: &Ctx<'_>, scope: &Scope) -> Result<Arc<HashMap<i64, PopulationDeaths>>> {
    ctx.caches.live.get_or_load(ctx.conn, live_baseline_key("death_timeline", scope), || {
        Ok(queries::deaths::population_death_timeline(ctx.conn, scope)?)
    })
}

fn timeline(ctx: &Ctx<'_>, scope: &Scope, games: i64) -> Result<Vec<DeathBin>> {
    let deaths = queries::deaths::personal_death_times(ctx.conn, scope)?;
    let population = PopulationDeaths::pooled(&*cached_population_deaths(ctx, scope)?);
    let empty = empty_reason(scope);
    let bins = build_timeline(games, &deaths, &population.by_minute, population.games, DEATH_TIMELINE_CAP_MIN);
    Ok(bins
        .into_iter()
        .map(|bin| DeathBin {
            minute: bin.minute,
            label: bin.label,
            deaths: bin.deaths,
            fields: metric_fields(&bin.per_game_counts, bin.baseline_mean, bin.baseline_games, false, empty),
        })
        .collect())
}
