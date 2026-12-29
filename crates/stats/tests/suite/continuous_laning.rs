//! Which `stats[]` snapshot stands for the end of laning.

use serde_json::{Value, json};
use stats::laning::{LANE_END_S, laning_mark};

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
