//! Which stats each game mode actually reports.
//!
//! Some modes send a placeholder 0 for a stat they don't measure (Street Brawl does
//! this for `denies`; docs/api-findings.md, "Street Brawl"). A 0 is a claim and a
//! NULL is an admission, so ingest stores NULL and the API says "not tracked". Both
//! read the rule from here.

pub const STREET_BRAWL: &str = "4";

/// The stats `game_mode` does not report. An unknown or missing mode reports everything.
pub fn unreported_stats(game_mode: Option<&str>) -> &'static [&'static str] {
    match game_mode {
        Some(STREET_BRAWL) => &["denies"],
        _ => &[],
    }
}

/// True when `game_mode` really measures `stat`.
pub fn reports(game_mode: Option<&str>, stat: &str) -> bool {
    !unreported_stats(game_mode).contains(&stat)
}

/// Every (mode, stats it does not report), for one-off clean-up passes.
pub const UNREPORTED_STATS: &[(&str, &[&str])] = &[(STREET_BRAWL, &["denies"])];
