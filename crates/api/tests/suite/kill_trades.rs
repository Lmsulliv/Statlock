//! Kill trades: raw counts in both directions. Per enemy hero, on each matchup row beside
//! games-faced figures they must not disturb; and per enemy player, in match detail.

use ingest::parse::{KnownIds, insert_match, parse_metadata};
use rusqlite::params;
use serde_json::json;

use crate::habits::own_account;
use crate::world::{JUNE, World, set_eras};
use api::queries::matchups::personal_matchups;
use api::scope::Scope;
use api::service::matches::{Trade, match_detail};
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
    let of_e1 = || personal.iter().filter(|record| record.cell.group.1 == E1);
    let games_and_wins = (of_e1().map(|r| r.games).sum(), of_e1().map(|r| r.wins).sum());
    assert_eq!((row.games, row.wins), games_and_wins);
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

// ── In one match, per enemy player ───────────────────────────────────────────

const ONE_MATCH: i64 = 999;
const ENEMY: i64 = 333;
/// The hero of the enemy whose profile is private, in slot 4.
const HIDDEN_HERO: i64 = 20;

/// Me and an ally in slots 1 and 2 against slots 3 and 4, stored as the worker does.
/// Slot 3 kills me twice and my ally once. I kill slots 3 and 4 once each. Slot 4 also
/// dies to slot 99, which nobody has, so that is no trade.
fn one_match_world() -> World {
    let world = World::empty();
    for (hero, name) in [(7, "Wraith"), (10, "McGinnis"), (15, "Bebop"), (HIDDEN_HERO, "Lash")] {
        world.exec(
            "INSERT INTO heroes(hero_id, name, image_url, fetched_at) VALUES (?, ?, ?, 't')",
            params![hero, name, format!("http://img/{hero}.png")],
        );
    }
    own_account(&world, ME);
    let death = |at: i64, killer: i64| json!({ "game_time_s": at, "killer_player_slot": killer });
    let meta = json!({ "match_info": {
        "match_id": ONE_MATCH, "start_time": 0, "duration_s": 1800, "game_mode": 1, "winning_team": 0,
        "average_badge_team0": 50, "average_badge_team1": 52,
        "players": [
            { "player_slot": 1, "account_id": ME, "hero_id": 7, "team": 0, "assigned_lane": 1,
              "death_details": [death(420, 3), death(1300, 3)] },
            { "player_slot": 2, "account_id": 222, "hero_id": 10, "team": 0, "assigned_lane": 2,
              "death_details": [death(300, 3)] },
            { "player_slot": 3, "account_id": ENEMY, "hero_id": 15, "team": 1, "assigned_lane": 1,
              "death_details": [death(900, 1)] },
            { "player_slot": 4, "account_id": 0, "hero_id": HIDDEN_HERO, "team": 1, "assigned_lane": 2,
              "death_details": [death(1000, 1), death(1200, 99)] },
        ],
    } });
    let body = meta.to_string();
    insert_match(&world.db, &parse_metadata(&meta, &body, &KnownIds::default(), None, JUNE).unwrap()).unwrap();
    world
}

/// The trades seen from `account_id`'s side, mine for None.
fn trades_in_match(world: &World, account_id: Option<i64>) -> Vec<Trade> {
    match_detail(&world.ctx(), ONE_MATCH, account_id, Some(1)).unwrap().unwrap().trades
}

/// (slot, I killed them, they killed me)
fn trade_counts(trades: &[Trade]) -> Vec<(i64, i64, i64)> {
    trades.iter().map(|t| (t.player_slot.unwrap(), t.kills_by_you_on_them, t.kills_by_them_on_you)).collect()
}

#[test]
fn match_trades_are_with_the_enemy_team_only() {
    assert_eq!(trade_counts(&trades_in_match(&one_match_world(), None)), [(3, 1, 2), (4, 1, 0)]);
}

#[test]
fn an_enemy_with_a_private_profile_still_shows_their_hero() {
    let trades = trades_in_match(&one_match_world(), None);
    let hidden = trades.iter().find(|trade| trade.player_slot == Some(4)).unwrap();
    assert_eq!((hidden.account_id, hidden.hero_id), (Some(0), Some(HIDDEN_HERO)));
    assert_eq!((hidden.hero_name.as_str(), hidden.image_url.as_deref()), ("Lash", Some("http://img/20.png")));
}

#[test]
fn match_trades_can_be_from_another_players_side() {
    assert_eq!(trade_counts(&trades_in_match(&one_match_world(), Some(ENEMY))), [(1, 2, 1), (2, 1, 0)]);
}

#[test]
fn an_account_that_was_not_in_the_match_has_no_trades() {
    assert_eq!(trades_in_match(&one_match_world(), Some(99_999)), []);
}
