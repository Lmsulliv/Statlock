//! Baselines weighted by the player's own mix, with numbers small enough to check by hand.

use std::collections::BTreeMap;

use stats::VerdictReason;
use stats::mix::{BaselineSize, Cell, FieldGames, Mix, PLAYER_FLOOR};

use crate::close;

const HAZE: i64 = 1;
const LASH: i64 = 2;

fn cell(group: i64, era: i64) -> Cell<i64> {
    Cell { group, era_id: Some(era) }
}

fn mine(games: &[(Cell<i64>, i64)]) -> BTreeMap<Cell<i64>, i64> {
    games.iter().copied().collect()
}

fn field(games: &[(Cell<i64>, i64)]) -> BTreeMap<Cell<i64>, FieldGames<'static>> {
    games.iter().map(|(cell, games)| (*cell, FieldGames { games: *games, players: None })).collect()
}

fn mean(mix: &Mix<i64>, means: &[(Cell<i64>, f64)]) -> f64 {
    mix.mean(|cell| means.iter().find(|(c, _)| c == cell).expect("a mean for every weighted cell").1)
}

#[test]
fn each_hero_weighs_as_much_as_the_player_played_it() {
    let (haze, lash) = (cell(HAZE, 1), cell(LASH, 1));
    // The field plays mostly Lash (10 a game), I mostly Haze (2 a game).
    let field = field(&[(haze, 100), (lash, 900)]);
    let mix = Mix::new(&mine(&[(haze, 9), (lash, 1)]), &field).unwrap();
    // 0.9 * 2 + 0.1 * 10 = 2.8, and not the field's own 0.1 * 2 + 0.9 * 10 = 9.2.
    assert!(close(mean(&mix, &[(haze, 2.0), (lash, 10.0)]), 2.8));
    // 1 / (0.81 / 100 + 0.01 / 900) = 123.29
    assert_eq!(mix.size.games, 123);
}

#[test]
fn the_fields_own_mix_is_worth_every_one_of_its_games() {
    let (haze, lash) = (cell(HAZE, 1), cell(LASH, 1));
    let mix = Mix::new(&mine(&[(haze, 3), (lash, 9)]), &field(&[(haze, 100), (lash, 300)])).unwrap();
    assert_eq!(mix.size, BaselineSize { games: 400, players: None });
}

#[test]
fn much_weight_on_few_games_makes_a_thin_baseline_however_many_there_are_elsewhere() {
    let (haze, lash) = (cell(HAZE, 1), cell(LASH, 1));
    let mix = Mix::new(&mine(&[(haze, 9), (lash, 1)]), &field(&[(haze, 10), (lash, 100_000)])).unwrap();
    // 1 / (0.81 / 10 + ...) = 12.3
    assert_eq!((mix.size.games, mix.size.thin_reason()), (12, Some(VerdictReason::ThinBaseline)));
}

#[test]
fn a_hero_the_field_never_played_takes_no_part() {
    let (haze, lash) = (cell(HAZE, 1), cell(LASH, 1));
    let mix = Mix::new(&mine(&[(haze, 4), (lash, 6)]), &field(&[(haze, 50), (lash, 0)])).unwrap();
    assert_eq!((mix.covers(HAZE), mix.covers(LASH)), (true, false));
    assert!(close(mean(&mix, &[(haze, 3.0)]), 3.0));
    assert_eq!(Mix::new(&mine(&[(lash, 6)]), &field(&[(haze, 50)])), None);
    assert_eq!(Mix::new(&mine(&[]), &field(&[(haze, 50)])), None);
}

#[test]
fn games_are_compared_within_their_own_era() {
    let (early, late) = (cell(HAZE, 1), cell(HAZE, 2));
    let field = field(&[(early, 900), (late, 100)]);
    let mix = Mix::new(&mine(&[(late, 10)]), &field).unwrap();
    assert!(close(mean(&mix, &[(early, 5.0), (late, 8.0)]), 8.0));
    assert_eq!(mix.size.games, 100);
}

#[test]
fn an_era_with_too_few_games_falls_back_on_the_heros_every_era() {
    let (early, late) = (cell(HAZE, 1), cell(HAZE, 2));
    let field = field(&[(early, 90), (late, 10)]);
    let means = [(early, 5.0), (late, 8.0)];
    let all_late = Mix::new(&mine(&[(late, 10)]), &field).unwrap();
    // The plain average over all 100 games: 0.9 * 5 + 0.1 * 8 = 5.3.
    assert!(close(mean(&all_late, &means), 5.3));
    assert_eq!(all_late.size.games, 100);
    // Half my games match the first era, half fall back: 0.5 * 5 + 0.5 * 5.3 = 5.15.
    let half = Mix::new(&mine(&[(early, 5), (late, 5)]), &field).unwrap();
    assert!(close(mean(&half, &means), 5.15));
}

