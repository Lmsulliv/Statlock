//! Skill order: which abilities a player levels, and in what order.
//!
//! Everything here is DESCRIPTIVE: raw game counts, never a verdict.
//!
//! Definitions (docs/api-findings.md, "Ability level-up extraction rule"):
//! - a game's skill order is its ability ids in point order;
//! - the opening is the first `OPENING_POINTS` of it;
//! - an ability is "maxed" at its `MAX_LEVEL`-th point;
//! - a game's path is the first `PATH_LENGTH` abilities it maxed, in order
//!   (docs/data-model.md, "Ability paths"). It reads times, not point numbers, because
//!   the order of points within one second is arbitrary.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::Hash;

use crate::{BASELINE_FLOOR, VERDICT_FLOOR};

pub const OPENING_POINTS: usize = 4;
/// An ability caps at 4 points: the unlock and three upgrades.
pub const MAX_LEVEL: usize = 4;
/// Two games share a path when their first two maxes match, in order.
pub const PATH_LENGTH: usize = 2;
/// The top path is "common" from this share of the games with a path.
pub const COMMON_SHARE: f64 = 0.25;
pub const PATHS_LISTED: usize = 3;

/// One of the player's games on a hero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    pub won: bool,
    /// Ability ids in point order.
    pub points: Vec<i64>,
}

/// The most common value, how many games had it, and how many games were considered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Modal<T> {
    pub value: T,
    pub games: i64,
    pub considered: i64,
}

/// The two facts about a set of games.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub games: i64,
    /// Over the games with a full opening.
    pub opening: Option<Modal<Vec<i64>>>,
    /// Over the games that maxed anything.
    pub first_maxed: Option<Modal<i64>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Split {
    pub wins: Facts,
    pub losses: Facts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub overall: Facts,
    /// None unless BOTH sides have enough games to be worth reading.
    pub split: Option<Split>,
}

/// The most frequent value; the one seen first wins a tie.
fn modal<T: Eq + Hash + Clone>(values: Vec<T>) -> Option<Modal<T>> {
    let mut counts: HashMap<&T, i64> = HashMap::new();
    for value in &values {
        *counts.entry(value).or_default() += 1;
    }
    let best = *counts.values().max()?;
    let value = values.iter().find(|value| counts[value] == best)?.clone();
    Some(Modal { value, games: best, considered: values.len() as i64 })
}

/// The ability that gets its 4th point first, or None in a short game.
fn first_maxed_ability(points: &[i64]) -> Option<i64> {
    let mut counts: HashMap<i64, usize> = HashMap::new();
    points.iter().copied().find(|ability| {
        let count = counts.entry(*ability).or_default();
        *count += 1;
        *count == MAX_LEVEL
    })
}

fn facts<'a>(games: impl Iterator<Item = &'a Game> + Clone) -> Facts {
    let openings = games.clone().filter_map(|g| g.points.get(..OPENING_POINTS)).map(<[i64]>::to_vec).collect();
    let firsts = games.clone().filter_map(|g| first_maxed_ability(&g.points)).collect();
    Facts { games: games.count() as i64, opening: modal(openings), first_maxed: modal(firsts) }
}

/// Opening and first-maxed ability over all games, and the wins/losses split when each
/// side has at least VERDICT_FLOOR games.
pub fn summarize(games: &[Game]) -> Summary {
    let wins = facts(games.iter().filter(|g| g.won));
    let losses = facts(games.iter().filter(|g| !g.won));
    let enough = wins.games >= VERDICT_FLOOR && losses.games >= VERDICT_FLOOR;
    Summary { overall: facts(games.iter()), split: enough.then_some(Split { wins, losses }) }
}

// ── Ability paths: the order abilities are maxed, and when ───────────────────

/// One player's game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathGame {
    /// None or 0: anonymized, nobody in particular.
    pub account_id: Option<i64>,
    /// Every (ability_id, game_time_s), in any order.
    pub points: Vec<(i64, Option<i64>)>,
}

impl PathGame {
    fn known_account(&self) -> Option<i64> {
        self.account_id.filter(|id| *id != 0)
    }
}

/// When each ability's points were taken, earliest first. None when one of them has no
/// time, since any of the points could then be the missing one.
fn times_by_ability(game: &PathGame) -> BTreeMap<i64, Option<Vec<i64>>> {
    let mut taken: BTreeMap<i64, Vec<Option<i64>>> = BTreeMap::new();
    for (ability, time_s) in &game.points {
        taken.entry(*ability).or_default().push(*time_s);
    }
    let all_known = |times: Vec<Option<i64>>| {
        let mut known: Vec<i64> = times.into_iter().collect::<Option<_>>()?;
        known.sort_unstable();
        Some(known)
    };
    taken.into_iter().map(|(ability, times)| (ability, all_known(times))).collect()
}

fn maxed_count(game: &PathGame) -> usize {
    let mut counts: HashMap<i64, usize> = HashMap::new();
    for (ability, _) in &game.points {
        *counts.entry(*ability).or_default() += 1;
    }
    counts.values().filter(|n| **n >= MAX_LEVEL).count()
}

/// The abilities maxed, in order, up to the first place where the order is unclear: a
/// shared second leaves out everything from the tie on, a missing time everything.
fn known_max_order(game: &PathGame) -> Vec<i64> {
    let maxed = maxed_count(game);
    let mut when: Vec<(i64, i64)> = times_by_ability(game)
        .into_iter()
        .filter_map(|(ability, times)| Some((*times?.get(MAX_LEVEL - 1)?, ability)))
        .collect();
    if when.len() < maxed {
        return Vec::new(); // a maxed ability has an unknown time
    }
    when.sort_unstable();
    let tie = when.windows(2).position(|pair| pair[0].0 == pair[1].0).unwrap_or(when.len());
    when[..tie].iter().map(|(_, ability)| *ability).collect()
}

