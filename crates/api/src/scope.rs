//! The scope selector, server-side.
//!
//! Every analytical query carries the same scope (presentation-spec "scope selector").
//! One immutable value means the API and the command line turn the same inputs into the
//! same queries, so a bookmarked URL shows the same numbers anywhere.

use chrono::NaiveDate;
use serde::Serialize;
use tracker::time::parse_instant;

use crate::queries::Era;
use crate::{Error, Result};

/// The numeric badge range (badge = tier * 10 + subtier; docs/api-findings.md).
pub const FULL_BADGE_MIN: i64 = 0;
pub const FULL_BADGE_MAX: i64 = 116;

/// matches.game_mode is TEXT: "1" is Normal, "4" Street Brawl. Matchups and items only
/// make sense in the standard mode, so Brawl never mixes in unless asked for.
pub const GAME_MODE_NORMAL: &str = "1";

pub const DEFAULT_MIN_GAMES: i64 = 3;

/// Far more eras than there will be, and few enough for one SQL statement.
const MAX_ERA_IDS: usize = 500;

/// The date-window presets (presentation-spec "Date window"). A request carries only
/// the name; `service` turns it into dates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum DateWindow {
    #[serde(rename = "last-30-days")]
    Last30Days,
    #[serde(rename = "last-90-days")]
    Last90Days,
    #[serde(rename = "since-return")]
    SinceReturn,
}

impl DateWindow {
    pub const NAMES: [&str; 3] = ["last-30-days", "last-90-days", "since-return"];

    pub fn as_str(self) -> &'static str {
        match self {
            DateWindow::Last30Days => "last-30-days",
            DateWindow::Last90Days => "last-90-days",
            DateWindow::SinceReturn => "since-return",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [DateWindow::Last30Days, DateWindow::Last90Days, DateWindow::SinceReturn]
            .into_iter()
            .find(|window| window.as_str() == name)
    }
}

/// Who the population baselines describe (presentation-spec "Comparison group"). Without
/// one, it is the scope's own rank range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum CompareTo {
    #[serde(rename = "bracket-above")]
    BracketAbove,
}

impl CompareTo {
    pub const NAMES: [&str; 1] = ["bracket-above"];

    pub fn as_str(self) -> &'static str {
        "bracket-above"
    }

    pub fn parse(name: &str) -> Option<Self> {
        (name == "bracket-above").then_some(CompareTo::BracketAbove)
    }
}

/// Why there is no bracket to compare with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoComparison {
    TopBracket,
    NoRank,
    StreetBrawl,
}

/// The bracket above, once the account's rank has been looked up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedComparison {
    pub badges: std::result::Result<(i64, i64), NoComparison>,
}

/// Why a window has no start date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoWindow {
    NoBreak,
    Untracked,
}

/// A date window once it is known what it means today.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedWindow {
    /// The first UTC day included, or why there is no date filter.
    pub date_from: std::result::Result<NaiveDate, NoWindow>,
    /// Today (UTC); every window runs to now.
    pub date_to: NaiveDate,
    /// Whole eras the population baselines cover; None is the all-time baseline.
    pub baseline_era_ids: Option<Vec<i64>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    /// None resolves to the viewer's own account.
    pub account_id: Option<i64>,
    /// None is all-time.
    pub era_ids: Option<Vec<i64>>,
    pub badge_min: i64,
    pub badge_max: i64,
    pub min_games: i64,
    pub game_mode: String,
    /// Only opponents from your own lane pair.
    pub in_lane: bool,
    pub date_window: Option<DateWindow>,
    /// Filled in by `service`.
    pub resolved_window: Option<ResolvedWindow>,
    pub compare_to: Option<CompareTo>,
    /// Filled in by `service`.
    pub resolved_comparison: Option<ResolvedComparison>,
}

impl Default for Scope {
    fn default() -> Self {
        Scope {
            account_id: None,
            era_ids: None,
            badge_min: FULL_BADGE_MIN,
            badge_max: FULL_BADGE_MAX,
            min_games: DEFAULT_MIN_GAMES,
            game_mode: GAME_MODE_NORMAL.to_string(),
            in_lane: false,
            date_window: None,
            resolved_window: None,
            compare_to: None,
            resolved_comparison: None,
        }
    }
}

impl Scope {
    /// First UTC day of the personal date filter.
    pub fn date_from(&self) -> Option<NaiveDate> {
        self.resolved_window.as_ref().and_then(|window| window.date_from.ok())
    }

    /// The eras every population baseline covers; None is all-time. With a window it is
    /// each selected era the window overlaps, in full: stored baselines exist only per
    /// era, and the live ones follow the same rule.
    pub fn baseline_era_ids(&self) -> Option<&[i64]> {
        match &self.resolved_window {
            Some(window) => window.baseline_era_ids.as_deref(),
            None => self.era_ids.as_deref(),
        }
    }

