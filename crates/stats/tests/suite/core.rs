//! Wilson interval, shrinkage, the win-rate verdict and the split tier.

use proptest::prelude::*;
use stats::{
    BASELINE_FLOOR, SHRINKAGE_K, SplitTier, VERDICT_FLOOR, Verdict, Z_CLEAR, Z_LEAN, baseline_is_thin, games_to_floor,
    rate_priority, shrunk_rate, split_tier, verdict, wilson_interval,
};

use crate::{close, within};

/// (wins, n) with 0 <= wins <= n.
fn wins_and_n(min_n: i64, max_n: i64) -> impl Strategy<Value = (i64, i64)> {
    (min_n..=max_n).prop_flat_map(|n| (0..=n, Just(n)))
}

/// A probability, with the exact ends 0 and 1 included.
fn any_rate() -> impl Strategy<Value = f64> {
    prop_oneof![8 => 0.0..=1.0, 1 => Just(0.0), 1 => Just(1.0)]
}

fn wilson95(wins: i64, n: i64) -> (f64, f64) {
    wilson_interval(wins, n, Z_CLEAR)
}

fn shrunk(wins: i64, n: i64, global_rate: f64) -> f64 {
    shrunk_rate(wins, n, global_rate, SHRINKAGE_K)
}

// ── wilson_interval ──────────────────────────────────────────────────────────

#[test]
fn wilson_matches_a_published_example() {
    // Wallis 2013, "Binomial confidence intervals and contingency tests": w = 1,
    // n = 10. By hand: center = 0.211016, halfwidth = 0.193139.
    let (low, high) = wilson95(1, 10);
    assert!(within(low, 0.0179, 1e-3), "{low}");
    assert!(within(high, 0.4042, 1e-3), "{high}");
}

#[test]
fn wilson_is_symmetric_at_half() {
    let (low, high) = wilson95(5, 10);
    assert!(close((low + high) / 2.0, 0.5));
    assert!(close(low, 1.0 - high));
}

#[test]
fn wilson_without_games_is_total_ignorance() {
    assert_eq!(wilson95(0, 0), (0.0, 1.0));
}

#[test]
fn wilson_of_one_win_only_pulls_the_lower_bound_in() {
    let (low, high) = wilson95(1, 1);
    assert_eq!(high, 1.0);
    assert!(0.0 < low && low < 1.0);
}

#[test]
fn wilson_of_one_loss_mirrors_one_win() {
    let (loss_low, loss_high) = wilson95(0, 1);
    let (win_low, _) = wilson95(1, 1);
    assert_eq!(loss_low, 0.0);
    assert!(close(loss_high, 1.0 - win_low));
}

#[test]
fn wilson_of_only_wins_keeps_the_upper_bound_at_one() {
    let (low, high) = wilson95(20, 20);
    assert_eq!(high, 1.0);
    assert!(0.0 < low && low < 1.0);
    // The closed form of the lower bound when w = n is n / (n + z^2).
    assert!(close(low, 20.0 / (20.0 + 1.96_f64.powi(2))));
}

#[test]
fn wilson_of_only_losses_keeps_the_lower_bound_at_zero() {
    let (low, high) = wilson95(0, 20);
    assert_eq!(low, 0.0);
    assert!(0.0 < high && high < 1.0);
}

proptest! {
    #[test]
    fn wilson_stays_in_the_unit_interval((wins, n) in wins_and_n(0, 10_000)) {
        let (low, high) = wilson95(wins, n);
        prop_assert!(0.0 <= low && low <= high && high <= 1.0);
    }

    #[test]
    fn wilson_contains_the_observed_rate((wins, n) in wins_and_n(1, 10_000)) {
        let (low, high) = wilson95(wins, n);
        let rate = wins as f64 / n as f64;
        prop_assert!(low <= rate && rate <= high);
    }

    /// Doubling the sample at the same win rate strictly narrows the interval. Rates of
    /// 0 and 1 are left out: one end is pinned there, which hides the comparison.
    #[test]
    fn wilson_narrows_with_more_data((wins, n) in wins_and_n(2, 5_000)) {
        prop_assume!(0 < wins && wins < n);
        let (low, high) = wilson95(wins, n);
        let (low_twice, high_twice) = wilson95(wins * 2, n * 2);
        prop_assert!(high - low > high_twice - low_twice);
    }

    #[test]
    fn wilson_mirrors_when_wins_and_losses_swap((wins, n) in wins_and_n(1, 10_000)) {
        let (low, high) = wilson95(wins, n);
        let (mirrored_low, mirrored_high) = wilson95(n - wins, n);
        prop_assert!(close(low, 1.0 - mirrored_high));
        prop_assert!(close(high, 1.0 - mirrored_low));
    }
}

