//! Tilt analysis: group matches into play sessions and count wins by position within
//! the session and by the loss streak before the game.
//!
//! A "session" is a single sitting. The API has no session id, so it is inferred from
//! the gaps between matches (docs/data-model.md, "Session / tilt analysis").

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};

/// A break of three hours or more ends a sitting. The one knob of the tilt model.
pub const SESSION_GAP_S: i64 = 3 * 60 * 60;

/// A month without a match is a break from the game, not a pause between sittings. It
/// decides where the "Since I came back" date window starts.
pub const RETURN_GAP_S: i64 = 30 * 24 * 60 * 60;

/// A match that happened at some time. Implemented by the query rows.
pub trait Timed {
    fn played_at(&self) -> DateTime<Utc>;
}

impl Timed for DateTime<Utc> {
    fn played_at(&self) -> DateTime<Utc> {
        *self
    }
}

/// A match with a result.
pub trait Decided: Timed {
    fn won(&self) -> bool;

    /// Whether the match is counted. One that isn't still holds its place in the sitting
    /// and feeds the streak: it was played, whatever the viewer filters on.
    fn in_scope(&self) -> bool {
        true
    }
}

/// Split matches, ordered oldest first, into sessions. A new one starts whenever the
/// gap to the previous match is `gap_s` or more.
pub fn group_sessions<T: Timed>(matches: &[T], gap_s: i64) -> Vec<&[T]> {
    matches.chunk_by(|a, b| b.played_at() - a.played_at() < chrono::TimeDelta::seconds(gap_s)).collect()
}

/// When the first match after the most recent break of `gap_s` or more was played, or
/// None when there is no such break. A run of activity is a session with a much longer
/// gap, so this is where the last group starts.
pub fn current_run_start<T: Timed>(matches: &[T], gap_s: i64) -> Option<DateTime<Utc>> {
    let runs = group_sessions(matches, gap_s);
    if runs.len() > 1 { runs.last().map(|run| run[0].played_at()) } else { None }
}

/// Wins and games for one bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bucket {
    /// The position or streak this bucket counts.
    pub value: i64,
    /// True for the last bucket, which also holds everything above it.
    pub capped: bool,
    pub games: i64,
    pub wins: i64,
}

/// Buckets in order. Those no game falls into are left out.
fn bucketed(games: impl Iterator<Item = (i64, bool)>, cap: i64) -> Vec<Bucket> {
    let mut buckets: BTreeMap<i64, Bucket> = BTreeMap::new();
    for (raw_value, won) in games {
        let value = raw_value.min(cap);
        let bucket = buckets.entry(value).or_insert(Bucket { value, capped: value == cap, games: 0, wins: 0 });
        bucket.games += 1;
        bucket.wins += i64::from(won);
    }
    buckets.into_values().collect()
}

/// The tilt screen's caps: "6th game or later", "3 losses or more".
pub const SESSION_INDEX_CAP: i64 = 6;
pub const LOSS_STREAK_CAP: i64 = 3;

/// Counts by position within a session: 1 is the first game of a sitting.
pub fn by_session_index<T: Decided>(sessions: &[&[T]], cap: i64) -> Vec<Bucket> {
    let games = sessions.iter().flat_map(|s| s.iter().zip(1..));
    bucketed(games.filter(|(m, _)| m.in_scope()).map(|(m, position)| (position, m.won())), cap)
}

/// Counts by the number of losses in a row right before a game, within its session. 0
/// is a game played fresh or right after a win.
pub fn by_loss_streak<T: Decided>(sessions: &[&[T]], cap: i64) -> Vec<Bucket> {
    let mut games = Vec::new();
    for session in sessions {
        let mut streak = 0;
        for m in *session {
            if m.in_scope() {
                games.push((streak, m.won())); // the streak BEFORE this game's result
            }
            streak = if m.won() { 0 } else { streak + 1 };
        }
    }
    bucketed(games.into_iter(), cap)
}
