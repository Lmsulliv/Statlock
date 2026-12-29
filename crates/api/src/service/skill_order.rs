//! Skill order on one hero. Descriptive, never a verdict.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use serde::Serialize;
use stats::ability_order::{
    self, AbilityPath, COMMON_SHARE, Facts, Game, Modal, PathGame, PathSummary, Timing, ability_timings, has_path,
    path_summary, summarize,
};
use stats::{BASELINE_FLOOR, VERDICT_FLOOR, games_to_floor};

use super::common::round_rate;
use super::items::{EmptyReason, RankBracket, comparison_reason, rank_bracket, tier_names_when};
use super::scoping::{EraSpan, eras_with_ends, resolved};
use crate::queries::AbilityAsset;
use crate::queries::items::Played;
use crate::scope::{NoComparison, Scope, snap_badge_range};
use crate::{Ctx, Result, queries};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Ability {
    pub ability_id: i64,
    pub ability_name: String,
    pub ability_type: Option<String>,
    pub image_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Opening {
    pub sequence: Vec<Ability>,
    pub games: i64,
    pub considered: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommonAbility {
    pub ability: Ability,
    pub games: i64,
    pub considered: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SkillFacts {
    pub games: i64,
    pub opening: Option<Opening>,
    pub first_maxed: Option<CommonAbility>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WinLossSplit {
    pub wins: SkillFacts,
    pub losses: SkillFacts,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Path {
    pub abilities: Vec<Ability>,
    pub games: i64,
    pub players: i64,
    pub share: f64,
    pub third: Option<CommonAbility>,
}

/// The player's own most common paths, or how many more games they need.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OwnPaths {
    pub games: i64,
    pub qualifying: i64,
    pub too_short: i64,
    pub order_unknown: i64,
    pub floor: i64,
    pub games_needed: i64,
    pub paths: Vec<Path>,
}

/// The other players' paths on a hero, or the reason they are hidden.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PopulationPaths {
    pub reason: Option<EmptyReason>,
    pub comparison_reason: Option<NoComparison>,
    pub floor: i64,
    pub common_share: f64,
    pub games: Option<i64>,
    pub qualifying: Option<i64>,
    pub too_short: Option<i64>,
    pub order_unknown: Option<i64>,
    pub players: Option<i64>,
    pub unidentified_games: Option<i64>,
    /// Of the qualifying games.
    pub ranked_games: Option<i64>,
    pub unranked_games_left_out: Option<i64>,
    /// The decades the ranked games fall in.
    pub brackets: Vec<RankBracket>,
    pub all_time: bool,
    pub eras: Vec<EraSpan>,
    pub has_common: Option<bool>,
    pub paths: Vec<Path>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Typical {
    /// None below the floor.
    pub median_s: Option<f64>,
    pub games: i64,
}

impl From<ability_order::Typical> for Typical {
    fn from(typical: ability_order::Typical) -> Self {
        Typical { median_s: typical.median_s, games: typical.games }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Times {
    pub unlocked: Typical,
    pub maxed: Typical,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TimingRow {
    pub ability: Ability,
    pub you: Times,
    /// None when the population is hidden.
    pub population: Option<Times>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SkillOrder {
    pub hero_id: i64,
    #[serde(flatten)]
    pub overall: SkillFacts,
    /// None unless both sides have enough games.
    pub split: Option<WinLossSplit>,
    pub path: OwnPaths,
    /// None only when there is no account at all.
    pub population: Option<PopulationPaths>,
    pub timing: Vec<TimingRow>,
}

/// The account's skill order on one hero: its usual opening and first-maxed ability, the
/// same split by wins and losses, then its ability paths and their timing beside the
/// population's (docs/data-model.md, "Ability paths").
pub fn hero_skill_order(ctx: &Ctx<'_>, scope: &Scope, hero_id: i64) -> Result<SkillOrder> {
    let Some(scope) = resolved(ctx, scope)? else {
        return Ok(SkillOrder {
            hero_id,
            overall: SkillFacts::default(),
            split: None,
            path: own_paths(&[], &Abilities::default()),
            population: None,
            timing: Vec::new(),
        });
    };
    let abilities = Abilities(queries::ability_assets(ctx.conn)?);
    let (games, timed) = own_games(ctx, &scope, hero_id)?;
    let summary = summarize(&games);
    let (population, their_times) = population_paths(ctx, &scope, hero_id, &abilities)?;
    Ok(SkillOrder {
        hero_id,
        overall: abilities.facts(&summary.overall),
        split: summary
            .split
            .map(|split| WinLossSplit { wins: abilities.facts(&split.wins), losses: abilities.facts(&split.losses) }),
        path: own_paths(&timed, &abilities),
        population: Some(population),
        timing: timing_rows(&ability_timings(&timed, VERDICT_FLOOR), &their_times, &abilities),
    })
}

/// The account's games on the hero, once in point order and once with the times.
fn own_games(ctx: &Ctx<'_>, scope: &Scope, hero_id: i64) -> Result<(Vec<Game>, Vec<PathGame>)> {
    let mut by_match: BTreeMap<i64, (Game, PathGame)> = BTreeMap::new();
    for point in queries::abilities::personal_ability_points(ctx.conn, scope, hero_id)? {
        let (game, timed) = by_match.entry(point.match_id).or_insert_with(|| {
            let game = Game { won: point.won, points: Vec::new() };
            (game, PathGame { account_id: scope.account_id, points: Vec::new() })
        });
        game.points.push(point.ability_id);
        timed.points.push((point.ability_id, point.game_time_s));
    }
    Ok(by_match.into_values().unzip())
}

/// What the assets say about each ability, for naming the ids in a result.
#[derive(Default)]
struct Abilities(HashMap<i64, AbilityAsset>);

impl Abilities {
    fn get(&self, ability_id: i64) -> Ability {
        let asset = self.0.get(&ability_id).cloned().unwrap_or_default();
        Ability {
            ability_id,
            ability_name: asset.name.filter(|name| !name.is_empty()).unwrap_or_else(|| ability_id.to_string()),
            ability_type: asset.ability_type,
            image_url: asset.image_url,
        }
    }

    fn list(&self, ids: &[i64]) -> Vec<Ability> {
        ids.iter().map(|id| self.get(*id)).collect()
    }

    fn common(&self, modal: &Modal<i64>) -> CommonAbility {
        CommonAbility { ability: self.get(modal.value), games: modal.games, considered: modal.considered }
    }

    fn facts(&self, facts: &Facts) -> SkillFacts {
        SkillFacts {
            games: facts.games,
            opening: facts.opening.as_ref().map(|opening| Opening {
                sequence: self.list(&opening.value),
                games: opening.games,
                considered: opening.considered,
            }),
            first_maxed: facts.first_maxed.as_ref().map(|first| self.common(first)),
        }
    }

    fn paths(&self, paths: &[AbilityPath]) -> Vec<Path> {
        paths
            .iter()
            .map(|path| Path {
                abilities: self.list(&path.abilities),
                games: path.games,
                players: path.players,
                share: round_rate(path.share),
                third: path.third.as_ref().map(|third| self.common(third)),
            })
            .collect()
    }
}

fn own_paths(games: &[PathGame], abilities: &Abilities) -> OwnPaths {
    let found = path_summary(games);
    let games_needed = games_to_floor(found.qualifying);
    OwnPaths {
        games: found.games,
        qualifying: found.qualifying,
        too_short: found.too_short,
        order_unknown: found.order_unknown,
        floor: VERDICT_FLOOR,
        games_needed,
        paths: if games_needed > 0 { Vec::new() } else { abilities.paths(&found.paths) },
    }
}

// ── The population ───────────────────────────────────────────────────────────

/// Everyone else's paths and timings on one hero, and what is known of their ranks.
#[derive(Debug, Clone, PartialEq)]
pub struct PopulationSummary {
    pub paths: PathSummary,
    pub timings: BTreeMap<i64, Timing>,
    /// Qualifying games with a recorded rank, the badges seen, and when they were played.
    pub ranked_games: i64,
    pub badges: BTreeSet<i64>,
    pub ranked: Option<Played>,
    pub unranked_games_left_out: i64,
}

/// The result is cached instead of the population's rows. The population leaves out the
/// scoped account, so the account is in the key.
pub fn cached_ability_paths(ctx: &Ctx<'_>, scope: &Scope, hero_id: i64) -> Result<Arc<PopulationSummary>> {
    let key = format!(
        "{:?}",
        (
            "ability_paths",
            scope.account_id,
            hero_id,
            &scope.game_mode,
            scope.baseline_era_ids(),
            scope.baseline_badges()
        )
    );
    ctx.caches.live.get_or_load(ctx.conn, key, || {
        let population = queries::abilities::ability_path_population(ctx.conn, scope, hero_id)?;
        let ranked: Vec<(i64, &String)> = population
            .games
            .iter()
            .zip(&population.ranks)
            .filter_map(|(game, rank)| Some((rank.badge.filter(|_| has_path(game))?, &rank.start_time)))
            .collect();
        let first = ranked.iter().map(|(_, start)| *start).min();
        let last = ranked.iter().map(|(_, start)| *start).max();
        Ok(PopulationSummary {
            paths: path_summary(&population.games),
            timings: ability_timings(&population.games, BASELINE_FLOOR),
            ranked_games: ranked.len() as i64,
            badges: ranked.iter().map(|(badge, _)| *badge).collect(),
            ranked: first.zip(last).map(|(first, last)| Played { first: first.clone(), last: last.clone() }),
            unranked_games_left_out: population.unranked_games_left_out,
        })
    })
}

/// The population's paths and its ability timings, which are empty when the paths are
/// hidden.
fn population_paths(
    ctx: &Ctx<'_>,
    scope: &Scope,
    hero_id: i64,
    abilities: &Abilities,
) -> Result<(PopulationPaths, BTreeMap<i64, Timing>)> {
    let mut out = PopulationPaths {
        reason: None,
        comparison_reason: None,
        floor: BASELINE_FLOOR,
        common_share: COMMON_SHARE,
        games: None,
        qualifying: None,
        too_short: None,
        order_unknown: None,
        players: None,
        unidentified_games: None,
        ranked_games: None,
        unranked_games_left_out: None,
        brackets: Vec::new(),
        all_time: scope.baseline_era_ids().is_none(),
        eras: eras_with_ends(ctx, scope.baseline_era_ids().unwrap_or_default())?,
        has_common: None,
        paths: Vec::new(),
    };
    // Street Brawl is fine here, unlike for the stored baselines: these matches are
    // ingested in every mode.
    if scope.baseline_badges().is_none() {
        out.reason = Some(EmptyReason::NoComparison);
        out.comparison_reason = comparison_reason(scope);
        return Ok((out, BTreeMap::new()));
    }
    if scope.baseline_era_ids().is_some_and(<[i64]>::is_empty) {
        out.reason = Some(EmptyReason::NoEras);
        return Ok((out, BTreeMap::new()));
    }

    let found = cached_ability_paths(ctx, scope, hero_id)?;
    out.games = Some(found.paths.games);
    out.qualifying = Some(found.paths.qualifying);
    out.too_short = Some(found.paths.too_short);
    out.order_unknown = Some(found.paths.order_unknown);
    out.players = Some(found.paths.players);
    out.unidentified_games = Some(found.paths.unidentified_games);
    out.ranked_games = Some(found.ranked_games);
    out.unranked_games_left_out = Some(found.unranked_games_left_out);
    if !ability_order::enough_players(found.paths.players) {
        out.reason = Some(EmptyReason::TooFewPlayers);
        return Ok((out, BTreeMap::new()));
    }
    out.brackets = brackets_seen(ctx, &found)?;
    out.has_common = Some(found.paths.has_common);
    out.paths = abilities.paths(&found.paths.paths);
    Ok((out, found.timings.clone()))
}

/// The decade brackets the ranked games fall in, named for the dates they were played.
fn brackets_seen(ctx: &Ctx<'_>, found: &PopulationSummary) -> Result<Vec<RankBracket>> {
    let Some(played) = &found.ranked else { return Ok(Vec::new()) };
    let names = tier_names_when(ctx, played)?;
    let decades: BTreeSet<(i64, i64)> = found.badges.iter().map(|badge| snap_badge_range(*badge, *badge)).collect();
    Ok(decades.into_iter().map(|(low, high)| rank_bracket(&names, low, high)).collect())
}

// ── Timing ───────────────────────────────────────────────────────────────────

fn times(side: &BTreeMap<i64, Timing>, ability_id: i64) -> Times {
    side.get(&ability_id)
        .map(|timing| Times { unlocked: timing.unlocked.into(), maxed: timing.maxed.into() })
        .unwrap_or_default()
}

/// One row per ability with a typical time on either side, in the order the player maxes
/// them, or the population's order for a player with too few games. An ability with no
/// time on either side is left out: a stray one from a transformed hero, say.
fn timing_rows(mine: &BTreeMap<i64, Timing>, theirs: &BTreeMap<i64, Timing>, abilities: &Abilities) -> Vec<TimingRow> {
    let known = |side: &BTreeMap<i64, Timing>, ability_id: i64| {
        let times = times(side, ability_id);
        times.unlocked.median_s.is_some() || times.maxed.median_s.is_some()
    };
    let order_by = if mine.keys().any(|id| known(mine, *id)) { mine } else { theirs };
    // Never-maxed abilities come last. The ids are already in order, and the sort is
    // stable, so ties stay in id order.
    let when_maxed = |id: i64| times(order_by, id).maxed.median_s.unwrap_or(f64::INFINITY);

    let ids: BTreeSet<i64> = mine.keys().chain(theirs.keys()).copied().collect();
    let mut ids: Vec<i64> = ids.into_iter().filter(|id| known(mine, *id) || known(theirs, *id)).collect();
    ids.sort_by(|a, b| when_maxed(*a).total_cmp(&when_maxed(*b)));
    ids.into_iter()
        .map(|id| TimingRow {
            ability: abilities.get(id),
            you: times(mine, id),
            population: (!theirs.is_empty()).then(|| times(theirs, id)),
        })
        .collect()
}
