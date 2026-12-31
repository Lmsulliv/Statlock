//! The "bought more often against" statistic (docs/data-model.md, "Bought against").

use std::collections::{BTreeSet, HashMap};

use proptest::prelude::*;
use stats::BASELINE_FLOOR;
use stats::bought_against::{
    BoughtAgainst, Difference, PlayerGame, Reason, Side, bought_more_against, buy_rate_difference,
};
use stats::family::t_quantile;

use crate::{close, within};

const ITEM: i64 = 1;
const OTHER_ITEM: i64 = 2;
const FOE: i64 = 99;
const NOT_FOE: i64 = 50;

const FACING: bool = true;
const NOT_FACING: bool = false;

/// One player of a hero, facing FOE or not.
fn play(match_id: i64, hero: i64, facing: bool, bought: bool) -> PlayerGame {
    let enemy = if facing { FOE } else { NOT_FOE };
    PlayerGame { match_id, group: (hero, None), enemy_heroes: BTreeSet::from([enemy]), bought }
}

/// A small seeded generator (SplitMix64), so the random line-ups never change.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn chance(&mut self, rate: f64) -> bool {
        (self.next() as f64 / u64::MAX as f64) < rate
    }

    fn shuffle<T>(&mut self, values: &mut [T]) {
        for i in (1..values.len()).rev() {
            values.swap(i, (self.next() % (i as u64 + 1)) as usize);
        }
    }
}

const HEROES: i64 = 16;

/// 150 random 6v6 matches where the item is bought at one rate against hero 0 and at
/// another against everyone else.
fn lineups(rate_when_facing: f64, rate_otherwise: f64, seed: u64) -> Vec<PlayerGame> {
    let mut random = Random(seed);
    let mut games = Vec::new();
    for match_id in 0..150 {
        let mut picks: Vec<i64> = (0..HEROES).collect();
        random.shuffle(&mut picks);
        let (one, two) = (&picks[..6], &picks[6..12]);
        for (team, enemies) in [(one, two), (two, one)] {
            let rate = if enemies.contains(&0) { rate_when_facing } else { rate_otherwise };
            games.extend(team.iter().map(|hero| PlayerGame {
                match_id,
                group: (*hero, None),
                enemy_heroes: enemies.iter().copied().collect(),
                bought: random.chance(rate),
            }));
        }
    }
    games
}

fn result_with(games: &[PlayerGame], purchases: impl IntoIterator<Item = (i64, i64)>) -> BoughtAgainst {
    bought_more_against(games, &HashMap::from_iter(purchases), ITEM)
}

fn result(games: &[PlayerGame]) -> BoughtAgainst {
    result_with(games, [(ITEM, games.iter().filter(|g| g.bought).count() as i64)])
}

fn listed(found: &BoughtAgainst) -> Vec<i64> {
    found.heroes.iter().map(|h| h.enemy_hero_id).collect()
}

// ── t_quantile ───────────────────────────────────────────────────────────────

#[test]
fn t_quantile_matches_the_published_table() {
    for (p, df, expected) in [(0.975, 29, 2.0452), (0.995, 60, 2.6603), (0.9995, 30, 3.6460), (0.9995, 120, 3.3735)] {
        assert!(within(t_quantile(p, df), expected, 1e-3), "p {p}, df {df}: {}", t_quantile(p, df));
    }
}

/// ln(gamma(x)) for a multiple of one half, from gamma(x) = (x - 1) * gamma(x - 1).
fn ln_gamma(x: f64) -> f64 {
    if x == 0.5 {
        std::f64::consts::PI.sqrt().ln()
    } else if x == 1.0 {
        0.0
    } else {
        (x - 1.0).ln() + ln_gamma(x - 1.0)
    }
}

/// P(T > t) for Student's t, by Simpson's rule on its density.
fn upper_tail(t: f64, df: i64) -> f64 {
    let df = df as f64;
    let scale = (ln_gamma((df + 1.0) / 2.0) - ln_gamma(df / 2.0)).exp() / (df * std::f64::consts::PI).sqrt();
    let (steps, width) = (4000, 60.0 / 4000.0);
    let weighted = |i: i32| {
        let weight = if i == 0 || i == steps { 1.0 } else { f64::from(2 + 2 * (i % 2)) };
        weight * (1.0 + (t + f64::from(i) * width).powi(2) / df).powf(-(df + 1.0) / 2.0)
    };
    scale * (0..=steps).map(weighted).sum::<f64>() * width / 3.0
}

