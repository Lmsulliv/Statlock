//! Time: one ISO-8601 text format for the database, and an injectable clock.
//!
//! Timestamps are compared as TEXT in SQL, so every writer must produce the same
//! shape: `2026-06-15T12:00:00+00:00`, with six fractional digits only when the
//! instant has microseconds.

use chrono::{DateTime, NaiveDate, NaiveDateTime, SecondsFormat, TimeZone, Timelike, Utc};

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
#[error("not an ISO-8601 timestamp: {0:?}")]
pub struct TimeError(pub String);

/// The clock a long-running loop reads and sleeps on. Code that needs a single
/// instant takes a `DateTime<Utc>`; only code that waits takes a `Clock`, so tests
/// can move time without waiting for it.
pub trait Clock {
    fn now(&self) -> DateTime<Utc>;
    fn sleep(&self, seconds: f64);
}

/// The real clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }

    fn sleep(&self, seconds: f64) {
        if seconds > 0.0 {
            std::thread::sleep(std::time::Duration::from_secs_f64(seconds));
        }
    }
}

/// The stored text form of an instant.
pub fn to_iso(at: DateTime<Utc>) -> String {
    let format = if at.nanosecond() / 1_000 == 0 { SecondsFormat::Secs } else { SecondsFormat::Micros };
    at.to_rfc3339_opts(format, false)
}

pub fn unix_to_iso(ts: i64) -> String {
    to_iso(Utc.timestamp_opt(ts, 0).single().unwrap_or_default())
}

/// Whole unix seconds of a stored timestamp ("Z" and "+00:00" both accepted).
pub fn iso_to_unix(iso: &str) -> Result<i64, TimeError> {
    Ok(parse_instant(iso)?.timestamp())
}

/// Parse a stored timestamp. One without an offset is read as UTC, and a bare date
/// as its midnight. Compare instants, not text, when "Z" and "+00:00" may both occur.
pub fn parse_instant(iso: &str) -> Result<DateTime<Utc>, TimeError> {
    if let Ok(at) = DateTime::parse_from_rfc3339(iso) {
        return Ok(at.with_timezone(&Utc));
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(iso, "%Y-%m-%dT%H:%M:%S%.f") {
        return Ok(naive.and_utc());
    }
    NaiveDate::parse_from_str(iso, "%Y-%m-%d")
        .map(|day| day.and_time(chrono::NaiveTime::MIN).and_utc())
        .map_err(|_| TimeError(iso.to_string()))
}
