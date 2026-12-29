//! Skill order: the opening, the first maxed ability, ability paths and their timing.

use stats::ability_order::{
    COMMON_SHARE, Game, Modal, PATHS_LISTED, PathGame, Typical, ability_timings, enough_players, has_path,
    path_summary, summarize,
};
use stats::{BASELINE_FLOOR, VERDICT_FLOOR};

const Q: i64 = 1;
const W: i64 = 2;
const E: i64 = 3;
const R: i64 = 4;

fn game(won: bool, points: &[i64]) -> Game {
    Game { won, points: points.to_vec() }
}

/// A game whose first four points all go into `first`, which is therefore maxed first.
fn maxed_first(won: bool, first: i64, rest: &[i64]) -> Game {
    game(won, &[&[first; 4], rest].concat())
}

fn modal<T>(value: T, games: i64, considered: i64) -> Option<Modal<T>> {
    Some(Modal { value, games, considered })
}

// ── Opening and first maxed ──────────────────────────────────────────────────

#[test]
fn the_opening_is_the_most_common_first_four_points() {
    let games = [
        game(true, &[Q, W, Q, E, R]),
        game(false, &[Q, W, Q, E, W]), // the same first four
        game(true, &[W, Q, W, E, R]),
    ];
    assert_eq!(summarize(&games).overall.opening, modal(vec![Q, W, Q, E], 2, 3));
}

#[test]
fn the_first_maxed_ability_reaches_level_four_first() {
    let games = [maxed_first(true, Q, &[W, E, R]), maxed_first(true, Q, &[W, E, R]), maxed_first(false, W, &[Q, E, R])];
    assert_eq!(summarize(&games).overall.first_maxed, modal(Q, 2, 3));
}

#[test]
fn the_one_seen_first_wins_a_tie() {
    let games =
        [maxed_first(true, W, &[]), maxed_first(true, Q, &[]), maxed_first(true, Q, &[]), maxed_first(true, W, &[])];
    let overall = summarize(&games).overall;
    assert_eq!(overall.first_maxed, modal(W, 2, 4));
    assert_eq!(overall.opening, modal(vec![W; 4], 2, 4));
}

#[test]
fn the_split_is_hidden_when_either_side_is_below_the_floor() {
    let mut games = vec![game(true, &[Q, W, E, R]); VERDICT_FLOOR as usize + 2];
    games.push(game(false, &[W, Q, E, R]));
    let out = summarize(&games);
    assert_eq!(out.split, None);
    assert_eq!(out.overall.games, VERDICT_FLOOR + 3);
}

#[test]
fn the_split_is_shown_when_each_side_meets_the_floor() {
    let mut games = vec![game(true, &[Q, W, E, R]); VERDICT_FLOOR as usize];
    games.extend(vec![game(false, &[W, Q, E, R]); VERDICT_FLOOR as usize]);
    let split = summarize(&games).split.unwrap();
    assert_eq!(split.wins.opening.unwrap().value, [Q, W, E, R]);
    assert_eq!(split.losses.opening.unwrap().value, [W, Q, E, R]);
    assert_eq!(split.wins.games, VERDICT_FLOOR);
}

#[test]
fn short_games_and_more_than_four_abilities_are_fine() {
    let games = [game(true, &[Q, W]), maxed_first(true, Q, &[W, E, R, 5, 6])];
    let overall = summarize(&games).overall;
    // Only the second game qualifies for either fact.
    assert_eq!(overall.opening, modal(vec![Q; 4], 1, 1));
    assert_eq!(overall.first_maxed, modal(Q, 1, 1));
    assert_eq!(overall.games, 2);
}

#[test]
fn no_games_have_no_facts() {
    let out = summarize(&[]);
    assert_eq!(out.overall.games, 0);
    assert_eq!((out.overall.opening, out.overall.first_maxed, out.split), (None, None, None));
}

// ── Ability paths (scenarios 104-109 in docs/presentation-spec.md) ───────────

