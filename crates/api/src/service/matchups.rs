//! Matchups: the player's record against every enemy hero.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Serialize;
use stats::mix::{Cell, FieldGames, Mix};
use stats::{RateComparison, VerdictReason};

use super::common::{StatFields, empty_reason};
use super::scoping::resolved;
use crate::queries::matchups::{MatchupGame, PairCell, PersonalMatchup, WinCount};
use crate::queries::stored::StoredEras;
use crate::scope::Scope;
use crate::{Ctx, Result, queries};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MatchupRow {
    pub enemy_hero_id: i64,
    pub enemy_hero_name: String,
    pub enemy_hero_image_url: Option<String>,
    /// The games that can be compared, and the wins in them.
    pub games: i64,
    pub wins: i64,
    /// More games against this enemy, on heroes that have no baseline against them.
    pub left_out_games: i64,
    /// Kills cover every game, left out or not.
    pub kills_by_them_on_you: i64,
    pub kills_by_you_on_them: i64,
    #[serde(flatten)]
    pub stats: StatFields,
}

pub fn cached_baseline_matchups(
    ctx: &Ctx<'_>,
    scope: &Scope,
    snapshot_id: i64,
) -> Result<Arc<BTreeMap<PairCell, WinCount>>> {
    let eras = StoredEras::of(ctx.conn, scope)?;
    let key = format!("{:?}", ("matchups", snapshot_id, &eras, scope.baseline_badges(), scope.in_lane));
    ctx.caches
        .snapshot
        .get_or_load(ctx.conn, key, || Ok(queries::matchups::baseline_matchups(ctx.conn, scope, &eras, snapshot_id)?))
}

/// One row per enemy hero, by name, over all the player's heroes or only `hero_id`.
///
/// The baseline weighs each (my hero, enemy) pair and era by the player's own games there.
/// Thin rows are kept and simply earn no verdict.
pub fn matchups(ctx: &Ctx<'_>, scope: &Scope, hero_id: Option<i64>) -> Result<Vec<MatchupRow>> {
    let Some(scope) = resolved(ctx, scope)? else { return Ok(Vec::new()) };
    let baseline = match queries::latest_snapshot_id(ctx.conn)? {
        Some(snapshot) => cached_baseline_matchups(ctx, &scope, snapshot)?,
        None => Arc::default(),
    };
    let names = queries::hero_names(ctx.conn)?;
    let images = queries::hero_images(ctx.conn)?;
    let trades = queries::matchups::personal_kill_trades(ctx.conn, &scope, hero_id)?;

    let mut by_enemy: BTreeMap<i64, Vec<PersonalMatchup>> = BTreeMap::new();
    for record in queries::matchups::personal_matchups(ctx.conn, &scope, hero_id)? {
        by_enemy.entry(record.cell.group.1).or_default().push(record);
    }
    let mut rows: Vec<MatchupRow> = by_enemy
        .into_iter()
        .map(|(enemy_hero, records)| {
            let trade = trades.get(&enemy_hero).copied().unwrap_or_default();
            let record = MatchedRecord::new(&records, &baseline, empty_reason(&scope));
            MatchupRow {
                enemy_hero_id: enemy_hero,
                enemy_hero_name: queries::name_or_id(&names, enemy_hero),
                enemy_hero_image_url: images.get(&enemy_hero).cloned().flatten(),
                games: record.games,
                wins: record.wins,
                left_out_games: record.left_out,
                kills_by_them_on_you: trade.by_them_on_you,
                kills_by_you_on_them: trade.by_you_on_them,
                stats: record.stats,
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

/// The player's record against one enemy hero, over the games that can be compared.
struct MatchedRecord {
    games: i64,
    wins: i64,
    left_out: i64,
    stats: StatFields,
}

impl MatchedRecord {
    /// Pairs without a baseline are left out of the record too, unless none has one.
    fn new(
        records: &[PersonalMatchup],
        baseline: &BTreeMap<PairCell, WinCount>,
        empty_reason: Option<VerdictReason>,
    ) -> Self {
        let mine = records.iter().map(|record| (record.cell, record.games)).collect();
        let field: BTreeMap<_, _> = records
            .iter()
            .flat_map(|record| {
                baseline.range(Cell { era_id: None, ..record.cell }..=Cell { era_id: Some(i64::MAX), ..record.cell })
            })
            .map(|(cell, count)| (*cell, FieldGames { games: count.matches, players: None }))
            .collect();
        let mix = Mix::new(&mine, &field);
        let compared = |record: &&PersonalMatchup| mix.as_ref().is_none_or(|mix| mix.covers(record.cell.group));
        let used = || records.iter().filter(compared);
        let (games, wins) = (used().map(|r| r.games).sum(), used().map(|r| r.wins).sum());
        let stats = match &mix {
            None => StatFields::alone(wins, games, empty_reason),
            Some(mix) => {
                let field_rate = mix.mean(|cell| baseline[cell].wins as f64 / baseline[cell].matches as f64);
                let compared = RateComparison::plain(wins, games, field_rate);
                StatFields::against_population(wins, games, compared, mix.size)
            }
        };
        let left_out = records.iter().map(|record| record.games).sum::<i64>() - games;
        MatchedRecord { games, wins, left_out, stats }
    }
}

/// The games behind one matchup row of the hero page: as many as the row counts.
pub fn matchup_games(ctx: &Ctx<'_>, scope: &Scope, hero_id: i64, enemy_hero_id: i64) -> Result<Vec<MatchupGame>> {
    let Some(scope) = resolved(ctx, scope)? else { return Ok(Vec::new()) };
    Ok(queries::matchups::personal_matchup_games(ctx.conn, &scope, hero_id, enemy_hero_id)?)
}
