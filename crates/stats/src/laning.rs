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
