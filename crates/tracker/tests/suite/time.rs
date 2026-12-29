//! The one stored timestamp format. SQL compares timestamps as text, so its shape matters.

use chrono::{TimeDelta, TimeZone, Utc};
use tracker::time::{iso_to_unix, parse_instant, to_iso, unix_to_iso};

#[test]
fn fractions_appear_only_when_there_are_microseconds() {
    let noon = Utc.with_ymd_and_hms(2026, 6, 15, 12, 0, 0).unwrap();
    assert_eq!(to_iso(noon), "2026-06-15T12:00:00+00:00");
    assert_eq!(to_iso(noon + TimeDelta::microseconds(1500)), "2026-06-15T12:00:00.001500+00:00");
    assert_eq!(to_iso(noon + TimeDelta::nanoseconds(999)), "2026-06-15T12:00:00+00:00");
    assert_eq!(unix_to_iso(1_781_524_800), "2026-06-15T12:00:00+00:00");
}

#[test]
fn every_stored_form_reads_as_the_same_instant() {
    let noon = Utc.with_ymd_and_hms(2026, 6, 15, 12, 0, 0).unwrap();
    for text in
        ["2026-06-15T12:00:00Z", "2026-06-15T12:00:00+00:00", "2026-06-15T14:00:00+02:00", "2026-06-15T12:00:00"]
    {
        assert_eq!(parse_instant(text), Ok(noon), "{text}");
        assert_eq!(iso_to_unix(text), Ok(noon.timestamp()), "{text}");
    }
    assert_eq!(parse_instant("2026-06-15"), Ok(noon - TimeDelta::hours(12)));
    assert!(parse_instant("yesterday").is_err());
}