/// The correction divides 5% by thousands of pairs, where tables stop.
#[test]
fn t_quantile_holds_far_into_the_tail() {
    let tail = 0.025 / 7000.0;
    for df in [29, 60, 245] {
        let found = upper_tail(t_quantile(1.0 - tail, df), df);
        assert!(within(found, tail, 0.05 * tail), "df {df}: {found}");
    }
}

// ── The estimate ─────────────────────────────────────────────────────────────

#[test]
fn the_difference_is_the_weighted_average_of_the_groups() {
    // Hero 1: 3/4 facing, 1/4 not: +0.5, weight 4*4/8 = 2.
    // Hero 2: 1/2 facing, 1/6 not: +0.333, weight 2*6/8 = 1.5.
    let mut games: Vec<PlayerGame> = (0..4).map(|i| play(i, 1, FACING, i < 3)).collect();
    games.extend((0..4).map(|i| play(10 + i, 1, NOT_FACING, i < 1)));
    games.extend((0..2).map(|i| play(20 + i, 2, FACING, i < 1)));
    games.extend((0..6).map(|i| play(30 + i, 2, NOT_FACING, i < 1)));
    let found = buy_rate_difference(&games, FOE, 1);
    assert!(close(found.difference, (2.0 * 0.5 + 1.5 / 3.0) / 3.5));
    assert_eq!(found.facing, Side { matches: 6, players: 6, buyers: 4 });
    assert_eq!(found.not_facing, Side { matches: 10, players: 10, buyers: 2 });
}

/// Simpson's paradox: hero 1 always buys it and mostly faces FOE, hero 2 never buys it
/// and mostly doesn't. The pooled rates differ a lot, but neither hero's rate does.
#[test]
fn mixed_groups_do_not_create_a_difference() {
    let mut games: Vec<PlayerGame> = (0..100).map(|i| play(i, 1, i < 80, true)).collect();
    games.extend((0..100).map(|i| play(100 + i, 2, i < 20, false)));
    assert!(close(buy_rate_difference(&games, FOE, 1).difference, 0.0));
    assert!(result(&games).heroes.is_empty());
}

// ── Properties ───────────────────────────────────────────────────────────────

/// Any player-games in which FOE is faced in some matches and not in others.
fn player_games() -> impl Strategy<Value = Vec<PlayerGame>> {
    let row = (0_i64..=12, 1_i64..=3, any::<bool>(), any::<bool>());
    (prop::collection::vec(row, 1..=40), any::<[bool; 4]>()).prop_map(|(rows, bought)| {
        let mut games: Vec<PlayerGame> =
            rows.into_iter().map(|(m, hero, facing, b)| play(m, hero, facing, b)).collect();
        for (match_id, (facing, bought)) in (20..).zip([FACING, NOT_FACING, FACING, NOT_FACING].into_iter().zip(bought))
        {
            games.push(play(match_id, 1, facing, bought));
        }
        games
    })
}

fn same_numbers(a: Difference, b: Difference) -> bool {
    within(a.difference, b.difference, 1e-9) && within(a.ci_low, b.ci_low, 1e-9) && within(a.ci_high, b.ci_high, 1e-9)
}

