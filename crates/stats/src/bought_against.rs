//! Which enemy heroes an item is bought more often against (docs/data-model.md, "Bought
//! against"). This measures what players buy, never whether the item works.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::Serialize;

use crate::BASELINE_FLOOR;
use crate::num::fsum;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    TooFewMatches,
    TooFewPurchases,
    NoneFound,
}

/// Chance of any false listing across every pair tested at the scope (two-sided).
pub const FAMILY_ERROR: f64 = 0.05;

/// A bound this close to zero is float rounding, not a difference.
const ROUNDING: f64 = 1e-9;

/// One player in one match, for one item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerGame {
    pub match_id: i64,
    /// Players compared with each other: (hero, era).
    pub group: (i64, Option<i64>),
    pub enemy_heroes: BTreeSet<i64>,
    pub bought: bool,
}

impl PlayerGame {
    fn faces(&self, enemy: i64) -> bool {
        self.enemy_heroes.contains(&enemy)
    }
}

/// One side of a comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Side {
    pub matches: i64,
    pub players: i64,
    pub buyers: i64,
}

/// Buy rate facing an enemy minus buy rate not facing it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Difference {
    pub difference: f64,
    pub ci_low: f64,
    pub ci_high: f64,
    pub facing: Side,
    pub not_facing: Side,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct EnemyDifference {
    pub enemy_hero_id: i64,
    #[serde(flatten)]
    pub difference: Difference,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BoughtAgainst {
    /// Why no hero is listed.
    pub reason: Option<Reason>,
    pub purchases: i64,
    pub heroes_tested: i64,
    pub pairs_tested: i64,
    /// Clearest first.
    pub heroes: Vec<EnemyDifference>,
}

/// The enemy heroes `item_id` is bought clearly more often against.
///
/// `games` is about that item. `purchases_by_item` covers every item in the same
/// player-games: the correction needs to know how many pairs a reader could browse.
pub fn bought_more_against(games: &[PlayerGame], purchases_by_item: &HashMap<i64, i64>, item_id: i64) -> BoughtAgainst {
    let enemies = enemies_over_floor(games);
    let items = purchases_by_item.values().filter(|count| **count >= BASELINE_FLOOR).count();
    let purchases = purchases_by_item.get(&item_id).copied().unwrap_or(0);
    let pairs_tested = (enemies.len() * items) as i64;
    let mut out = BoughtAgainst { reason: None, purchases, heroes_tested: 0, pairs_tested, heroes: Vec::new() };
    if enemies.is_empty() {
        out.reason = Some(Reason::TooFewMatches);
        return out;
    }
    if purchases < BASELINE_FLOOR {
        out.reason = Some(Reason::TooFewPurchases);
        return out;
    }
    out.heroes_tested = enemies.len() as i64;
    out.heroes = enemies
        .into_iter()
        .map(|enemy| EnemyDifference {
            enemy_hero_id: enemy,
            difference: buy_rate_difference(games, enemy, pairs_tested),
        })
        .filter(|found| found.difference.ci_low > ROUNDING)
        .collect();
    // `enemies` is in id order and the sort is stable, so ties stay in id order.
    out.heroes.sort_by(|a, b| b.difference.ci_low.total_cmp(&a.difference.ci_low));
    if out.heroes.is_empty() {
        out.reason = Some(Reason::NoneFound);
    }
    out
}

/// Buy rate facing `enemy` minus buy rate not facing it, within groups, with an
/// interval corrected for `pairs_tested` comparisons.
///
/// Needs a group with players on both sides, in at least two matches on each side.
///
/// The estimate is the Mantel-Haenszel weighted difference (each group is compared with
/// itself, then the groups are averaged by size). It is computed as a regression on
/// values centred on their group's mean, which gives the same number and also the
/// per-match sums the cluster-robust standard error is made of (one that treats players
/// in the same match as related, not independent).
pub fn buy_rate_difference(games: &[PlayerGame], enemy: i64, pairs_tested: i64) -> Difference {
    let compared = with_both_sides(games, enemy);
    let facing_share = group_means(&compared, |g| g.faces(enemy));
    let buy_rate = group_means(&compared, |g| g.bought);

    // Per match: how much it says about facing vs. not, and what it says.
    let mut per_match: BTreeMap<i64, (f64, f64)> = BTreeMap::new();
    for g in &compared {
        let facing = f64::from(g.faces(enemy)) - facing_share[&g.group];
        let (weight, evidence) = per_match.entry(g.match_id).or_default();
        *weight += facing * facing;
        *evidence += facing * (f64::from(g.bought) - buy_rate[&g.group]);
    }
    let total_weight = fsum(per_match.values().map(|(weight, _)| *weight));
    let difference = fsum(per_match.values().map(|(_, evidence)| *evidence)) / total_weight;

    let matches = per_match.len() as f64;
    let leftover = fsum(per_match.values().map(|(weight, evidence)| (evidence - difference * weight).powi(2)));
    let standard_error = (leftover * matches / (matches - 1.0)).sqrt() / total_weight;

    let facing = side(compared.iter().copied().filter(|g| g.faces(enemy)));
    let not_facing = side(compared.iter().copied().filter(|g| !g.faces(enemy)));
    let freedom = facing.matches.min(not_facing.matches) - 1;
    let margin = standard_error * t_quantile(1.0 - FAMILY_ERROR / 2.0 / pairs_tested as f64, freedom);
    Difference {
        difference,
        ci_low: (difference - margin).max(-1.0),
        ci_high: (difference + margin).min(1.0),
        facing,
        not_facing,
    }
}

/// Student-t quantile, by the Cornish-Fisher expansion around the normal one
/// (Abramowitz & Stegun 26.7.5). The t tables can't serve here: the correction needs
/// levels far beyond any of them. Accurate from about 29 degrees of freedom, which the
/// match floor guarantees.
pub fn t_quantile(p: f64, df: i64) -> f64 {
    let z = normal_quantile(p);
    let df = df as f64;
    z + (z.powi(3) + z) / (4.0 * df)
        + (5.0 * z.powi(5) + 16.0 * z.powi(3) + 3.0 * z) / (96.0 * df.powi(2))
        + (3.0 * z.powi(7) + 19.0 * z.powi(5) + 17.0 * z.powi(3) - 15.0 * z) / (384.0 * df.powi(3))
        + (79.0 * z.powi(9) + 776.0 * z.powi(7) + 1482.0 * z.powi(5) - 1920.0 * z.powi(3) - 945.0 * z)
            / (92160.0 * df.powi(4))
}

// Coefficients of Wichura's algorithm AS241 (Applied Statistics 37, 1988), highest
// power first.
const CENTRAL_NUM: [f64; 8] = [
    2509.0809287301227,
    33430.57558358813,
    67265.7709270087,
    45921.95393154987,
    13731.69376550946,
    1971.5909503065513,
    133.14166789178438,
    3.3871328727963665,
];
const CENTRAL_DEN: [f64; 8] = [
    5226.495278852854,
    28729.085735721943,
    39307.89580009271,
    21213.794301586597,
    5394.196021424751,
    687.1870074920579,
    42.31333070160091,
    1.0,
];
const MIDDLE_NUM: [f64; 8] = [
    0.0007745450142783414,
    0.022723844989269184,
    0.2417807251774506,
    1.2704582524523684,
    3.6478483247632045,
    5.769497221460691,
    4.630337846156546,
    1.4234371107496835,
];
const MIDDLE_DEN: [f64; 8] = [
    1.0507500716444169e-09,
    0.0005475938084995345,
    0.015198666563616457,
    0.14810397642748008,
    0.6897673349851,
    1.6763848301838038,
    2.053191626637759,
    1.0,
];
const TAIL_NUM: [f64; 8] = [
    2.0103343992922881e-07,
    2.7115555687434876e-05,
    0.0012426609473880784,
    0.026532189526576124,
    0.29656057182850487,
    1.7848265399172913,
    5.463784911164114,
    6.657904643501103,
];
const TAIL_DEN: [f64; 8] = [
    2.0442631033899397e-15,
    1.421511758316446e-07,
    1.8463183175100548e-05,
    0.0007868691311456133,
    0.014875361290850615,
    0.1369298809227358,
    0.599832206555888,
    1.0,
];

fn polynomial(coefficients: &[f64], x: f64) -> f64 {
    coefficients.iter().fold(0.0, |sum, c| sum * x + c)
}

/// Quantile of the standard normal distribution for 0 < p < 1 (AS241). There is no
/// closed form, so it is a ratio of polynomials, accurate to about 16 digits.
fn normal_quantile(p: f64) -> f64 {
    let q = p - 0.5;
    if q.abs() <= 0.425 {
        let r = 0.180625 - q * q;
        return q * polynomial(&CENTRAL_NUM, r) / polynomial(&CENTRAL_DEN, r);
    }
    let r = (-(if q <= 0.0 { p } else { 1.0 - p }).ln()).sqrt();
    let x = if r <= 5.0 {
        polynomial(&MIDDLE_NUM, r - 1.6) / polynomial(&MIDDLE_DEN, r - 1.6)
    } else {
        polynomial(&TAIL_NUM, r - 5.0) / polynomial(&TAIL_DEN, r - 5.0)
    };
    if q < 0.0 { -x } else { x }
}

/// Enemy heroes with enough matches on both sides of the comparison, by id.
fn enemies_over_floor(games: &[PlayerGame]) -> Vec<i64> {
    let enemies: BTreeSet<i64> = games.iter().flat_map(|g| g.enemy_heroes.iter().copied()).collect();
    enemies.into_iter().filter(|enemy| has_enough_matches(&with_both_sides(games, *enemy), *enemy)).collect()
}

fn has_enough_matches(compared: &[&PlayerGame], enemy: i64) -> bool {
    let (facing, not_facing): (Vec<&PlayerGame>, Vec<&PlayerGame>) = compared.iter().partition(|g| g.faces(enemy));
    let matches = |games: Vec<&PlayerGame>| games.iter().map(|g| g.match_id).collect::<HashSet<_>>().len() as i64;
    matches(facing).min(matches(not_facing)) >= BASELINE_FLOOR
}

/// The player-games in groups that have players facing `enemy` and players not. Any
/// other group has nothing to compare.
fn with_both_sides(games: &[PlayerGame], enemy: i64) -> Vec<&PlayerGame> {
    let groups =
        |faces: bool| -> HashSet<_> { games.iter().filter(|g| g.faces(enemy) == faces).map(|g| g.group).collect() };
    let (facing, not_facing) = (groups(true), groups(false));
    games.iter().filter(|g| facing.contains(&g.group) && not_facing.contains(&g.group)).collect()
}

fn group_means(games: &[&PlayerGame], value: impl Fn(&PlayerGame) -> bool) -> HashMap<(i64, Option<i64>), f64> {
    let mut totals: HashMap<_, (i64, i64)> = HashMap::new();
    for g in games {
        let (total, n) = totals.entry(g.group).or_default();
        *total += i64::from(value(g));
        *n += 1;
    }
    totals.into_iter().map(|(group, (total, n))| (group, total as f64 / n as f64)).collect()
}

fn side<'a>(games: impl Iterator<Item = &'a PlayerGame> + Clone) -> Side {
    Side {
        matches: games.clone().map(|g| g.match_id).collect::<HashSet<_>>().len() as i64,
        players: games.clone().count() as i64,
        buyers: games.filter(|g| g.bought).count() as i64,
    }
}