/// A game that maxes these abilities at these times. Every ability is unlocked at 0
/// and gets its middle points just before it is maxed.
fn timed_game(player: Option<i64>, maxed: &[(i64, Option<i64>)]) -> PathGame {
    let mut points: Vec<(i64, Option<i64>)> = [Q, W, E, R].map(|ability| (ability, Some(0))).to_vec();
    for &(ability, at) in maxed {
        let before = at.map(|s| s - 1);
        points.extend([(ability, before), (ability, before), (ability, at)]);
    }
    PathGame { account_id: player, points }
}

/// The same, 100 seconds apart from `start` on.
fn game_from(start: i64, player: i64, maxed: &[i64]) -> PathGame {
    let times = maxed.iter().copied().zip((0..).map(|i| Some(start + i * 100))).collect::<Vec<_>>();
    timed_game(Some(player), &times)
}

fn path_game(player: i64, maxed: &[i64]) -> PathGame {
    game_from(100, player, maxed)
}

fn all_pairs() -> Vec<[i64; 2]> {
    let abilities = [Q, W, E, R];
    abilities.iter().flat_map(|a| abilities.iter().filter(move |b| a != *b).map(move |b| [*a, *b])).collect()
}

#[test]
fn a_path_is_the_first_two_maxed_in_order() {
    let out = path_summary(&[
        path_game(1, &[Q, W, E, R]),
        path_game(2, &[Q, W, R]), // the same path with another third
        path_game(2, &[Q, W]),    // the same path without a third
        path_game(3, &[W, Q, E]), // the other order is another path
        path_game(4, &[Q]),       // one maxed is no path
        PathGame { account_id: Some(5), points: vec![(Q, Some(0))] },
    ]);
    assert_eq!((out.games, out.qualifying, out.too_short, out.order_unknown), (6, 4, 2, 0));
    assert_eq!(out.players, 3); // only players with a path
    let [top, other] = &out.paths[..] else { panic!("{:?}", out.paths) };
    assert_eq!((&top.abilities[..], top.games, top.players, top.share), (&[Q, W][..], 3, 2, 0.75));
    assert_eq!(top.third, modal(E, 1, 2)); // E and R tie, the lower id wins
    assert_eq!((&other.abilities[..], other.games), (&[W, Q][..], 1));
}

/// Scenario 104: exactly at the line still counts as common.
#[test]
fn a_path_at_the_common_share_is_common() {
    let mut games: Vec<PathGame> = (0..25).map(|player| path_game(player + 1, &[Q, W])).collect();
    let others: Vec<[i64; 2]> = all_pairs().into_iter().filter(|pair| *pair != [Q, W]).collect();
    games.extend((0..75).map(|i| path_game(100 + i, &others[i as usize % others.len()])));
    let out = path_summary(&games);
    assert_eq!((out.paths[0].share, out.has_common), (COMMON_SHARE, true));
    assert_eq!(out.paths.len(), PATHS_LISTED);
}

/// Scenario 105.
#[test]
fn without_a_common_path_the_most_frequent_are_still_listed() {
    let pairs = all_pairs().repeat(3);
    let games: Vec<PathGame> = (1..).zip(&pairs).map(|(player, pair)| path_game(player, pair)).collect();
    let out = path_summary(&games);
    assert!(!out.has_common);
    assert_eq!(out.paths.iter().map(|p| p.games).collect::<Vec<_>>(), [3, 3, 3]);
    // Nothing else separates them, so the ability ids do.
    assert_eq!(out.paths[0].abilities, [Q, W]);
}

/// Scenario 106: the first two tie, or the second ties the third.
#[test]
fn abilities_maxed_in_the_same_second_count_toward_no_path() {
    let out = path_summary(&[
        timed_game(Some(1), &[(Q, Some(100)), (W, Some(100)), (E, Some(200))]),
        timed_game(Some(1), &[(Q, Some(100)), (W, Some(200)), (E, Some(200))]),
        timed_game(Some(1), &[(Q, Some(100)), (W, None)]), // a missing time is no order either
        path_game(1, &[Q, W, E]),
    ]);
    assert_eq!((out.qualifying, out.order_unknown, out.too_short), (1, 3, 0));
}