// ── shrunk_rate ──────────────────────────────────────────────────────────────

#[test]
fn a_few_games_barely_move_off_the_global_rate() {
    // (3 + 10 * 0.5) / (3 + 10) = 8/13
    assert!(close(shrunk(3, 3, 0.5), 8.0 / 13.0));
}

#[test]
fn many_games_are_dominated_by_the_own_record() {
    // (30 + 5) / (40 + 10) = 0.7
    assert!(close(shrunk(30, 40, 0.5), 0.7));
}

#[test]
fn no_games_shrink_to_the_global_rate() {
    assert!(close(shrunk(0, 0, 0.43), 0.43));
}

#[test]
fn shrinkage_fades_as_games_grow() {
    let gaps = [10, 100, 1000].map(|n| (shrunk(n * 6 / 10, n, 0.5) - 0.6).abs());
    assert!(gaps[0] > gaps[1] && gaps[1] > gaps[2], "{gaps:?}");
}

proptest! {
    /// Closer than 1e-9, float rounding can't place it strictly between the two.
    #[test]
    fn the_shrunk_rate_lies_between_the_own_and_the_global_rate(
        (wins, n) in wins_and_n(1, 10_000), global_rate in any_rate(),
    ) {
        let own = wins as f64 / n as f64;
        prop_assume!((own - global_rate).abs() > 1e-9);
        let adjusted = shrunk(wins, n, global_rate);
        prop_assert!(own.min(global_rate) < adjusted && adjusted < own.max(global_rate));
    }
}

// ── verdict ──────────────────────────────────────────────────────────────────

#[test]
fn verdict_tiers() {
    let cases = [
        // Below the floor even a perfect record earns nothing.
        (2, 2, Verdict::NotEnoughData),
        (0, 2, Verdict::NotEnoughData),
        (4, 4, Verdict::NotEnoughData),
        (0, 0, Verdict::NotEnoughData),
        (90, 100, Verdict::ClearStrength),
        (10, 100, Verdict::ClearWeakness),
        // The 95% band still includes 0.5, the 70% band doesn't, and the shrunk rate agrees.
        (1, 5, Verdict::LeaningWeakness),
        (4, 5, Verdict::LeaningStrength),
        (5, 10, Verdict::NotEnoughData),
    ];
    for (wins, n, expected) in cases {
        assert_eq!(verdict(wins, n, 0.5, None), expected, "{wins}/{n}");
    }
}

/// Whether the band at `z` lies wholly on one side of the global rate.
fn band_excludes(wins: i64, n: i64, global_rate: f64, z: f64) -> bool {
    let (low, high) = wilson_interval(wins, n, z);
    low > global_rate || high < global_rate
}

#[test]
fn a_leaning_call_appears_at_the_70_band_but_not_at_80() {
    assert!(!band_excludes(5, 7, 0.5, Z_CLEAR));
    assert!(!band_excludes(5, 7, 0.5, 1.2816)); // the 80% band
    assert!(band_excludes(5, 7, 0.5, Z_LEAN));
    assert_eq!(verdict(5, 7, 0.5, None), Verdict::LeaningStrength);
}

#[test]
fn a_record_the_70_band_still_covers_stays_muted() {
    assert!(!band_excludes(6, 10, 0.5, Z_LEAN));
    assert_eq!(verdict(6, 10, 0.5, None), Verdict::NotEnoughData);
}

