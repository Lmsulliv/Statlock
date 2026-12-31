//! The t-interval on a mean and the verdict built on it.

use proptest::collection::vec;
use proptest::prelude::*;
use stats::num::{fmean, stdev};
use stats::{
    BASELINE_FLOOR, Confidence, MeanInterval, VERDICT_FLOOR, Verdict, Z_CLEAR, mean_interval, mean_priority,
    mean_verdict,
};

use crate::{close, within};

/// Values large enough for real spreads, small enough that squares can't overflow.
fn metric_value() -> impl Strategy<Value = f64> {
    prop_oneof![9 => -1e6..=1e6, 1 => (-5_i32..=5).prop_map(f64::from)]
}

fn sample(min_size: usize) -> impl Strategy<Value = Vec<f64>> {
    vec(metric_value(), min_size..=20)
}

fn interval95(values: &[f64]) -> MeanInterval {
    mean_interval(values, Confidence::P95).unwrap()
}

fn width(i: MeanInterval) -> f64 {
    i.high - i.low
}

// ── mean_interval ────────────────────────────────────────────────────────────

#[test]
fn a_textbook_interval() {
    // Mean 5, sample deviation sqrt(32/7) = 2.138090, t(7 df, 95%) = 2.365, so the
    // halfwidth is 2.365 * 2.138090 / sqrt(8) = 1.787772.
    let i = interval95(&[2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0]);
    assert!(close(i.mean, 5.0));
    assert!(within(i.low, 3.212228, 1e-3), "{i:?}");
    assert!(within(i.high, 6.787772, 1e-3), "{i:?}");
}

#[test]
fn the_interval_is_symmetric_about_the_mean() {
    let i = interval95(&[10.0, 12.0, 14.0, 16.0, 18.0]);
    assert!(close((i.low + i.high) / 2.0, i.mean));
}

#[test]
fn an_empty_sample_has_no_mean() {
    assert_eq!(mean_interval(&[], Confidence::P95), None);
}

#[test]
fn one_value_is_total_ignorance_about_the_spread() {
    let expected = MeanInterval { mean: 42.0, low: f64::NEG_INFINITY, high: f64::INFINITY };
    assert_eq!(interval95(&[42.0]), expected);
}

#[test]
fn equal_values_say_nothing_about_the_spread_either() {
    let expected = MeanInterval { mean: 7.0, low: f64::NEG_INFINITY, high: f64::INFINITY };
    assert_eq!(interval95(&[7.0; 5]), expected);
}

#[test]
fn the_70_band_is_narrower_than_the_95_band() {
    let values = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
    assert!(width(mean_interval(&values, Confidence::P70).unwrap()) < width(interval95(&values)));
}

/// The t critical value behind the interval of `n` values.
fn multiplier(n: usize, confidence: Confidence) -> f64 {
    let values: Vec<f64> = (0..n).map(|i| (i % 2) as f64).collect();
    let i = mean_interval(&values, confidence).unwrap();
    width(i) / 2.0 / (stdev(&values).unwrap() / (n as f64).sqrt())
}

/// 31 values is the last size with a table entry (30 degrees of freedom); from 32 on
/// the value is computed. The expected ones are from published t tables.
#[test]
fn critical_values_match_the_published_ones() {
    assert!(close(multiplier(2, Confidence::P95), 12.706));
    assert!(close(multiplier(31, Confidence::P95), 2.042));
    for (n, published) in [(32, 2.040), (41, 2.021), (61, 2.000), (121, 1.980)] {
        assert!(within(multiplier(n, Confidence::P95), published, 6e-4), "n = {n}");
    }
    assert!(close(multiplier(2, Confidence::P70), 1.963));
    assert!(close(multiplier(31, Confidence::P70), 1.055));
    for (n, published) in [(41, 1.050), (61, 1.045), (121, 1.041)] {
        assert!(within(multiplier(n, Confidence::P70), published, 6e-4), "n = {n}");
    }
}

#[test]
fn critical_values_only_fall_as_games_are_added() {
    for confidence in [Confidence::P95, Confidence::P70] {
        for n in 2..300 {
            assert!(multiplier(n + 1, confidence) <= multiplier(n, confidence) + 1e-9, "n = {n}");
        }
    }
    assert!(within(multiplier(20_001, Confidence::P95), Z_CLEAR, 1e-3));
    assert!(within(multiplier(20_001, Confidence::P70), stats::Z_LEAN, 1e-3));
}

