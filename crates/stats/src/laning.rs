//! Where "end of laning" is, and how to read a player's snapshot at that point from
//! the per-player `stats[]` series (docs/api-findings.md, "Per-player `stats[]` time
//! series"). Here so the definition exists once and ingest can use it too.

use serde_json::Value;

/// The lane-end mark: about 10 minutes, the standard length of the laning phase. The
/// series samples at 180/360/540/720/900/... seconds, so the snapshot used is the
/// latest one at or before this, 540 s in a normal match.
pub const LANE_END_S: i64 = 600;

/// The snapshot that represents the end of laning: the latest with
/// `time_stamp_s <= LANE_END_S`. At a fixed time every player's cumulative net worth,
/// last hits and denies compare directly.
///
/// None when there is nothing honest to report: no series, or none that early. That
/// means "we don't know", never a made-up zero that would poison an average. Snapshots
/// without a time are ignored.
pub fn laning_mark(stats: &[Value]) -> Option<&Value> {
    let mut latest: Option<(i64, &Value)> = None;
    for snapshot in stats {
        let Some(time_s) = snapshot.get("time_stamp_s").and_then(Value::as_i64) else { continue };
        if time_s <= LANE_END_S && latest.is_none_or(|(best, _)| time_s > best) {
            latest = Some((time_s, snapshot));
        }
    }
    latest.map(|(_, snapshot)| snapshot)
}

// ── Splits at lane end ───────────────────────────────────────────────────────
// Whether a value of mine meets a condition, given the field's mean on that hero. None
// when it can't be told, and then the match belongs on neither side of the split.

/// The most lane deaths that still count as a clean lane.
pub const CLEAN_LANE_MAX_DEATHS: u32 = 1;

/// Net worth at or above the field's.
pub fn won_lane(net_worth: f64, field: Option<f64>) -> Option<bool> {
    field.map(|field| net_worth >= field)
}

/// At most `CLEAN_LANE_MAX_DEATHS` lane deaths, whatever the field does.
pub fn clean_lane(lane_deaths: f64, _field: Option<f64>) -> Option<bool> {
    Some(lane_deaths <= f64::from(CLEAN_LANE_MAX_DEATHS))
}

/// More last hits than the field.
pub fn last_hit_lead(last_hits: f64, field: Option<f64>) -> Option<bool> {
    field.map(|field| last_hits > field)
}