/// Scenario 106: the third and fourth tie, so the path is known and the third is not.
#[test]
fn a_tie_that_leaves_the_path_clear_still_counts() {
    let tied = timed_game(Some(1), &[(Q, Some(100)), (W, Some(200)), (E, Some(300)), (R, Some(300))]);
    assert!(has_path(&tied));
    let out = path_summary(&[tied]);
    assert_eq!((out.qualifying, out.order_unknown), (1, 0));
    assert_eq!(out.paths[0].third, None);
}

/// Points taken in the same second don't blur when Q is maxed, whichever comes first.
#[test]
fn the_order_of_points_within_a_second_does_not_matter() {
    let rest = [(Q, Some(50)), (W, Some(60)), (W, Some(60)), (Q, Some(90)), (W, Some(95))];
    for tied in [[(Q, Some(50)), (W, Some(50))], [(W, Some(50)), (Q, Some(50))]] {
        let points = [&[(Q, Some(0))][..], &tied, &rest].concat();
        assert_eq!(path_summary(&[PathGame { account_id: Some(1), points }]).paths[0].abilities, [Q, W]);
    }
}

#[test]
fn of_two_equal_paths_the_one_with_more_players_comes_first() {
    let mut games: Vec<PathGame> = (1..5).map(|player| path_game(player, &[W, Q])).collect();
    games.extend((0..4).map(|_| path_game(9, &[Q, W])));
    assert_eq!(path_summary(&games).paths.iter().map(|p| p.players).collect::<Vec<_>>(), [4, 1]);
}

#[test]
fn anonymized_players_add_games_but_no_player() {
    let maxed = [(Q, Some(100)), (W, Some(200))];
    let out = path_summary(&[Some(0), None, Some(3)].map(|player| timed_game(player, &maxed)));
    assert_eq!((out.qualifying, out.players, out.unidentified_games), (3, 1, 2));
}

/// Scenario 107.
#[test]
fn the_population_floor_counts_players() {
    assert!(enough_players(BASELINE_FLOOR));
    assert!(!enough_players(BASELINE_FLOOR - 1));
}

#[test]
fn no_games_have_no_path() {
    let out = path_summary(&[]);
    assert_eq!((out.games, out.qualifying, out.paths.len(), out.has_common), (0, 0, 0, false));
}

// ── Timing ───────────────────────────────────────────────────────────────────

fn typical(median_s: Option<f64>, games: i64) -> Typical {
    Typical { median_s, games }
}

#[test]
fn timing_is_the_median_over_the_games_that_got_there() {
    let mut games: Vec<PathGame> = [100, 200, 900].map(|start| game_from(start, 1, &[Q, W])).to_vec();
    games.push(game_from(300, 1, &[Q]));
    let out = ability_timings(&games, 3);
    assert_eq!(out[&Q].maxed, typical(Some(250.0), 4));
    assert_eq!(out[&W].maxed, typical(Some(300.0), 3));
    assert_eq!(out[&Q].unlocked, typical(Some(0.0), 4));
    assert_eq!(out[&E].maxed, typical(None, 0));
}

#[test]
fn timing_below_the_floor_is_unknown_but_keeps_its_count() {
    let out = ability_timings(&[path_game(1, &[Q, W]), path_game(1, &[Q, W])], 3);
    assert_eq!(out[&Q].maxed, typical(None, 2));
}

#[test]
fn timing_without_a_floor_still_needs_a_game() {
    assert_eq!(ability_timings(&[path_game(1, &[Q])], 0)[&W].maxed, typical(None, 0));
}

#[test]
fn timing_leaves_out_a_point_with_no_time() {
    let games = [timed_game(Some(1), &[(Q, Some(100)), (W, None)]), path_game(1, &[Q, W])];
    assert_eq!(ability_timings(&games, 1)[&W].maxed.games, 1);
}