proptest! {
    #[test]
    fn a_clear_verdict_is_exactly_the_95_exclusion_rule(
        (wins, n) in wins_and_n(0, 10_000), global_rate in any_rate(),
    ) {
        let (low, high) = wilson95(wins, n);
        match verdict(wins, n, global_rate, None) {
            Verdict::ClearStrength => prop_assert!(low > global_rate),
            Verdict::ClearWeakness => prop_assert!(high < global_rate),
            _ if n >= VERDICT_FLOOR => prop_assert!(low <= global_rate && global_rate <= high),
            _ => {}
        }
    }

    #[test]
    fn a_verdict_points_the_way_the_raw_rate_does(
        (wins, n) in wins_and_n(1, 10_000), global_rate in any_rate(),
    ) {
        let own = wins as f64 / n as f64;
        match verdict(wins, n, global_rate, None) {
            Verdict::ClearStrength | Verdict::LeaningStrength => prop_assert!(own > global_rate),
            Verdict::ClearWeakness | Verdict::LeaningWeakness => prop_assert!(own < global_rate),
            Verdict::NotEnoughData => {}
        }
    }
}

// ── verdict: the baseline sample floor ───────────────────────────────────────
// 150 of 200 against 0.5 is a clear strength on its own, so only the size of the
// baseline decides whether the verdict is allowed.

#[test]
fn a_healthy_baseline_keeps_the_verdict() {
    assert_eq!(verdict(150, 200, 0.5, None), Verdict::ClearStrength);
    assert_eq!(verdict(150, 200, 0.5, Some(10_000)), Verdict::ClearStrength);
}

#[test]
fn a_thin_baseline_earns_no_verdict() {
    assert_eq!(verdict(150, 200, 0.5, Some(BASELINE_FLOOR - 1)), Verdict::NotEnoughData);
    assert_eq!(verdict(50, 200, 0.5, Some(1)), Verdict::NotEnoughData);
}

#[test]
fn a_baseline_exactly_at_the_floor_counts() {
    assert_eq!(verdict(150, 200, 0.5, Some(BASELINE_FLOOR)), Verdict::ClearStrength);
}

#[test]
fn thin_means_some_games_but_too_few() {
    assert!(!baseline_is_thin(0)); // no baseline, not a thin one
    assert!(baseline_is_thin(1));
    assert!(baseline_is_thin(BASELINE_FLOOR - 1));
    assert!(!baseline_is_thin(BASELINE_FLOOR));
}

proptest! {
    #[test]
    fn a_healthy_baseline_never_changes_the_verdict(
        (wins, n) in wins_and_n(0, 10_000), global_rate in any_rate(), baseline_n in BASELINE_FLOOR..=10_000_000,
    ) {
        prop_assert_eq!(verdict(wins, n, global_rate, Some(baseline_n)), verdict(wins, n, global_rate, None));
    }

    #[test]
    fn a_thin_baseline_never_earns_a_verdict(
        (wins, n) in wins_and_n(0, 10_000), global_rate in any_rate(), baseline_n in 1..BASELINE_FLOOR,
    ) {
        prop_assert_eq!(verdict(wins, n, global_rate, Some(baseline_n)), Verdict::NotEnoughData);
    }
}

// ── split_tier ───────────────────────────────────────────────────────────────

fn disjoint(a: (i64, i64), b: (i64, i64), z: f64) -> bool {
    let (low_a, high_a) = wilson_interval(a.0, a.1, z);
    let (low_b, high_b) = wilson_interval(b.0, b.1, z);
    low_a >= high_b || low_b >= high_a
}

#[test]
fn a_split_is_clear_when_the_95_bands_are_disjoint_whichever_side_is_higher() {
    assert_eq!(split_tier(90, 100, 10, 100), Some(SplitTier::Clear));
    assert_eq!(split_tier(10, 100, 90, 100), Some(SplitTier::Clear));
}

#[test]
fn a_split_leans_when_only_the_70_bands_are_disjoint() {
    assert!(!disjoint((8, 10), (3, 10), Z_CLEAR));
    assert!(disjoint((8, 10), (3, 10), Z_LEAN));
    assert_eq!(split_tier(8, 10, 3, 10), Some(SplitTier::Leaning));
}

