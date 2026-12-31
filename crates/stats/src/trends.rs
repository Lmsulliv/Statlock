//! Time buckets for the Trends screen: rolling windows (a moving average) or calendar
//! weeks and months. Only grouping: the service applies the intervals and floors to
//! each bucket's members.
//!
//! Labels are ASCII, with a plain '-' in ranges, so no console chokes on them.

use std::collections::BTreeMap;

use chrono::{DateTime, Datelike, Days, Utc, Weekday};

use crate::sessions::Timed;

/// Default width of the moving average, in games.
pub const TRENDS_WINDOW_DEFAULT: i64 = 20;
/// The widest one. The work is the number of games times the width.
pub const TRENDS_WINDOW_MAX: i64 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Granularity {
    Week,
    Month,
}

impl Granularity {
    pub fn as_str(self) -> &'static str {
        match self {
            Granularity::Week => "week",
            Granularity::Month => "month",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "week" => Some(Granularity::Week),
            "month" => Some(Granularity::Month),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TrendBucket<'a, T> {
    /// Text that sorts in time order (calendar), or the match's position (rolling).
    pub key: String,
    pub label: String,
    pub items: Vec<&'a T>,
}

/// The (sort key, label) of the calendar bucket an instant falls in:
/// ("2026-W25", "Jun 15-21") or ("2026-06", "Jun 2026").
///
/// Weeks are ISO weeks, Monday to Sunday. The key carries the ISO year, which differs
/// from the calendar year around January 1, so late-December weeks stay in order.
pub fn calendar_key(at: DateTime<Utc>, granularity: Granularity) -> (String, String) {
    let day = at.date_naive();
    match granularity {
        Granularity::Week => {
            let monday = day.week(Weekday::Mon).first_day();
            let sunday = monday + Days::new(6);
            let end_format = if monday.month() == sunday.month() { "%-d" } else { "%b %-d" };
            let label = format!("{}-{}", monday.format("%b %-d"), sunday.format(end_format));
            (day.format("%G-W%V").to_string(), label)
        }
        Granularity::Month => (day.format("%Y-%m").to_string(), day.format("%b %Y").to_string()),
    }
}

/// Group matches into calendar buckets, oldest first. A week or month without games is
/// simply absent.
pub fn bucket_by_calendar<T: Timed>(items: &[T], granularity: Granularity) -> Vec<TrendBucket<'_, T>> {
    let mut buckets: BTreeMap<String, TrendBucket<'_, T>> = BTreeMap::new();
    for item in items {
        let (key, label) = calendar_key(item.played_at(), granularity);
        buckets.entry(key.clone()).or_insert_with(|| TrendBucket { key, label, items: Vec::new() }).items.push(item);
    }
    buckets.into_values().collect()
}

/// A trailing moving average: one bucket per match, holding the last `window` matches
/// up to and including it, labelled with its date. `items` is ordered oldest first and
/// `window` is at least 1. The first buckets are partial on purpose: the service flags
/// thin ones, so the warm-up is shown honestly instead of hidden.
pub fn rolling_windows<T: Timed>(items: &[T], window: usize) -> Vec<TrendBucket<'_, T>> {
    let window = window.max(1);
    (0..items.len())
        .map(|i| TrendBucket {
            key: i.to_string(),
            label: items[i].played_at().format("%b %-d").to_string(),
            items: items[(i + 1).saturating_sub(window)..=i].iter().collect(),
        })
        .collect()
}
