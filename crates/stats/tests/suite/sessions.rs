//! Session grouping and the two bucketings (docs/data-model.md, "Session / tilt analysis").

use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use stats::sessions::{
    Bucket, Decided, LOSS_STREAK_CAP, RETURN_GAP_S, SESSION_GAP_S, SESSION_INDEX_CAP, Timed, by_loss_streak,
    by_session_index, current_run_start, group_sessions,
};

const HOUR: i64 = 60 * 60;
const DAY: i64 = 24 * HOUR;

#[derive(Debug, Clone, PartialEq)]
struct Match {
    at: DateTime<Utc>,
    won: bool,
    in_scope: bool,
}

impl Timed for Match {
    fn played_at(&self) -> DateTime<Utc> {
        self.at
    }
}

impl Decided for Match {
    fn won(&self) -> bool {
        self.won
    }

    fn in_scope(&self) -> bool {
        self.in_scope
    }
}

/// A win this many seconds after noon on 2026-06-15.
fn at(seconds: i64) -> Match {
    let start = Utc.with_ymd_and_hms(2026, 6, 15, 12, 0, 0).unwrap();
    Match { at: start + TimeDelta::seconds(seconds), won: true, in_scope: true }
}

/// One sitting from a string of results such as "WLLW".
fn sitting(results: &str) -> Vec<Match> {
    results.chars().map(|c| Match { won: c == 'W', ..at(0) }).collect()
}

fn lengths(matches: &[Match]) -> Vec<usize> {
    group_sessions(matches, SESSION_GAP_S).iter().map(|s| s.len()).collect()
}

fn bucket(value: i64, games: i64, wins: i64) -> Bucket {
    Bucket { value, capped: false, games, wins }
}

// ── group_sessions ───────────────────────────────────────────────────────────

#[test]
fn no_matches_make_no_session() {
    assert!(group_sessions::<Match>(&[], SESSION_GAP_S).is_empty());
}

#[test]
fn one_match_is_one_session() {
    assert_eq!(group_sessions(&[at(0)], SESSION_GAP_S), [&[at(0)][..]]);
}

#[test]
fn a_long_gap_starts_a_new_session() {
    let matches = [at(0), at(HOUR), at(5 * HOUR)];
    assert_eq!(group_sessions(&matches, SESSION_GAP_S), [&matches[..2], &matches[2..]]);
}

#[test]
fn a_gap_of_exactly_the_limit_starts_a_new_session() {
    assert_eq!(lengths(&[at(0), at(SESSION_GAP_S)]), [1, 1]);
    assert_eq!(lengths(&[at(0), at(SESSION_GAP_S - 1)]), [2]);
}

#[test]
fn a_session_keeps_its_results_in_order() {
    let matches = [at(0), Match { won: false, ..at(HOUR / 2) }, at(HOUR)];
    let sessions = group_sessions(&matches, SESSION_GAP_S);
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].iter().map(|m| m.won).collect::<Vec<_>>(), [true, false, true]);
}

// ── by_session_index ─────────────────────────────────────────────────────────

#[test]
fn positions_past_the_cap_share_the_last_bucket() {
    let rows = by_session_index(&[&sitting("WWWWWWWW")], SESSION_INDEX_CAP);
    assert_eq!(rows.iter().map(|r| r.value).collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6]);
    assert_eq!(rows[0], bucket(1, 1, 1));
    assert_eq!(rows[5], Bucket { value: 6, capped: true, games: 3, wins: 3 }); // games 6, 7, 8
}

#[test]
fn the_first_game_of_every_session_is_position_one() {
    let rows = by_session_index(&[&sitting("WL"), &sitting("LWW"), &sitting("W")], SESSION_INDEX_CAP);
    assert_eq!(rows, [bucket(1, 3, 2), bucket(2, 2, 1), bucket(3, 1, 1)]);
}