pub fn has_path(game: &PathGame) -> bool {
    known_max_order(game).len() >= PATH_LENGTH
}

/// One ability path and the games that took it.
#[derive(Debug, Clone, PartialEq)]
pub struct AbilityPath {
    pub abilities: Vec<i64>,
    pub games: i64,
    /// Different identified players.
    pub players: i64,
    /// Of all games with a path.
    pub share: f64,
    /// The ability most often maxed right after the path, over the games that got there.
    pub third: Option<Modal<i64>>,
}

/// The most common paths, and what they rest on.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PathSummary {
    pub games: i64,
    /// Games with a path.
    pub qualifying: i64,
    /// Games with fewer than PATH_LENGTH abilities maxed.
    pub too_short: i64,
    /// Games where a tie or a missing time hides which came first.
    pub order_unknown: i64,
    /// Different players behind the qualifying games.
    pub players: i64,
    /// Qualifying games by anonymized players, who can't be told apart.
    pub unidentified_games: i64,
    pub has_common: bool,
    /// At most PATHS_LISTED, most games first.
    pub paths: Vec<AbilityPath>,
}

fn players<'a>(games: impl Iterator<Item = &'a PathGame>) -> i64 {
    games.filter_map(PathGame::known_account).collect::<HashSet<_>>().len() as i64
}

fn most_common_third(orders: &[&Vec<i64>]) -> Option<Modal<i64>> {
    let thirds: Vec<i64> = orders.iter().filter_map(|order| order.get(PATH_LENGTH).copied()).collect();
    let mut counts: HashMap<i64, i64> = HashMap::new();
    for ability in &thirds {
        *counts.entry(*ability).or_default() += 1;
    }
    let (value, games) = counts.into_iter().min_by_key(|(ability, n)| (Reverse(*n), *ability))?;
    Some(Modal { value, games, considered: thirds.len() as i64 })
}

pub fn path_summary(games: &[PathGame]) -> PathSummary {
    let mut by_path: BTreeMap<Vec<i64>, Vec<(&PathGame, Vec<i64>)>> = BTreeMap::new();
    let mut out = PathSummary { games: games.len() as i64, ..Default::default() };
    for game in games {
        let order = known_max_order(game);
        if maxed_count(game) < PATH_LENGTH {
            out.too_short += 1;
        } else if order.len() < PATH_LENGTH {
            out.order_unknown += 1;
        } else {
            by_path.entry(order[..PATH_LENGTH].to_vec()).or_default().push((game, order));
        }
    }

    let with_path = || by_path.values().flatten().map(|(game, _)| *game);
    out.qualifying = with_path().count() as i64;
    out.players = players(with_path());
    out.unidentified_games = with_path().filter(|game| game.known_account().is_none()).count() as i64;

    let mut paths: Vec<AbilityPath> = by_path
        .iter()
        .map(|(abilities, played)| AbilityPath {
            abilities: abilities.clone(),
            games: played.len() as i64,
            players: players(played.iter().map(|(game, _)| *game)),
            share: played.len() as f64 / out.qualifying as f64,
            third: most_common_third(&played.iter().map(|(_, order)| order).collect::<Vec<_>>()),
        })
        .collect();
    paths.sort_by(|a, b| (b.games, b.players, &a.abilities).cmp(&(a.games, a.players, &b.abilities)));
    out.has_common = paths.first().is_some_and(|top| top.share >= COMMON_SHARE);
    paths.truncate(PATHS_LISTED);
    out.paths = paths;
    out
}

/// Whether a population is worth describing. The floor counts players, not games: one
/// player's games are not independent, and a few people can own a hero's games.
pub fn enough_players(players: i64) -> bool {
    players >= BASELINE_FLOOR
}

/// A median time and the games behind it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Typical {
    /// None below the floor; the count stays.
    pub median_s: Option<f64>,
    pub games: i64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timing {
    /// The first point.
    pub unlocked: Typical,
    /// The fourth, over the games that got that far.
    pub maxed: Typical,
}

fn typical(times: &mut [i64], floor: i64) -> Typical {
    times.sort_unstable();
    let (n, middle) = (times.len(), times.len() / 2);
    let median = || {
        if n % 2 == 1 { times[middle] as f64 } else { (times[middle - 1] + times[middle]) as f64 / 2.0 }
    };
    Typical { median_s: (n > 0 && n as i64 >= floor).then(median), games: n as i64 }
}

/// When each ability is typically unlocked and maxed. A median needs `floor` games.
pub fn ability_timings(games: &[PathGame], floor: i64) -> BTreeMap<i64, Timing> {
    let mut times: BTreeMap<i64, (Vec<i64>, Vec<i64>)> = BTreeMap::new();
    for game in games {
        for (ability, taken) in times_by_ability(game) {
            let Some(taken) = taken else { continue };
            let (unlocked, maxed) = times.entry(ability).or_default();
            unlocked.push(taken[0]);
            maxed.extend(taken.get(MAX_LEVEL - 1));
        }
    }
    times
        .into_iter()
        .map(|(ability, (mut unlocked, mut maxed))| {
            (ability, Timing { unlocked: typical(&mut unlocked, floor), maxed: typical(&mut maxed, floor) })
        })
        .collect()
}
