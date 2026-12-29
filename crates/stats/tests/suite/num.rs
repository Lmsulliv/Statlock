//! The float helpers. Expected values are exact, not approximate.

use proptest::prelude::*;
use stats::num::{fmean, fsum, round_to, stdev};

#[test]
fn fsum_keeps_what_a_plain_sum_rounds_away() {
    assert_eq!(fsum([0.1; 10]), 1.0);
    assert_eq!([0.1; 10].iter().sum::<f64>(), 0.9999999999999999);
    assert_eq!(fsum([1e16, 1.0, -1e16]), 1.0);
    assert_eq!(fsum([1.0, 1e100, 1.0, -1e100]), 2.0);
}

#[test]
fn fsum_of_nothing_or_of_zeros_is_plain_zero() {
    for values in [&[][..], &[-0.0], &[0.0, -0.0]] {
        assert_eq!(fsum(values.iter().copied()).to_bits(), 0.0_f64.to_bits(), "{values:?}");
    }
}

#[test]
fn fsum_passes_infinity_through() {
    assert_eq!(fsum([f64::INFINITY, 1.0]), f64::INFINITY);
    assert_eq!(fsum([2.0, f64::NEG_INFINITY, 3.0]), f64::NEG_INFINITY);
    assert!(fsum([f64::INFINITY, f64::NEG_INFINITY]).is_nan());
    assert!(fsum([1.0, f64::NAN]).is_nan());
}

#[test]
fn mean_and_deviation_need_enough_values() {
    assert_eq!((fmean(&[]), stdev(&[])), (None, None));
    assert_eq!((fmean(&[3.0]), stdev(&[3.0])), (Some(3.0), None));
    assert_eq!((fmean(&[1.0, 3.0]), stdev(&[1.0, 3.0])), (Some(2.0), Some(2.0_f64.sqrt())));
}

#[test]
fn equal_values_have_exactly_no_deviation() {
    assert_eq!(stdev(&[0.1; 7]), Some(0.0));
    assert_eq!(stdev(&[1e6 / 3.0; 31]), Some(0.0));
}

#[test]
fn a_small_spread_on_large_values_survives() {
    let values = [1e9, 1e9 + 1.0, 1e9 + 2.0];
    assert_eq!(stdev(&values), Some(1.0));
}

#[test]
fn rounding_judges_halves_on_the_exact_binary_value() {
    let cases = [
        (2.675, 2, 2.67), // really 2.67499...
        (1.005, 2, 1.0),
        (0.125, 2, 0.12), // an exact half goes to the even digit
        (0.375, 2, 0.38),
        (0.5, 0, 0.0),
        (1.5, 0, 2.0),
        (2.5, 0, 2.0),
        (999.95, 1, 1000.0),
        (4.0 / 9.0, 4, 0.4444),
        (1e22, 2, 1e22),
        (f64::INFINITY, 2, f64::INFINITY),
        (f64::NEG_INFINITY, 2, f64::NEG_INFINITY),
    ];
    for (x, places, expected) in cases {
        assert_eq!(round_to(x, places), expected, "{x} to {places}");
    }
    assert!(round_to(f64::NAN, 2).is_nan());
}

proptest! {
    #[test]
    fn fsum_does_not_depend_on_the_order(values in prop::collection::vec(-1e12..1e12, 0..30)) {
        let backwards = fsum(values.iter().rev().copied());
        prop_assert_eq!(fsum(values.iter().copied()), backwards);
    }

    #[test]
    fn rounding_moves_a_value_by_at_most_half_a_unit(x in -1e6..1e6, places in 0_usize..6) {
        let unit = 10_f64.powi(-(places as i32));
        prop_assert!((round_to(x, places) - x).abs() <= unit / 2.0 + 1e-9);
        prop_assert_eq!(round_to(round_to(x, places), places), round_to(x, places));
    }
}
