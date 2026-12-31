//! Matchups: the player's record against every enemy hero.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Serialize;

use super::common::{Baseline, StatFields, stat_fields};
use super::scoping::resolved;
use crate::queries::matchups::{MatchupGame, WinCount};
use crate::scope::Scope;
use crate::{Ctx, Result, queries};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MatchupRow {
    pub enemy_hero_id: i64,
    pub enemy_hero_name: String,
    pub enemy_hero_image_url: Option<String>,
    pub games: i64,
    pub wins: i64,
    pub kills_by_them_on_you: i64,
    pub kills_by_you_on_them: i64,
    #[serde(flatten)]
    pub stats: StatFields,
}

pub fn cached_baseline_matchups(
    ctx: &Ctx<'_>,
    scope: &Scope,
    snapshot_id: i64,
) -> Result<Arc<HashMap<(i64, i64), WinCount>>> {
    let key =
        format!("{:?}", ("matchups", snapshot_id, scope.baseline_era_ids(), scope.baseline_badges(), scope.in_lane));
    ctx.caches
        .snapshot
        .get_or_load(ctx.conn, key, || Ok(queries::matchups::baseline_matchups(ctx.conn, scope, snapshot_id)?))
}

/// What the player and the population did against one enemy hero.
struct EnemyTotals {
    enemy_hero: i64,
    games: i64,
    wins: i64,
    global: WinCount,
}

/// One row per enemy hero, by name, over all the player's heroes or only `hero_id`.
///
/// Over several heroes the baseline is summed over exactly the (my hero, enemy) pairs the
/// player has games in, so the two sides stay comparable. Thin rows are kept and simply
/// earn no verdict.
pub fn matchups(ctx: &Ctx<'_>, scope: &Scope, hero_id: Option<i64>) -> Result<Vec<MatchupRow>> {
    let Some(scope) = resolved(ctx, scope)? else { return Ok(Vec::new()) };
    let baseline = match queries::latest_snapshot_id(ctx.conn)? {
        Some(snapshot) => cached_baseline_matchups(ctx, &scope, snapshot)?,
        None => Arc::default(),
    };
    let names = queries::hero_names(ctx.conn)?;
    let images = queries::hero_images(ctx.conn)?;
    let trades = queries::matchups::personal_kill_trades(ctx.conn, &scope, hero_id)?;

    let mut rows: Vec<MatchupRow> = totals_by_enemy(ctx, &scope, hero_id, &baseline)?
        .into_iter()
        .map(|t| {
            let trade = trades.get(&t.enemy_hero).copied().unwrap_or_default();
            MatchupRow {
                enemy_hero_id: t.enemy_hero,
                enemy_hero_name: queries::name_or_id(&names, t.enemy_hero),
                enemy_hero_image_url: images.get(&t.enemy_hero).cloned().flatten(),
                games: t.games,
                wins: t.wins,
                kills_by_them_on_you: trade.by_them_on_you,
                kills_by_you_on_them: trade.by_you_on_them,
                stats: stat_fields(t.wins, t.games, t.global.wins, t.global.matches, Baseline::population(&scope)),
            }
        })
        .collect();
    rows.sort_by_key(|row| row.enemy_hero_name.to_lowercase());
    Ok(rows)
}

/// How many of the account's matches the rows of `matchups` cover.
pub fn matchup_matches(ctx: &Ctx<'_>, scope: &Scope, hero_id: Option<i64>) -> Result<i64> {
    let Some(scope) = resolved(ctx, scope)? else { return Ok(0) };
    Ok(queries::matchups::personal_matchup_matches(ctx.conn, &scope, hero_id)?)
}

fn totals_by_enemy(
    ctx: &Ctx<'_>,
    scope: &Scope,
    hero_id: Option<i64>,
    baseline: &HashMap<(i64, i64), WinCount>,
) -> Result<Vec<EnemyTotals>> {
    let mut totals: Vec<EnemyTotals> = Vec::new();
    for row in queries::matchups::personal_matchups(ctx.conn, scope, hero_id)? {
        let i = totals.iter().position(|t| t.enemy_hero == row.enemy_hero).unwrap_or_else(|| {
            totals.push(EnemyTotals { enemy_hero: row.enemy_hero, games: 0, wins: 0, global: WinCount::default() });
            totals.len() - 1
        });
        let global = baseline.get(&(row.my_hero, row.enemy_hero)).copied().unwrap_or_default();
        totals[i].games += row.games;
        totals[i].wins += row.wins;
        totals[i].global.wins += global.wins;
        totals[i].global.matches += global.matches;
    }
    Ok(totals)
}

/// The games behind one matchup row of the hero page: as many as the row counts.
pub fn matchup_games(ctx: &Ctx<'_>, scope: &Scope, hero_id: i64, enemy_hero_id: i64) -> Result<Vec<MatchupGame>> {
    let Some(scope) = resolved(ctx, scope)? else { return Ok(Vec::new()) };
    Ok(queries::matchups::personal_matchup_games(ctx.conn, &scope, hero_id, enemy_hero_id)?)
}