/// Matches from before the first era have no era, and a stored all-time row is era 0.
#[test]
fn an_all_time_row_serves_games_of_any_era() {
    let all_time = cell(HAZE, 0);
    let mine = mine(&[(cell(HAZE, 3), 4), (Cell { group: HAZE, era_id: None }, 6)]);
    let mix = Mix::new(&mine, &field(&[(all_time, 500)])).unwrap();
    assert!(close(mean(&mix, &[(all_time, 0.51)]), 0.51));
    assert_eq!(mix.size.games, 500);
}

/// Trends averages the expectation of each game in a window, one game at a time.
#[test]
fn the_baseline_is_the_average_of_what_each_game_is_compared_with() {
    let cells = [cell(HAZE, 1), cell(HAZE, 2), cell(LASH, 2)];
    let field = field(&[(cells[0], 90), (cells[1], 10), (cells[2], 40)]);
    let means = [(cells[0], 5.0), (cells[1], 8.0), (cells[2], 1.0)];
    let games = [7, 2, 11];
    let whole = Mix::new(&cells.into_iter().zip(games).collect(), &field).unwrap();
    let one_by_one = cells.map(|cell| mean(&Mix::new(&mine(&[(cell, 1)]), &field).unwrap(), &means));
    let average = one_by_one.iter().zip(games).map(|(mean, n)| mean * n as f64).sum::<f64>() / 20.0;
    assert!(close(mean(&whole, &means), average));
}

// ── Who played the baseline ──────────────────────────────────────────────────

fn played_by(players: &[(i64, i64)]) -> BaselineSize {
    let haze = cell(HAZE, 1);
    let games = players.iter().map(|(_, games)| games).sum();
    let field = BTreeMap::from([(haze, FieldGames { games, players: Some(players) })]);
    Mix::new(&mine(&[(haze, 1)]), &field).unwrap().size
}

#[test]
fn equal_players_count_in_full_and_a_dominant_one_drags_the_number_down() {
    let equal: Vec<_> = (1..=25).map(|account| (account, 4)).collect();
    assert_eq!(played_by(&equal).players, Some(25));
    // One player with half of 200 games, 100 with one each: 1 / (0.25 + 100 / 200²) = 3.96.
    let mut dominated: Vec<_> = (1..=100).map(|account| (account, 1)).collect();
    dominated.push((999, 100));
    let size = played_by(&dominated);
    assert_eq!((size.games, size.players), (200, Some(3)));
    assert_eq!(size.thin_reason(), Some(VerdictReason::FewPlayers));
}

#[test]
fn the_player_floor_is_the_first_number_of_players_that_passes() {
    let players = |n: i64| (1..=n).map(|account| (account, 30)).collect::<Vec<_>>();
    assert_eq!(played_by(&players(PLAYER_FLOOR - 1)).thin_reason(), Some(VerdictReason::FewPlayers));
    assert!(played_by(&players(PLAYER_FLOOR)).is_solid());
}

#[test]
fn anonymous_games_are_not_one_person() {
    assert_eq!(played_by(&[(0, 60)]).players, Some(60));
}

#[test]
fn one_player_on_several_heroes_is_still_one_player() {
    let (haze, lash) = (cell(HAZE, 1), cell(LASH, 1));
    let same = [(5, 40)];
    let field = BTreeMap::from([haze, lash].map(|cell| (cell, FieldGames { games: 40, players: Some(&same[..]) })));
    assert_eq!(Mix::new(&mine(&[(haze, 1), (lash, 1)]), &field).unwrap().size.players, Some(1));
}

/// An era whose games one player supplied is no better than an era without enough games.
#[test]
fn an_era_dominated_by_one_player_falls_back_too() {
    let (early, late) = (cell(HAZE, 1), cell(HAZE, 2));
    let many: Vec<_> = (1..=60).map(|account| (account, 1)).collect();
    let field = BTreeMap::from([
        (early, FieldGames { games: 60, players: Some(&many[..]) }),
        (late, FieldGames { games: 40, players: Some(&[(99, 40)]) }),
    ]);
    let mix = Mix::new(&mine(&[(late, 10)]), &field).unwrap();
    assert!(close(mean(&mix, &[(early, 5.0), (late, 10.0)]), 7.0));
}

#[test]
fn a_size_names_why_it_is_thin() {
    let size = |games, players| BaselineSize { games, players }.thin_reason();
    assert_eq!(size(0, None), None);
    assert_eq!(size(29, Some(1)), Some(VerdictReason::ThinBaseline));
    assert_eq!(size(30, None), None);
    assert_eq!(size(500, Some(2)), Some(VerdictReason::FewPlayers));
    assert!(!BaselineSize::from(0).is_solid());
}