    /// The badge range every population baseline covers: the scope's own, or the bracket
    /// above. None means there is no such bracket, so no baseline. Personal queries never
    /// read this.
    pub fn baseline_badges(&self) -> Option<(i64, i64)> {
        match self.resolved_comparison {
            Some(comparison) => comparison.badges.ok(),
            None => Some((self.badge_min, self.badge_max)),
        }
    }

    pub fn is_full_badge_range(&self) -> bool {
        is_full_range(self.badge_min, self.badge_max)
    }

    /// The scope of a request or command: its badge range checked, then `snapped`. The
    /// check is also a safety limit, because pages list one bracket per ten badges.
    pub fn validated(self) -> Result<Self> {
        for (name, badge) in [("badge_min", self.badge_min), ("badge_max", self.badge_max)] {
            if !(FULL_BADGE_MIN..=FULL_BADGE_MAX).contains(&badge) {
                return Err(Error::Invalid(format!(
                    "{name}: {badge} is not from {FULL_BADGE_MIN} to {FULL_BADGE_MAX}"
                )));
            }
        }
        if self.badge_min > self.badge_max {
            return Err(Error::Invalid(format!(
                "badge_min: {} is above badge_max, {}",
                self.badge_min, self.badge_max
            )));
        }
        Ok(self.snapped())
    }

    /// The scope with its badge range moved out to decade edges. Baselines are stored per
    /// decade, so a range must never split one.
    pub fn snapped(mut self) -> Self {
        (self.badge_min, self.badge_max) = snap_badge_range(self.badge_min, self.badge_max);
        self
    }
}

/// The whole ladder. Then the badge filter is dropped, so matches with an unknown badge
/// still count; a narrower range leaves them out, since we can't claim their bracket.
pub fn is_full_range(badge_min: i64, badge_max: i64) -> bool {
    badge_min <= FULL_BADGE_MIN && badge_max >= FULL_BADGE_MAX
}

/// Parse the era_ids parameter: absent, blank or "all" is all-time, otherwise a
/// comma-separated list of ids. A repeated id counts once.
pub fn parse_era_ids(raw: Option<&str>) -> Result<Option<Vec<i64>>> {
    let raw = raw.unwrap_or_default().trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("all") {
        return Ok(None);
    }
    let mut ids = raw
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| part.parse().map_err(|_| Error::Invalid(format!("era_ids: {part:?} is not an era id"))))
        .collect::<Result<Vec<i64>>>()?;
    ids.sort_unstable();
    ids.dedup();
    if ids.len() > MAX_ERA_IDS {
        return Err(Error::Invalid(format!("era_ids: more than {MAX_ERA_IDS} eras")));
    }
    Ok(Some(ids))
}

/// The eras that a window from `date_from` to now overlaps, limited to `selected` when
/// eras are selected. `eras` is ordered by start, each ending where the next begins.
///
/// None is all-time: nothing is selected and the window starts before the first era,
/// where no per-era baseline exists.
pub fn overlapped_era_ids(eras: &[Era], date_from: NaiveDate, selected: Option<&[i64]>) -> Result<Option<Vec<i64>>> {
    let window_start = date_from.and_time(chrono::NaiveTime::MIN).and_utc();
    let starts = eras.iter().map(|era| parse_instant(&era.started_at)).collect::<std::result::Result<Vec<_>, _>>()?;
    if selected.is_none() && starts.first().is_none_or(|first| window_start < *first) {
        return Ok(None);
    }
    let overlapped = eras
        .iter()
        .enumerate()
        .filter(|(i, era)| {
            starts.get(i + 1).is_none_or(|end| *end > window_start)
                && selected.is_none_or(|ids| ids.contains(&era.era_id))
        })
        .map(|(_, era)| era.era_id)
        .collect();
    Ok(Some(overlapped))
}

/// Move a badge range out to decade edges. The brackets are 0-9, 10-19, ... 110-116, the
/// finest partition the analytics badge filter supports (api-findings finding 6). The
/// full range stays the full range.
pub fn snap_badge_range(badge_min: i64, badge_max: i64) -> (i64, i64) {
    let floor = |badge: i64| badge.div_euclid(10) * 10;
    (floor(badge_min), (floor(badge_max) + 9).min(FULL_BADGE_MAX))
}

/// The decade bracket one above the one `badge` is in, or None from the top one.
pub fn bracket_above(badge: i64) -> Option<(i64, i64)> {
    let floor = (badge.div_euclid(10) + 1).saturating_mul(10);
    (floor <= FULL_BADGE_MAX).then(|| snap_badge_range(floor, floor))
}