#[test]
fn overlapping_bands_are_no_split() {
    assert_eq!(split_tier(6, 10, 5, 10), None);
}

#[test]
fn a_split_needs_the_floor_on_both_sides() {
    assert_eq!(split_tier(4, 4, 0, 100), None);
    assert_eq!(split_tier(100, 100, 0, 3), None);
}

// ── Digest priority, the win-rate half (the other is in `continuous`) ────────

#[test]
fn rate_priority_is_the_near_edge_in_spreads_of_one_game() {
    // At a 50% baseline one game's spread is 0.5.
    let (low, _) = wilson95(40, 50);
    let (_, high) = wilson95(10, 50);
    assert!(close(rate_priority(40, 50, 0.5).unwrap(), (low - 0.5) / 0.5));
    assert!(close(rate_priority(10, 50, 0.5).unwrap(), (0.5 - high) / 0.5));
}

#[test]
fn rate_priority_prefers_the_better_supported_of_two_equal_gaps() {
    assert!(rate_priority(40, 50, 0.5) > rate_priority(8, 10, 0.5));
}

#[test]
fn rate_priority_without_games_or_spread_is_unknown() {
    for (wins, n, global_rate) in [(0, 0, 0.5), (3, 10, 0.0), (3, 10, 1.0)] {
        assert_eq!(rate_priority(wins, n, global_rate), None, "{wins}/{n} vs {global_rate}");
    }
}

proptest! {
    #[test]
    fn rate_priority_is_positive_only_for_clear_verdicts(
        (wins, n) in wins_and_n(VERDICT_FLOOR, 10_000), global_rate in 0.01..=0.99,
    ) {
        let clear = verdict(wins, n, global_rate, None).is_clear();
        prop_assert_eq!(rate_priority(wins, n, global_rate).unwrap() > 0.0, clear);
    }
}

// ── Games still missing before a verdict is possible (scenario 61) ───────────

#[test]
fn games_to_floor_counts_down_and_stops_at_zero() {
    let cases = [
        (0, VERDICT_FLOOR),
        (2, VERDICT_FLOOR - 2),
        (VERDICT_FLOOR - 1, 1),
        (VERDICT_FLOOR, 0),
        (VERDICT_FLOOR + 40, 0),
    ];
    for (n, missing) in cases {
        assert_eq!(games_to_floor(n), missing, "{n} games");
    }
}

#[test]
fn a_lopsided_record_earns_a_verdict_exactly_when_no_games_are_missing() {
    for n in 1..2 * VERDICT_FLOOR {
        let earned = verdict(n, n, 0.05, None) != Verdict::NotEnoughData;
        assert_eq!(earned, games_to_floor(n) == 0, "{n} games");
    }
}

#[test]
fn verdicts_flip_for_metrics_where_lower_is_better() {
    let flips = [
        (Verdict::ClearStrength, Verdict::ClearWeakness),
        (Verdict::LeaningStrength, Verdict::LeaningWeakness),
        (Verdict::NotEnoughData, Verdict::NotEnoughData),
    ];
    for (up, down) in flips {
        assert_eq!((up.flipped(), down.flipped()), (down, up));
    }
}

/// The names the frontend matches on.
#[test]
fn verdicts_and_tiers_serialize_to_their_api_names() {
    let names = |v: Verdict| serde_json::to_value(v).unwrap();
    assert_eq!(names(Verdict::ClearStrength), "clear_strength");
    assert_eq!(names(Verdict::LeaningStrength), "leaning_strength");
    assert_eq!(names(Verdict::NotEnoughData), "not_enough_data");
    assert_eq!(names(Verdict::LeaningWeakness), "leaning_weakness");
    assert_eq!(names(Verdict::ClearWeakness), "clear_weakness");
    assert_eq!(serde_json::to_value(stats::VerdictReason::ThinBaseline).unwrap(), "thin_baseline");
    assert_eq!(serde_json::to_value(stats::VerdictReason::NoComparison).unwrap(), "no_comparison");
    assert_eq!(serde_json::to_value(SplitTier::Clear).unwrap(), "clear");
    assert_eq!(serde_json::to_value(SplitTier::Leaning).unwrap(), "leaning");
}
