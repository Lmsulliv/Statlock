//! Recurring players: shared games with teammates and against opponents, judged against
//! the account's own rate. The gate and the split are tested in the stats crate.

use api::queries::results::recurring_co_players;
use api::scope::Scope;
use api::service::recurring::{CoPlayerRow, RecurringPlayers, recurring_players};
use chrono::{TimeDelta, TimeZone, Utc};
use rusqlite::params;
use serde_json::json as j;
use stats::Verdict;
use stats::recurring::MIN_CO_OCCURRENCE;
use tracker::time::to_iso;

use crate::habits::{WHEN, add_hero, own_account};
use crate::world::{World, json};

const ME: i64 = 1;
/// Labelled by the viewer.
const FRIEND: i64 = 2;
/// Known only by its id.
const MATE: i64 = 100;
/// Known by its Steam persona.
const NEMESIS: i64 = 200;
/// Only 2 shared games, below the minimum.
const NOISE: i64 = 300;
const H7: i64 = 7;
const H8: i64 = 8;

/// One match of mine: my hero and result, and one other player as (account, team, lane).
/// I am on team 0, in lane 1.
fn add_match(world: &World, id: i64, won: bool, hero: i64, other: (i64, i64, i64)) {
    let start = to_iso(Utc.with_ymd_and_hms(2026, 6, 15, 12, 0, 0).unwrap() + TimeDelta::minutes(id));
    let winning_team = i64::from(!won);
    world.exec(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team, raw_json, ingested_at)
         VALUES (?, ?, 1800, '1', ?, '{}', ?)",
        params![id, start, winning_team, start],
    );
    let (account, team, lane) = other;
    for (slot, account, hero, team, lane) in [(1, ME, hero, 0, 1), (2, account, H7, team, lane)] {
        world.exec(
            "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, lane, won)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
            params![id, slot, account, hero, team, lane, team == winning_team],
        );
    }
}

fn base_world() -> World {
    let world = World::empty();
    add_hero(&world, H7, "Wraith");
    add_hero(&world, H8, "Abrams");
    own_account(&world, ME);
    world
}

fn seeded() -> World {
    let world = base_world();
    world.exec(
        "INSERT INTO account_labels(user_id, account_id, display_name, updated_at) VALUES (1, ?, 'Pocket', ?)",
        params![FRIEND, WHEN],
    );
    world.exec(
        "INSERT INTO steam_personas(account_id, persona_name, fetched_at) VALUES (?, 'NemesisHandle', ?)",
        params![NEMESIS, WHEN],
    );
    let games: [(i64, i64, i64, &[bool]); 5] = [
        (MATE, 0, H7, &[true, true, true, true, false]),
        (MATE, 0, H8, &[false, false]),
        (NEMESIS, 1, H7, &[false, false, false, false, true]),
        (FRIEND, 0, H7, &[true, false, true]),
        (NOISE, 0, H7, &[true, false]),
    ];
    let mut id = 0;
    for (account, team, hero, results) in games {
        for won in results {
            id += 1;
            add_match(&world, id, *won, hero, (account, team, 1));
        }
    }
    world
}

fn recurring(world: &World, hero_id: Option<i64>) -> RecurringPlayers {
    recurring_players(&world.ctx(), &Scope::default(), hero_id, Some(1)).unwrap()
}

fn find(rows: &[CoPlayerRow], account: i64) -> &CoPlayerRow {
    rows.iter().find(|row| row.account_id == account).unwrap()
}

#[test]
fn overall_is_the_accounts_own_record() {
    let body = json(recurring(&seeded(), None));
    assert_eq!(body["overall"], j!({"games": 17, "wins": 8, "winrate": 0.4706}));
    assert_eq!((&body["min_co_occurrence"], &body["hero_id"]), (&j!(MIN_CO_OCCURRENCE), &j!(null)));
}