proptest! {
    #[test]
    fn the_mean_lies_inside_its_interval(values in sample(2)) {
        let i = interval95(&values);
        prop_assert!(i.low <= i.mean && i.mean <= i.high);
    }

    #[test]
    fn more_spread_widens_the_interval(values in sample(2), scale in 1.5..10.0) {
        prop_assume!(stdev(&values).unwrap() > 1e-3);
        let mean = fmean(&values).unwrap();
        let spread: Vec<f64> = values.iter().map(|v| mean + scale * (v - mean)).collect();
        prop_assert!(width(interval95(&spread)) > width(interval95(&values)));
    }

    /// Repeating the sample keeps the spread about the same with more data.
    #[test]
    fn more_data_narrows_the_interval(values in sample(2), copies in 2_usize..=5) {
        prop_assume!(stdev(&values).unwrap() > 1e-3);
        prop_assert!(width(interval95(&values.repeat(copies))) < width(interval95(&values)));
    }

    #[test]
    fn the_t_interval_is_never_narrower_than_the_normal_one(values in sample(2)) {
        let normal_halfwidth = Z_CLEAR * stdev(&values).unwrap() / (values.len() as f64).sqrt();
        prop_assert!(width(interval95(&values)) / 2.0 >= normal_halfwidth - 1e-9);
    }
}

// ── mean_verdict ─────────────────────────────────────────────────────────────

/// Mean 10, deviation 0.577, n = 7. The 95% band is (9.466, 10.534) and the 70% band
/// (9.753, 10.247), so where a baseline falls between those edges fixes its tier.
const CLUSTER: [f64; 7] = [10.0, 10.0, 10.0, 11.0, 9.0, 10.0, 10.0];

#[test]
fn verdict_tiers() {
    let cases = [
        (0.0, Verdict::ClearStrength),
        (100.0, Verdict::ClearWeakness),
        (9.6, Verdict::LeaningStrength),
        (10.4, Verdict::LeaningWeakness),
        (10.0, Verdict::NotEnoughData),
    ];
    for (baseline, expected) in cases {
        assert_eq!(mean_verdict(&CLUSTER, baseline, None), expected, "baseline {baseline}");
    }
}

#[test]
fn a_sample_below_the_floor_never_earns_a_verdict() {
    assert_eq!(mean_verdict(&[100.0, 101.0, 99.0, 100.0], 0.0, None), Verdict::NotEnoughData);
    assert_eq!(mean_verdict(&[], 0.0, None), Verdict::NotEnoughData);
}

/// Five games without a death are not proof of never dying.
#[test]
fn a_sample_without_spread_never_earns_a_verdict() {
    for values in [vec![0.0; 5], vec![3.0; 50]] {
        for baseline in [-1.0, 0.5, 10.0] {
            assert_eq!(mean_verdict(&values, baseline, Some(10_000.into())), Verdict::NotEnoughData, "{values:?}");
        }
    }
    assert_eq!(mean_verdict(&[0.0, 0.0, 0.0, 0.0, 0.1], 5.0, None), Verdict::ClearWeakness);
}

#[test]
fn an_infinite_value_earns_neither_a_verdict_nor_a_priority() {
    for values in [vec![f64::INFINITY; 6], vec![1.0, 2.0, 3.0, 4.0, 5.0, f64::NEG_INFINITY]] {
        assert_eq!(mean_verdict(&values, 0.0, None), Verdict::NotEnoughData, "{values:?}");
        assert_eq!(mean_priority(&values, 0.0), None, "{values:?}");
    }
}

proptest! {
    #[test]
    fn a_clear_verdict_is_exactly_the_95_exclusion_rule(values in sample(1), baseline in metric_value()) {
        let i = interval95(&values);
        match mean_verdict(&values, baseline, None) {
            Verdict::ClearStrength => prop_assert!(i.low > baseline),
            Verdict::ClearWeakness => prop_assert!(i.high < baseline),
            _ if values.len() as i64 >= VERDICT_FLOOR => prop_assert!(i.low <= baseline && baseline <= i.high),
            _ => {}
        }
    }

    #[test]
    fn a_verdict_points_the_way_the_mean_does(values in sample(5), baseline in metric_value()) {
        let mean = fmean(&values).unwrap();
        match mean_verdict(&values, baseline, None) {
            Verdict::ClearStrength | Verdict::LeaningStrength => prop_assert!(mean > baseline),
            Verdict::ClearWeakness | Verdict::LeaningWeakness => prop_assert!(mean < baseline),
            Verdict::NotEnoughData => {}
        }
    }
}

