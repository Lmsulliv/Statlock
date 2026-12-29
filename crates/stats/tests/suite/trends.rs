//! Calendar keys, calendar buckets and rolling windows.

use chrono::{DateTime, Utc};
use stats::trends::{Granularity, TrendBucket, bucket_by_calendar, calendar_key, rolling_windows};

fn instant(text: &str) -> DateTime<Utc> {
    text.parse().unwrap()
}

/// Noon on each of these dates.
fn days(dates: &[&str]) -> Vec<DateTime<Utc>> {
    dates.iter().map(|d| instant(&format!("{d}T12:00:00Z"))).collect()
}

fn sizes(buckets: &[TrendBucket<'_, DateTime<Utc>>]) -> Vec<usize> {
    buckets.iter().map(|b| b.items.len()).collect()
}

#[test]
fn calendar_keys_and_labels() {
    let cases = [
        ("2026-06-15T12:00:00Z", Granularity::Week, "2026-W25", "Jun 15-21"), // a Monday
        ("2026-06-29T09:00:00Z", Granularity::Week, "2026-W27", "Jun 29-Jul 5"),
        ("2026-06-15T12:00:00Z", Granularity::Month, "2026-06", "Jun 2026"),
        // Week 1 of 2026 starts in December 2025; the key carries the ISO year.
        ("2025-12-29T00:00:00Z", Granularity::Week, "2026-W01", "Dec 29-Jan 4"),
        ("2026-01-04T23:00:00Z", Granularity::Week, "2026-W01", "Dec 29-Jan 4"),
        ("2026-01-05T00:00:00Z", Granularity::Week, "2026-W02", "Jan 5-11"),
    ];
    for (at, granularity, key, label) in cases {
        let expected = (key.to_string(), label.to_string());
        assert_eq!(calendar_key(instant(at), granularity), expected, "{at} by {}", granularity.as_str());
    }
}

#[test]
fn only_weeks_and_months_are_known() {
    assert_eq!(Granularity::parse("week"), Some(Granularity::Week));
    assert_eq!(Granularity::parse("month"), Some(Granularity::Month));
    assert_eq!(Granularity::parse("day"), None);
}

#[test]
fn calendar_buckets_come_out_in_time_order() {
    let matches = days(&["2026-06-22", "2026-06-15", "2026-06-15", "2026-06-22", "2026-06-22"]);
    let buckets = bucket_by_calendar(&matches, Granularity::Week);
    assert_eq!(buckets.iter().map(|b| b.key.as_str()).collect::<Vec<_>>(), ["2026-W25", "2026-W26"]);
    assert_eq!(sizes(&buckets), [2, 3]);
}

#[test]
fn a_rolling_window_grows_to_its_width_and_then_slides() {
    let matches = days(&["2026-06-01", "2026-06-02", "2026-06-03", "2026-06-04", "2026-06-05"]);
    let windows = rolling_windows(&matches, 3);
    assert_eq!(sizes(&windows), [1, 2, 3, 3, 3]);
    let last = &windows[4];
    assert_eq!(last.items, matches[2..].iter().collect::<Vec<_>>());
    assert_eq!((last.key.as_str(), last.label.as_str()), ("4", "Jun 5"));
}

/// Callers check the width; a 0 that slips through behaves like 1.
#[test]
fn a_window_holds_at_least_its_own_match() {
    assert_eq!(sizes(&rolling_windows(&days(&["2026-06-01", "2026-06-02"]), 0)), [1, 1]);
}

#[test]
fn no_matches_make_no_buckets() {
    assert!(rolling_windows::<DateTime<Utc>>(&[], 20).is_empty());
    assert!(bucket_by_calendar::<DateTime<Utc>>(&[], Granularity::Month).is_empty());
}
