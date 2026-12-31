//! The v_my_matchups view on a hand-computed example, and who counts as an opponent.
//!
//! Three matches with two players per team. Account 100 is "self" and always plays hero 1:
//! - A (era 1): won against heroes 2 and 3, beside account 200 on hero 6.
//! - B (era 1): lost against heroes 2 and 4, beside a stranger on hero 6.
//! - C (era 2): won against heroes 2 and 3, beside a stranger on hero 6.

use rusqlite::params;
use stats::mix::Cell;

use crate::world::World;
use api::queries::matchups::{PersonalMatchup, personal_matchups};
use api::scope::Scope;

const SELF_ACCOUNT: i64 = 100;
const BYSTANDER: i64 = 200;

fn add_player(world: &World, match_id: i64, slot: i64, account: i64, hero: i64, team: i64, won: bool) {
    world.exec(
        "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, won) VALUES (?, ?, ?, ?, ?, ?)",
        params![match_id, slot, account, hero, team, won],
    );
}

fn add_match(world: &World, match_id: i64, era_id: i64) {
    world.exec(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team, era_id, raw_json, ingested_at)
         VALUES (?, '2026-06-15T12:00:00+00:00', 1800, '1', 0, ?, '{}', 't')",
        [match_id, era_id],
    );
}

fn hand_computed_world() -> World {
    let world = World::empty();
    for hero in [1, 2, 3, 4, 6] {
        world.exec("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, 'Hero', 't')", [hero]);
    }
    crate::world::set_eras(&world.db, &[("Era1", "2026-01-01T00:00:00Z"), ("Era2", "2026-04-01T00:00:00Z")]).unwrap();
    for (account, is_self) in [(SELF_ACCOUNT, 1), (BYSTANDER, 0)] {
        world
            .exec("INSERT INTO tracked_accounts(account_id, is_self, added_at) VALUES (?, ?, 't')", [account, is_self]);
    }
    world.exec(
        "INSERT INTO user_accounts(user_id, account_id, is_self, added_at) VALUES (1, ?, 1, 't')",
        [SELF_ACCOUNT],
    );

    // (match, era, my team, my teammate, enemy heroes); team 0 always wins.
    for (match_id, era, team, teammate, enemies) in
        [(1, 1, 0, BYSTANDER, [2, 3]), (2, 1, 1, 303, [2, 4]), (3, 2, 0, 306, [2, 3])]
    {
        add_match(&world, match_id, era);
        add_player(&world, match_id, 1, SELF_ACCOUNT, 1, team, team == 0);
        add_player(&world, match_id, 2, teammate, 6, team, team == 0);
        for (i, hero) in (0..).zip(enemies) {
            add_player(&world, match_id, 3 + i, 1000 + 10 * match_id + i, hero, 1 - team, team == 1);
        }
    }
    world
}

/// The whole view, so it also shows that the bystander has no rows and that a teammate's
/// hero is never an enemy.
#[test]
fn the_view_matches_the_hand_computed_example() {
    let world = hand_computed_world();
    let mut statement = world
        .db
        .prepare(
            "SELECT account_id, my_hero, enemy_hero, era_id, games, wins FROM v_my_matchups ORDER BY era_id, enemy_hero",
        )
        .unwrap();
    let rows: Vec<[i64; 6]> = statement
        .query_map([], |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?]))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rows,
        [
            [SELF_ACCOUNT, 1, 2, 1, 2, 1], // A won, B lost
            [SELF_ACCOUNT, 1, 3, 1, 1, 1], // A
            [SELF_ACCOUNT, 1, 4, 1, 1, 0], // B
            [SELF_ACCOUNT, 1, 2, 2, 1, 1], // C
            [SELF_ACCOUNT, 1, 3, 2, 1, 1], // C
        ]
    );
}

/// An anonymized opponent (account 0) still played a known hero. Recurring co-players, by
/// contrast, leave account 0 out.
#[test]
fn matchups_count_anonymized_opponents() {
    let world = World::empty();
    for hero in [7, 15] {
        world.exec("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, 'Hero', 't')", [hero]);
    }
    for match_id in [800, 801, 802] {
        world.exec(
            "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team, raw_json, ingested_at)
             VALUES (?, '2026-06-15T12:00:00+00:00', 1800, '1', 0, '{}', 't')",
            [match_id],
        );
        add_player(&world, match_id, 1, 1, 7, 0, true);
        add_player(&world, match_id, 2, 0, 15, 1, false);
    }
    let scope = Scope { account_id: Some(1), ..Default::default() };
    let rows = personal_matchups(&world.db, &scope, None).unwrap();
    assert_eq!(rows, [PersonalMatchup { cell: Cell { group: (7, 15), era_id: None }, games: 3, wins: 3 }]);
}
