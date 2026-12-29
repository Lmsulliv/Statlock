//! Kill trades per enemy hero: raw counts in both directions on each matchup row, beside
//! games-faced figures they must not disturb.

use rusqlite::params;

use crate::world::{JUNE, World, set_eras};
use api::queries::matchups::personal_matchups;
use api::scope::Scope;
use api::service::matchups::{MatchupRow, matchups};

const ME: i64 = 100;
const MY_HERO: i64 = 1;
/// The enemy hero in every match, and a second one in match 1.
const E1: i64 = 2;
const E2: i64 = 3;

struct Match {
    id: i64,
    era: i64,
    mode: &'static str,
    badge: i64,
    won: bool,
    enemy_lane: i64,
    /// (killer slot, victim slot, how many times). I am slot 1 and E1 is slot 2.
    kills: &'static [(Option<i64>, i64, usize)],
}

const NORMAL_WIN: Match = Match { id: 0, era: 1, mode: "1", badge: 50, won: true, enemy_lane: 1, kills: &[] };

fn add_match(world: &World, m: &Match) {
    world.exec(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team, era_id,
                             average_badge_team0, average_badge_team1, raw_json, ingested_at)
         VALUES (?, '2026-01-01T00:00:00Z', 1800, ?, ?, ?, ?, ?, '{}', ?)",
        params![m.id, m.mode, i64::from(!m.won), m.era, m.badge, m.badge, JUNE],
    );
    add_player(world, (m.id, 1, ME, MY_HERO, 0, 1, m.won));
    add_player(world, (m.id, 2, 200, E1, 1, m.enemy_lane, !m.won));
    for (killer, victim, times) in m.kills {
        for _ in 0..*times {
            world.exec(
                "INSERT INTO kill_events(match_id, game_time_s, victim_slot, killer_slot) VALUES (?, NULL, ?, ?)",
                params![m.id, victim, killer],
            );
        }
    }
}

/// (match, slot, account, hero, team, lane, won)
fn add_player(world: &World, player: (i64, i64, i64, i64, i64, i64, bool)) {
    world.exec(
        "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, lane, won)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
        player,
    );
}

/// Six matches against E1, so that every scope filter keeps some and drops some. In every
/// Normal game: I kill E1 2 + 0 + 5 + 7 + 4 = 18 times and E1 kills me 1 + 2 = 3 times.
fn trades_world() -> World {
    let world = World::empty();
    for (hero, name) in [(MY_HERO, "Wraith"), (E1, "Bebop"), (E2, "Lash")] {
        world.exec("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, ?, 't')", params![hero, name]);
    }
    set_eras(&world.db, &[("E1", "2026-01-01T00:00:00Z"), ("E2", "2026-04-01T00:00:00Z")]).unwrap();
    let matches = [
        // The tower that kills me has no slot, so it is never a trade.
        Match { id: 1, kills: &[(Some(1), 2, 2), (Some(2), 1, 1), (None, 1, 1)], ..NORMAL_WIN },
        Match { id: 2, won: false, kills: &[(Some(2), 1, 2)], ..NORMAL_WIN },
        Match { id: 3, era: 2, kills: &[(Some(1), 2, 5)], ..NORMAL_WIN },
        Match { id: 4, mode: "4", kills: &[(Some(1), 2, 10)], ..NORMAL_WIN },
        Match { id: 5, badge: 5, kills: &[(Some(1), 2, 7)], ..NORMAL_WIN },
        Match { id: 6, enemy_lane: 3, kills: &[(Some(1), 2, 4)], ..NORMAL_WIN },
    ];
    for m in &matches {
        add_match(&world, m);
    }
    add_player(&world, (1, 3, 201, E2, 1, 1, false));
    world.exec("INSERT INTO kill_events(match_id, victim_slot, killer_slot) VALUES (1, 3, 1)", []);
    world
}

fn my_scope() -> Scope {
    Scope { account_id: Some(ME), ..Default::default() }
}

fn row(world: &World, scope: Scope, enemy_hero: i64) -> MatchupRow {
    let rows = matchups(&world.ctx(), &scope.snapped(), None).unwrap();
    rows.into_iter().find(|row| row.enemy_hero_id == enemy_hero).expect("a row for the enemy hero")
}

/// (I killed them, they killed me, games)
fn counts(row: &MatchupRow) -> (i64, i64, i64) {
    (row.kills_by_you_on_them, row.kills_by_them_on_you, row.games)
}

#[test]
fn both_directions_are_counted_per_enemy_hero() {
    let world = trades_world();
    assert_eq!(counts(&row(&world, my_scope(), E1)), (18, 3, 5));
    assert_eq!(counts(&row(&world, my_scope(), E2)), (1, 0, 1));
}

#[test]
fn trades_do_not_change_games_and_wins() {
    let world = trades_world();
    let row = row(&world, my_scope(), E1);
    let personal = personal_matchups(&world.db, &my_scope(), None).unwrap();
    let personal = personal.iter().find(|p| p.enemy_hero == E1).unwrap();
    assert_eq!((row.games, row.wins), (personal.games, personal.wins));
    assert_eq!((row.games, row.wins), (5, 4));
}

#[test]
fn trades_follow_every_scope_filter() {
    let world = trades_world();
    let cases = [
        ("era", Scope { era_ids: Some(vec![1]), ..my_scope() }, (13, 3, 4)),
        ("badge", Scope { badge_min: 40, badge_max: 60, ..my_scope() }, (11, 3, 4)),
        ("mode", Scope { game_mode: "4".into(), ..my_scope() }, (10, 0, 1)),
        ("in lane", Scope { in_lane: true, ..my_scope() }, (14, 3, 4)),
    ];
    for (filter, scope, expected) in cases {
        assert_eq!(counts(&row(&world, scope, E1)), expected, "{filter}");
    }
}
