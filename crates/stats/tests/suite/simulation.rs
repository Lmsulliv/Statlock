//! Simulated players with nothing to find. Every "clear" call about them is false, so the
//! share of clear calls is the error rate, and it must not be more than the 5% that the
//! intervals promise. Seeded, so a run always gives the same numbers.

use std::collections::BTreeMap;

use stats::deaths::no_deaths_verdict;
use stats::family::{FAMILY_ERROR, corrected_z, mean_survives, rate_survives};
use stats::items::compare_item;
use stats::mix::{Cell, FieldGames, Mix};
use stats::{RateComparison, Verdict, Z_CLEAR, mean_t, mean_verdict, rate_gap, verdict};

/// SplitMix64: a tiny generator, good enough to simulate with.
struct Dice(u64);

impl Dice {
    /// From 0 up to 1.
    fn roll(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((x ^ (x >> 31)) >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// How many of `n` games are won at `rate`.
    fn wins(&mut self, n: i64, rate: f64) -> i64 {
        (0..n).filter(|_| self.roll() < rate).count() as i64
    }

    /// Roughly normal, by adding up 12 uniform numbers.
    fn normal(&mut self, mean: f64, spread: f64) -> f64 {
        mean + spread * ((0..12).map(|_| self.roll()).sum::<f64>() - 6.0)
    }
}

fn share(trials: usize, mut happens: impl FnMut() -> bool) -> f64 {
    (0..trials).filter(|_| happens()).count() as f64 / trials as f64
}

/// Plays like the field on every hero, but mostly the one that few others play.
#[test]
fn a_typical_player_with_an_unusual_hero_mix() {
    const MEANS: [f64; 3] = [4.0, 6.0, 8.0];
    let cells = [1, 2, 3].map(|group| Cell { group, era_id: Some(1) });
    let field: BTreeMap<_, _> =
        cells.into_iter().zip([2_000, 6_000, 12_000].map(|games| FieldGames { games, players: None })).collect();
    let mine: BTreeMap<_, _> = cells.into_iter().zip([40, 12, 8]).collect();
    let mix = Mix::new(&mine, &field).unwrap();
    let matched = mix.mean(|cell| MEANS[cell.group - 1]);
    let pooled = (2.0 * 4.0 + 6.0 * 6.0 + 12.0 * 8.0) / 20.0;

    let mut dice = Dice(1);
    let mut season = || -> Vec<f64> {
        [40, 12, 8]
            .iter()
            .zip(MEANS)
            .flat_map(|(n, mean)| (0..*n).map(move |_| mean))
            .map(|m| dice.normal(m, 3.0))
            .collect()
    };
    let seasons: Vec<_> = (0..4_000).map(|_| season()).collect();
    let clear = |baseline: f64| {
        seasons.iter().filter(|s| mean_verdict(s, baseline, Some(mix.size)).is_clear()).count() as f64 / 4_000.0
    };
    let (against_mix, against_pool) = (clear(matched), clear(pooled));
    // A little under 5%: the player's spread also holds the difference between heroes.
    assert!((0.01..=0.06).contains(&against_mix), "{against_mix}");
    assert!(against_pool > 0.9, "the plain average blames the hero mix on the player: {against_pool}");
}

/// Wins 60% on a hero the field wins 50% with. No item does more for them than for anyone.
#[test]
fn a_good_player_gets_no_credit_for_their_items() {
    const GAMES: i64 = 300;
    const FIELD: (f64, f64) = (0.52, 0.48);
    // The field's odds ratio, at the player's own level.
    let odds_ratio = (0.52 / 0.48) / (0.48 / 0.52);
    let without = 0.58;
    let with = without * odds_ratio / (1.0 - without + without * odds_ratio);

    let mut dice = Dice(2);
    // From an item in a tenth of the games to one that is nearly always bought.
    for bought in [30, 100, 200, 285] {
        let (mut fair, mut plain) = (0_u32, 0_u32);
        for _ in 0..4_000 {
            let wins = dice.wins(bought, with);
            let hero_wins = wins + dice.wins(GAMES - bought, without);
            let compared = compare_item((wins, bought), (hero_wins, GAMES), FIELD.0, FIELD.1).unwrap();
            fair += u32::from(compared.verdict(None).is_clear());
            plain += u32::from(verdict(wins, bought, FIELD.0, None).is_clear());
        }
        let (fair, plain) = (f64::from(fair) / 4_000.0, f64::from(plain) / 4_000.0);
        assert!((0.035..=0.065).contains(&fair), "{bought}: {fair}");
        assert!(bought < 100 || plain > 0.4, "{bought}: the field's plain rate credits the item: {plain}");
    }
}

#[test]
fn an_item_that_really_helps_is_still_found() {
    let mut dice = Dice(3);
    let found = share(1_000, || {
        let wins = dice.wins(200, 0.68);
        let hero_wins = wins + dice.wins(100, 0.48);
        let compared = compare_item((wins, 200), (hero_wins, 300), 0.5, 0.5).unwrap();
        compared.verdict(None) == Verdict::ClearStrength
    });
    assert!(found > 0.8, "{found}");
}

/// A digest of 300 comparisons about a typical player: how often does it confirm anything?
#[test]
fn a_whole_digest_of_nothing_confirms_nothing_19_times_in_20() {
    const TESTS: i64 = 100;
    let mut dice = Dice(4);
    let share_each = FAMILY_ERROR / 3.0;
    let mut clear_alone = 0;
    let any_confirmed = share(400, || {
        let mut confirmed = false;
        for i in 0..TESTS {
            let n = 20 + i % 60;
            for _ in 0..2 {
                let wins = dice.wins(n, 0.5);
                clear_alone += i32::from(verdict(wins, n, 0.5, None).is_clear());
                confirmed |= rate_survives(&RateComparison::plain(wins, n, 0.5), share_each, TESTS);
            }
            let values: Vec<f64> = (0..n).map(|_| dice.normal(5.0, 2.0)).collect();
            confirmed |= mean_survives(mean_t(&values, 5.0).unwrap(), n, share_each, TESTS);
        }
        confirmed
    });
    assert!(any_confirmed <= 0.07, "{any_confirmed}");
    let false_clear = f64::from(clear_alone) / (400.0 * 200.0);
    assert!((0.03..=0.06).contains(&false_clear), "each row alone keeps its own 5%: {false_clear}");
}

#[test]
fn a_split_that_means_nothing_is_called_a_win_condition_at_the_promised_rate() {
    let mut dice = Dice(5);
    for (met, not_met, rate) in [(60, 60, 0.5), (20, 100, 0.5), (15, 15, 0.6), (150, 40, 0.45)] {
        let mut clear = |z: f64| {
            share(6_000, || {
                rate_gap(dice.wins(met, rate), met, dice.wins(not_met, rate), not_met, z).unwrap().is_clear()
            })
        };
        let (alone, corrected) = (clear(Z_CLEAR), clear(corrected_z(FAMILY_ERROR, 3)));
        assert!((0.02..=0.065).contains(&alone), "{met} v {not_met}: {alone}");
        assert!(corrected <= 0.025, "{met} v {not_met}: {corrected}");
    }
}

/// 14 clean games in a row are ordinary at 0.1 deaths a game, 60 are not.
#[test]
fn a_run_without_deaths_fools_nobody_more_than_one_time_in_40() {
    let mut dice = Dice(6);
    for games in [10, 30, 100] {
        for rate in [0.02, 0.05, 0.1, 0.2, 0.3] {
            let false_calls =
                share(4_000, || dice.wins(games, rate) == 0 && no_deaths_verdict(games, rate, 1_000.into()).is_clear());
            assert!(false_calls <= 0.03, "{games} games at {rate}: {false_calls}");
        }
    }
}