proptest! {
    #[test]
    fn the_interval_contains_the_estimate_and_stays_in_range(games in player_games(), pairs in 1_i64..=10_000) {
        let found = buy_rate_difference(&games, FOE, pairs);
        prop_assert!(-1.0 <= found.ci_low && found.ci_low <= found.difference);
        prop_assert!(found.difference <= found.ci_high && found.ci_high <= 1.0);
    }

    #[test]
    fn row_order_does_not_matter(
        (games, shuffled) in player_games().prop_flat_map(|g| (Just(g.clone()), Just(g).prop_shuffle())),
    ) {
        prop_assert!(same_numbers(buy_rate_difference(&shuffled, FOE, 5), buy_rate_difference(&games, FOE, 5)));
    }

    #[test]
    fn swapping_bought_and_not_bought_flips_the_sign(games in player_games()) {
        let found = buy_rate_difference(&games, FOE, 5);
        let opposite: Vec<PlayerGame> =
            games.into_iter().map(|g| PlayerGame { bought: !g.bought, ..g }).collect();
        let mirrored =
            Difference { difference: -found.difference, ci_low: -found.ci_high, ci_high: -found.ci_low, ..found };
        prop_assert!(same_numbers(buy_rate_difference(&opposite, FOE, 5), mirrored));
    }

    #[test]
    fn a_group_with_only_one_side_changes_nothing(games in player_games()) {
        let before = buy_rate_difference(&games, FOE, 5);
        let mut more = games;
        more.extend((0..50).map(|i| play(100 + i, 9, FACING, true)));
        prop_assert_eq!(buy_rate_difference(&more, FOE, 5), before);
    }

    /// The point of clustering by match: ten copies of a match's players are still one
    /// match. Independent rows would shrink the interval by a factor of 3.
    #[test]
    fn repeating_players_inside_a_match_adds_no_certainty(games in player_games()) {
        let copies = vec![games.clone(); 10].concat();
        prop_assert!(same_numbers(buy_rate_difference(&copies, FOE, 5), buy_rate_difference(&games, FOE, 5)));
    }

    #[test]
    fn more_comparisons_never_narrow_the_interval(games in player_games(), a in 1_i64..=5000, b in 1_i64..=5000) {
        let few = buy_rate_difference(&games, FOE, a.min(b));
        let many = buy_rate_difference(&games, FOE, a.max(b));
        prop_assert!(many.ci_low <= few.ci_low + 1e-12);
        prop_assert!(many.ci_high >= few.ci_high - 1e-12);
    }

    #[test]
    fn an_item_everyone_or_nobody_buys_lists_nothing(bought in any::<bool>(), n in BASELINE_FLOOR..=60) {
        let games: Vec<PlayerGame> = (0..2 * n).map(|i| play(i, 1, i % 2 == 0, bought)).collect();
        prop_assert!(result_with(&games, [(ITEM, 2 * n)]).heroes.is_empty());
    }
}

// ── Listing ──────────────────────────────────────────────────────────────────

#[test]
fn a_clear_relationship_is_listed_alone() {
    let found = result(&lineups(0.6, 0.1, 1));
    assert_eq!((found.reason, listed(&found)), (None, vec![0]));
    let hero = found.heroes[0].difference;
    assert!(hero.ci_low > 0.0 && within(hero.difference, 0.5, 0.1), "{hero:?}");
}

/// The correction allows a false listing now and then (34 of 1000 seeds when measured,
/// seed 0 among them), so these are seeds without one.
#[test]
fn no_relationship_lists_nothing() {
    for seed in 1..=5 {
        let found = result(&lineups(0.3, 0.3, seed));
        assert_eq!((found.reason, listed(&found)), (Some(Reason::NoneFound), vec![]), "seed {seed}");
        assert_eq!(found.heroes_tested, HEROES);
    }
}

#[test]
fn bought_less_often_is_not_listed() {
    assert!(!listed(&result(&lineups(0.05, 0.6, 1))).contains(&0));
}

/// An otherwise overwhelming difference: always bought against FOE, never otherwise.
#[test]
fn the_match_floor_is_exact() {
    let facing = |matches| {
        let mut games: Vec<PlayerGame> = (0..matches).map(|i| play(i, 1, FACING, true)).collect();
        games.extend((0..100).map(|i| play(100 + i, 1, NOT_FACING, false)));
        let found = result_with(&games, [(ITEM, BASELINE_FLOOR)]);
        (found.reason, listed(&found))
    };
    assert_eq!(facing(BASELINE_FLOOR), (None, vec![FOE]));
    assert_eq!(facing(BASELINE_FLOOR - 1), (Some(Reason::TooFewMatches), vec![]));
}

#[test]
fn an_item_below_the_purchase_floor_is_not_tested() {
    let found = result_with(&lineups(0.6, 0.1, 1), [(ITEM, BASELINE_FLOOR - 1), (OTHER_ITEM, 500)]);
    assert_eq!((found.reason, listed(&found)), (Some(Reason::TooFewPurchases), vec![]));
    assert_eq!((found.purchases, found.heroes_tested), (BASELINE_FLOOR - 1, 0));
}

/// Other items widen this item's interval; those below the floor don't count.
#[test]
fn every_pair_at_the_scope_is_corrected_for() {
    let games = lineups(0.6, 0.1, 1);
    let alone = result_with(&games, [(ITEM, 200)]);
    let others = (10..110).map(|item| (item, 500));
    let crowded = result_with(&games, [(ITEM, 200), (OTHER_ITEM, 5)].into_iter().chain(others));
    assert_eq!((alone.pairs_tested, crowded.pairs_tested), (HEROES, HEROES * 101));
    assert!(crowded.heroes[0].difference.ci_low < alone.heroes[0].difference.ci_low);
}

#[test]
fn no_games_at_all() {
    let found = result_with(&[], []);
    assert_eq!((found.reason, listed(&found), found.pairs_tested), (Some(Reason::TooFewMatches), vec![], 0));
}