#[test]
fn positions_nobody_reached_are_left_out() {
    let rows = by_session_index(&[&sitting("WW")], SESSION_INDEX_CAP);
    assert_eq!(rows.iter().map(|r| r.value).collect::<Vec<_>>(), [1, 2]);
    assert!(by_session_index::<Match>(&[], SESSION_INDEX_CAP).is_empty());
}

// ── by_loss_streak ───────────────────────────────────────────────────────────

#[test]
fn a_win_resets_the_streak() {
    // W L L W L is played after 0, 0, 1, 2 and 0 losses in a row.
    let rows = by_loss_streak(&[&sitting("WLLWL")], LOSS_STREAK_CAP);
    assert_eq!(rows, [bucket(0, 3, 1), bucket(1, 1, 0), bucket(2, 1, 1)]);
}

#[test]
fn streaks_past_the_cap_share_the_last_bucket() {
    let rows = by_loss_streak(&[&sitting("LLLLL")], LOSS_STREAK_CAP);
    assert_eq!(rows[3], Bucket { value: 3, capped: true, games: 2, wins: 0 }); // games 4 and 5
    assert!(!rows[0].capped);
}

#[test]
fn a_streak_does_not_carry_into_the_next_session() {
    let rows = by_loss_streak(&[&sitting("LL"), &sitting("W")], LOSS_STREAK_CAP);
    assert_eq!(rows, [bucket(0, 2, 1), bucket(1, 1, 0)]);
}

#[test]
fn no_sessions_give_no_streaks() {
    assert!(by_loss_streak::<Match>(&[], LOSS_STREAK_CAP).is_empty());
}

// ── Games outside the scope ──────────────────────────────────────────────────

/// A sitting where a lowercase result is a game outside the scope.
fn mixed_sitting(results: &str) -> Vec<Match> {
    let one = |c: char| Match { won: c.eq_ignore_ascii_case(&'W'), in_scope: c.is_ascii_uppercase(), ..at(0) };
    results.chars().map(one).collect()
}

#[test]
fn games_outside_the_scope_hold_their_place_but_are_not_counted() {
    let sitting = mixed_sitting("wLlW");
    assert_eq!(by_session_index(&[&sitting], SESSION_INDEX_CAP), [bucket(2, 1, 0), bucket(4, 1, 1)]);
    // The loss outside the scope still adds to the streak before the last game.
    assert_eq!(by_loss_streak(&[&sitting], LOSS_STREAK_CAP), [bucket(0, 1, 0), bucket(2, 1, 1)]);
}

#[test]
fn a_win_outside_the_scope_ends_a_streak() {
    assert_eq!(by_loss_streak(&[&mixed_sitting("LLwL")], LOSS_STREAK_CAP), [bucket(0, 2, 0), bucket(1, 1, 0)]);
}

// ── current_run_start: the "Since I came back" window ────────────────────────

fn run_start(matches: &[Match]) -> Option<DateTime<Utc>> {
    current_run_start(matches, RETURN_GAP_S)
}

#[test]
fn the_return_gap_is_thirty_days() {
    assert_eq!(RETURN_GAP_S, 30 * DAY);
}

#[test]
fn the_run_starts_after_the_most_recent_break() {
    let matches = [at(0), at(60 * DAY), at(120 * DAY), at(121 * DAY)];
    assert_eq!(run_start(&matches), Some(matches[2].at));
}

#[test]
fn a_break_of_exactly_the_limit_counts() {
    assert_eq!(run_start(&[at(0), at(RETURN_GAP_S)]), Some(at(RETURN_GAP_S).at));
    assert_eq!(run_start(&[at(0), at(RETURN_GAP_S - 1)]), None);
}

#[test]
fn without_a_break_there_is_no_run_start() {
    assert_eq!(run_start(&[]), None);
    assert_eq!(run_start(&[at(0)]), None);
    assert_eq!(run_start(&[at(0), at(10 * DAY), at(35 * DAY)]), None);
}
