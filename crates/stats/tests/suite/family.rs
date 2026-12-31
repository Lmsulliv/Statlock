//! The correction for many comparisons at once.

use stats::family::{Family, expected_by_chance, t_quantile};
use stats::{RateComparison, RateGap, mean_t, rate_gap};

use crate::{close, within};

#[test]
fn one_comparison_needs_no_correction_and_more_need_a_stricter_one() {
    assert!(within(Family::new(1).z(), 1.960, 1e-3));
    // 0.05 / 10 = 0.005, and 0.05 / 100 = 0.0005, two-sided.
    assert!(within(Family::new(10).z(), 2.807, 1e-3));
    assert!(within(Family::new(100).z(), 3.481, 1e-3));
    assert_eq!(Family::new(0), Family::new(1));
}

/// Two kinds share 5%, so each of 10 comparisons gets 0.05 / 2 / 10, as one of 20 would.
#[test]
fn kinds_on_one_page_split_the_error() {
    assert!(close(Family::one_of(2, 10).z(), Family::new(20).z()));
}

#[test]
fn a_rate_that_is_clear_alone_can_fail_among_many() {
    // 62 of 100 against 50%: z = 2.4.
    let survives = |wins, tests| Family::new(tests).confirms_rate(&RateComparison::plain(wins, 100, 0.5));
    assert!(survives(62, 1) && !survives(62, 100));
    assert!(survives(75, 100) && survives(25, 100));
}

#[test]
fn a_mean_needs_its_games_as_well_as_its_distance() {
    let (alone, among_many) = (Family::new(1), Family::new(100));
    assert!(alone.confirms_mean(2.1, 60) && !among_many.confirms_mean(2.1, 60));
    assert!(among_many.confirms_mean(-4.0, 60));
    assert!(!alone.confirms_mean(50.0, 29));
}

#[test]
fn a_t_statistic_counts_standard_errors() {
    // Mean 3, spread sqrt(2.5), 5 values: (3 - 1) * sqrt(5) / sqrt(2.5) = 2.828.
    assert!(close(mean_t(&[1.0, 2.0, 3.0, 4.0, 5.0], 1.0).unwrap(), 8.0_f64.sqrt()));
    assert_eq!(mean_t(&[0.0; 9], 1.0), None);
}

#[test]
fn chance_explains_three_in_ten_leaning_calls() {
    assert_eq!((expected_by_chance(0), expected_by_chance(200)), (0, 60));
}

#[test]
fn t_quantile_is_the_tables_at_a_plain_95() {
    assert!(within(t_quantile(0.975, 29), 2.045, 1e-3));
}

// ── Two groups of games ──────────────────────────────────────────────────────

/// Newcombe (1998), method 10, his example (a): 56/70 against 48/80.
#[test]
fn a_rate_gap_matches_the_published_example() {
    let RateGap { gap, low, high } = rate_gap(56, 70, 48, 80, 1.96).unwrap();
    assert!(within(gap, 0.2, 1e-9));
    assert!(within(low, 0.0524, 1e-4) && within(high, 0.3339, 1e-4), "{low} to {high}");
}

#[test]
fn a_gap_reads_the_same_from_either_side() {
    let (a, b) = (rate_gap(40, 60, 20, 50, 1.96).unwrap(), rate_gap(20, 50, 40, 60, 1.96).unwrap());
    assert!(close(a.gap, -b.gap) && close(a.low, -b.high) && close(a.high, -b.low));
    assert!(a.is_clear() && b.is_clear());
}

#[test]
fn a_gap_needs_the_floor_on_both_sides() {
    assert_eq!(rate_gap(4, 4, 0, 100, 1.96), None);
    assert_eq!(rate_gap(100, 100, 0, 4, 1.96), None);
    assert!(!rate_gap(6, 10, 5, 10, 1.96).unwrap().is_clear());
}
