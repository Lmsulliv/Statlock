//! The co-occurrence gate and the teammate/opponent split (docs/data-model.md).

use stats::VERDICT_FLOOR;
use stats::recurring::{CoPlayer, MIN_CO_OCCURRENCE, Recurring, split_recurring};

const WITH: bool = true;
const AGAINST: bool = false;

fn row(account_id: i64, same_team: bool, games: i64, wins: i64) -> CoPlayer {
    CoPlayer { account_id, same_team, games, wins }
}

fn split(rows: Vec<CoPlayer>) -> Recurring {
    split_recurring(rows, MIN_CO_OCCURRENCE)
}

fn ids(players: &[CoPlayer]) -> Vec<i64> {
    players.iter().map(|p| p.account_id).collect()
}

/// A player can be listed and still be too thin for a verdict.
#[test]
fn the_gate_is_below_the_verdict_floor() {
    const { assert!(MIN_CO_OCCURRENCE < VERDICT_FLOOR) };
}

#[test]
fn players_below_the_minimum_are_dropped() {
    assert_eq!(split(vec![row(10, WITH, 2, 2), row(11, AGAINST, 2, 0)]), Recurring::default());
}

#[test]
fn players_at_the_minimum_are_kept() {
    assert_eq!(ids(&split(vec![row(10, WITH, MIN_CO_OCCURRENCE, 2)]).teammates), [10]);
}

#[test]
fn the_minimum_can_be_changed() {
    assert_eq!(ids(&split_recurring(vec![row(10, WITH, 2, 1)], 2).teammates), [10]);
}

#[test]
fn players_are_split_by_side() {
    let out = split(vec![row(10, WITH, 5, 3), row(20, AGAINST, 5, 2)]);
    assert_eq!((ids(&out.teammates), ids(&out.opponents)), (vec![10], vec![20]));
}

#[test]
fn the_same_account_can_be_on_both_sides() {
    let out = split(vec![row(10, WITH, 4, 3), row(10, AGAINST, 6, 1)]);
    assert_eq!(out.teammates, [row(10, WITH, 4, 3)]);
    assert_eq!(out.opponents, [row(10, AGAINST, 6, 1)]);
}

#[test]
fn most_shared_games_come_first() {
    let out = split(vec![row(10, WITH, 5, 1), row(11, WITH, 9, 4), row(12, WITH, 7, 7)]);
    assert_eq!(ids(&out.teammates), [11, 12, 10]);
}

#[test]
fn ties_break_by_account_id() {
    let out = split(vec![row(20, AGAINST, 5, 1), row(10, AGAINST, 5, 4)]);
    assert_eq!(ids(&out.opponents), [10, 20]);
}

#[test]
fn no_rows_give_no_players() {
    assert_eq!(split(vec![]), Recurring::default());
}
