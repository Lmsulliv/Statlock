//! Which `stats[]` snapshot stands for the end of laning.

use serde_json::{Value, json};
use stats::laning::{CLEAN_LANE_MAX_DEATHS, LANE_END_S, clean_lane, laning_mark, last_hit_lead, won_lane};

fn series(times: &[i64]) -> Vec<Value> {
    times.iter().map(|t| json!({"time_stamp_s": t, "net_worth": t, "creep_kills": t / 10, "denies": 1})).collect()
}

fn mark_time(series: &[Value]) -> Option<i64> {
    laning_mark(series).map(|mark| mark["time_stamp_s"].as_i64().unwrap())
}

#[test]
fn lane_end_is_ten_minutes() {
    assert_eq!(LANE_END_S, 600);
}

#[test]
fn the_latest_snapshot_at_or_before_lane_end_is_picked() {
    let cases: [(&[i64], Option<i64>); 5] = [
        (&[180, 360, 540, 720, 900, 1200], Some(540)), // the real cadence
        (&[180, 360, 540, 600, 720], Some(600)),       // exactly at the end counts
        (&[180, 360], Some(360)),                      // a game that ended in laning
        (&[720, 900], None),
        (&[], None),
    ];
    for (times, expected) in cases {
        assert_eq!(mark_time(&series(times)), expected, "{times:?}");
    }
}

#[test]
fn the_order_of_the_series_does_not_matter() {
    assert_eq!(mark_time(&series(&[720, 540, 180])), Some(540));
}

#[test]
fn a_snapshot_without_a_time_is_ignored() {
    let series =
        [json!({"net_worth": 9}), json!({"time_stamp_s": null}), json!({"time_stamp_s": 360, "net_worth": 360})];
    assert_eq!(mark_time(&series), Some(360));
}

// ── The lane-end splits ──────────────────────────────────────────────────────

#[test]
fn a_lane_is_won_at_or_above_the_field() {
    assert_eq!(won_lane(4000.0, Some(4000.0)), Some(true));
    assert_eq!(won_lane(3999.0, Some(4000.0)), Some(false));
    assert_eq!(won_lane(4000.0, None), None);
}

#[test]
fn a_last_hit_lead_is_strictly_above_the_field() {
    assert_eq!(last_hit_lead(51.0, Some(50.0)), Some(true));
    assert_eq!(last_hit_lead(50.0, Some(50.0)), Some(false));
    assert_eq!(last_hit_lead(50.0, None), None);
}

#[test]
fn a_clean_lane_has_at_most_one_death_and_needs_no_field() {
    assert_eq!(CLEAN_LANE_MAX_DEATHS, 1);
    assert_eq!([0.0, 1.0, 2.0].map(|deaths| clean_lane(deaths, None)), [Some(true), Some(true), Some(false)]);
}