// ── mean_verdict: the baseline sample floor ──────────────────────────────────

#[test]
fn a_healthy_baseline_keeps_the_verdict() {
    let big = CLUSTER.repeat(30);
    assert_eq!(mean_verdict(&big, 0.0, None), Verdict::ClearStrength);
    assert_eq!(mean_verdict(&big, 0.0, Some(10_000.into())), Verdict::ClearStrength);
}

#[test]
fn a_thin_baseline_earns_no_verdict() {
    let big = CLUSTER.repeat(30);
    assert_eq!(mean_verdict(&big, 0.0, Some((BASELINE_FLOOR - 1).into())), Verdict::NotEnoughData);
    assert_eq!(mean_verdict(&big, 100.0, Some(1.into())), Verdict::NotEnoughData);
}

#[test]
fn a_baseline_exactly_at_the_floor_counts() {
    assert_eq!(mean_verdict(&CLUSTER.repeat(30), 0.0, Some(BASELINE_FLOOR.into())), Verdict::ClearStrength);
}

proptest! {
    #[test]
    fn a_healthy_baseline_never_changes_the_verdict(
        values in sample(1), baseline in metric_value(), baseline_n in BASELINE_FLOOR..=10_000_000,
    ) {
        prop_assert_eq!(mean_verdict(&values, baseline, Some(baseline_n.into())), mean_verdict(&values, baseline, None));
    }

    #[test]
    fn a_thin_baseline_never_earns_a_verdict(
        values in sample(1), baseline in metric_value(), baseline_n in 1..BASELINE_FLOOR,
    ) {
        prop_assert_eq!(mean_verdict(&values, baseline, Some(baseline_n.into())), Verdict::NotEnoughData);
    }
}

// ── Digest priority ──────────────────────────────────────────────────────────

#[test]
fn mean_priority_worked_example() {
    // Mean 2, n = 9, t(8 df, 95%) = 2.306: (|2 - 5| - t * s / sqrt(9)) / s
    let values = [1.0, 1.0, 1.0, 2.0, 2.0, 2.0, 3.0, 3.0, 3.0];
    let s = stdev(&values).unwrap();
    assert!(close(mean_priority(&values, 5.0).unwrap(), (3.0 - 2.306 * s / 3.0) / s));
}

#[test]
fn mean_priority_ignores_the_unit_and_the_direction() {
    let values = [4.0, 6.0, 5.0, 7.0, 3.0]; // mean 5
    let above = mean_priority(&values, 9.0).unwrap();
    assert!(close(mean_priority(&values.map(|v| v * 1000.0), 9000.0).unwrap(), above));
    assert!(close(mean_priority(&values, 1.0).unwrap(), above));
}

#[test]
fn mean_priority_prefers_the_better_supported_of_two_equal_gaps() {
    assert!(mean_priority(&[4.0, 6.0].repeat(25), 7.0) > mean_priority(&[4.0, 6.0].repeat(3), 7.0));
}

#[test]
fn mean_priority_without_a_spread_is_unknown() {
    for values in [&[][..], &[3.0], &[3.0; 5]] {
        assert_eq!(mean_priority(values, 10.0), None, "{values:?}");
    }
}

proptest! {
    #[test]
    fn mean_priority_is_positive_only_for_clear_verdicts(values in sample(5), baseline in metric_value()) {
        let priority = mean_priority(&values, baseline);
        prop_assume!(priority.is_some_and(|p| p.abs() > 1e-6));
        prop_assert_eq!(priority.unwrap() > 0.0, mean_verdict(&values, baseline, None).is_clear());
    }
}

/// Averaging equal decimals can round, which must not pass for a real (tiny) spread.
#[test]
fn equal_decimals_never_look_like_spread() {
    for n in 2..200 {
        for value in [0.1, 0.07, 1.0 / 3.0, 612.37] {
            let interval = stats::mean_interval(&vec![value; n], stats::Confidence::P95).unwrap();
            assert_eq!((interval.low, interval.high), (f64::NEG_INFINITY, f64::INFINITY), "{n} x {value}");
        }
    }
}