#[test]
fn shared_games_and_wins_are_counted_per_side_most_shared_first() {
    let result = recurring(&seeded(), None);
    let counts =
        |rows: &[CoPlayerRow]| rows.iter().map(|row| (row.account_id, row.games, row.wins)).collect::<Vec<_>>();
    // NOISE shares too few games to be listed on either side.
    assert_eq!(counts(&result.teammates), [(MATE, 7, 4), (FRIEND, 3, 2)]);
    assert_eq!(counts(&result.opponents), [(NEMESIS, 5, 1)]);
}

#[test]
fn a_thin_recurring_player_is_listed_without_a_verdict() {
    let result = recurring(&seeded(), None);
    let friend = find(&result.teammates, FRIEND);
    assert_eq!((friend.games, friend.stats.verdict), (3, Verdict::NotEnoughData));
}

#[test]
fn a_name_is_the_label_then_the_persona_then_the_id() {
    let world = seeded();
    let result = recurring(&world, None);
    let name = |rows: &[CoPlayerRow], id| find(rows, id).display_name.clone().unwrap();
    assert_eq!(name(&result.teammates, FRIEND), "Pocket");
    assert_eq!(name(&result.opponents, NEMESIS), "NemesisHandle");
    assert_eq!(name(&result.teammates, MATE), "100");

    // Labels are private to the user who wrote them.
    let visitor = recurring_players(&world.ctx(), &Scope::default(), None, None).unwrap();
    assert_eq!(name(&visitor.teammates, FRIEND), "2");
}

#[test]
fn the_baseline_is_the_accounts_own_rate() {
    let result = recurring(&seeded(), None);
    let mate = find(&result.teammates, MATE);
    assert_eq!((mate.stats.global_matches, mate.stats.global_rate), (17, Some(0.4706)));
}

#[test]
fn a_hero_filter_narrows_the_games_and_the_baseline() {
    let result = recurring(&seeded(), Some(H7));
    assert_eq!((result.hero_id, result.overall.games), (Some(H7), 15)); // without the two games on hero 8
    let mate = find(&result.teammates, MATE);
    assert_eq!((mate.games, mate.wins), (5, 4));
}

#[test]
fn anonymized_players_are_not_co_players() {
    let world = base_world();
    for id in 700..704 {
        add_match(&world, id, true, H7, (MATE, 0, 1));
        world.exec(
            "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, won)
             VALUES (?, 3, 0, 7, 1, 0)",
            [id],
        );
    }
    let scope = Scope { account_id: Some(ME), ..Scope::default() };
    let ids: Vec<_> = recurring_co_players(&world.db, &scope, None).unwrap().iter().map(|co| co.account_id).collect();
    assert_eq!(ids, [MATE]);
}

/// The toggle picks which co-players count inside a match, not which matches I played, so
/// my own record stays the same.
#[test]
fn in_lane_keeps_only_games_shared_in_my_lane_pair() {
    let world = base_world();
    // Lane 2 is in the pair of my lane 1; lane 3 is not.
    for (id, lane) in [(701, 2), (702, 2), (703, 2), (704, 2), (705, 3), (706, 3), (707, 3)] {
        add_match(&world, id, true, H7, (MATE, 0, lane));
    }
    for (in_lane, shared) in [(false, 7), (true, 4)] {
        let scope = Scope { account_id: Some(ME), in_lane, ..Scope::default() };
        let result = recurring_players(&world.ctx(), &scope, None, Some(1)).unwrap();
        assert_eq!(find(&result.teammates, MATE).games, shared);
        assert_eq!(result.overall.games, 7);
    }
}

#[test]
fn no_account_gives_the_empty_shape() {
    let expected = j!({
        "teammates": [],
        "opponents": [],
        "overall": {"games": 0, "wins": 0, "winrate": null},
        "min_co_occurrence": MIN_CO_OCCURRENCE,
        "hero_id": null,
    });
    assert_eq!(json(recurring(&World::empty(), None)), expected);
}
