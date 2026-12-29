//! One match in detail: the roster and the kill feed come from the archived metadata,
//! purchases and ability points from their tables.

use api::match_detail::{parse_deaths, parse_detail, parse_players};
use api::service::matches::match_detail;
use rusqlite::params;
use serde_json::{Value, json};
use tracker::rawstore;

use crate::http::Server;
use crate::world::{self, World};

const ME: i64 = 1;
const ALLY: i64 = 222;
const ENEMY1: i64 = 333;
const ENEMY2: i64 = 444;
const MATCH_ID: i64 = 999;
const H_ME: i64 = 7;
const H_ALLY: i64 = 10;
const H_ENEMY1: i64 = 15;
const H_ENEMY2: i64 = 20;
const IT_A: i64 = 100;
const IT_B: i64 = 101;
const JUNE: &str = "2026-06-15T12:00:00+00:00";

/// Two players a side in slots 1-4. One death names a killer slot (99) that no player
/// has, which stands for a tower or creep kill.
fn meta() -> Value {
    json!({
        "match_info": {
            "match_id": MATCH_ID, "duration_s": 1800, "game_mode": 1, "winning_team": 0,
            "average_badge_team0": 50, "average_badge_team1": 52,
            "players": [
                { "player_slot": 1, "account_id": ME, "hero_id": H_ME, "team": 0, "assigned_lane": 1,
                  "kills": 5, "deaths": 2, "assists": 7, "net_worth": 12000, "last_hits": 100, "denies": 10,
                  "death_details": [{ "game_time_s": 420, "killer_player_slot": 3 },
                                    { "game_time_s": 1200, "killer_player_slot": 99 }] },
                { "player_slot": 2, "account_id": ALLY, "hero_id": H_ALLY, "team": 0, "assigned_lane": 2,
                  "kills": 2, "deaths": 1, "assists": 3, "net_worth": 9000, "last_hits": 60, "denies": 5,
                  "death_details": [{ "game_time_s": 300, "killer_player_slot": 4 }] },
                { "player_slot": 3, "account_id": ENEMY1, "hero_id": H_ENEMY1, "team": 1, "assigned_lane": 1,
                  "kills": 6, "deaths": 1, "assists": 2, "net_worth": 14000, "last_hits": 120, "denies": 12,
                  "death_details": [{ "game_time_s": 900, "killer_player_slot": 1 }] },
                { "player_slot": 4, "account_id": ENEMY2, "hero_id": H_ENEMY2, "team": 1, "assigned_lane": 2,
                  "kills": 1, "deaths": 0, "assists": 8, "net_worth": 8000, "last_hits": 40, "denies": 2,
                  "death_details": [] },
            ],
        }
    })
}

// ── Parsing ──────────────────────────────────────────────────────────────────

#[test]
fn the_roster_is_read_and_the_winner_derived() {
    let players = parse_players(&meta());
    assert_eq!(players.len(), 4);
    assert_eq!(
        world::json(&players[0]),
        json!({ "player_slot": 1, "account_id": ME, "hero_id": H_ME, "team": 0, "lane": 1, "kills": 5, "deaths": 2,
                "assists": 7, "net_worth": 12000, "last_hits": 100, "denies": 10, "won": true })
    );
    assert_eq!(players[2].won, Some(false));
}

/// Street Brawl sends a placeholder 0 for denies, which must not read as a real count.
#[test]
fn denies_are_unknown_in_a_mode_that_does_not_report_them() {
    let mut brawl = meta();
    brawl["match_info"]["game_mode"] = json!(4);
    assert!(parse_players(&brawl).iter().all(|p| p.denies.is_none()));
}

#[test]
fn deaths_are_in_game_order_with_the_killer_found_by_slot() {
    let deaths = parse_deaths(&meta());
    assert_eq!(deaths.iter().map(|d| d.game_time_s).collect::<Vec<_>>(), [Some(300), Some(420), Some(900), Some(1200)]);
    assert_eq!(
        world::json(&deaths[0]),
        json!({ "game_time_s": 300, "victim_slot": 2, "victim_hero_id": H_ALLY, "victim_team": 0,
                "killer_slot": 4, "killer_hero_id": H_ENEMY2, "killer_team": 1 })
    );
}

#[test]
fn a_death_without_a_time_sorts_last() {
    let mut meta = meta();
    meta["match_info"]["players"][0]["death_details"][0]["game_time_s"] = Value::Null;
    assert_eq!(parse_deaths(&meta).last().unwrap().game_time_s, None);
}

#[test]
fn a_killer_slot_nobody_has_is_kept_without_a_hero() {
    let deaths = parse_deaths(&meta());
    let by_tower = deaths.iter().find(|d| d.game_time_s == Some(1200)).unwrap();
    assert_eq!((by_tower.killer_slot, by_tower.killer_hero_id, by_tower.killer_team), (Some(99), None, None));
}

#[test]
fn an_empty_payload_gives_empty_lists() {
    for empty in [json!({}), json!({ "match_info": null }), json!({ "match_info": { "players": null } })] {
        assert_eq!(world::json(parse_detail(&empty)), json!({ "players": [], "deaths": [] }), "{empty}");
    }
}

// ── The assembled response ───────────────────────────────────────────────────

fn detail_world() -> World {
    let world = World::empty();
    for (id, name) in [(H_ME, "Wraith"), (H_ALLY, "McGinnis"), (H_ENEMY1, "Bebop"), (H_ENEMY2, "Lash")] {
        world.exec(
            "INSERT INTO heroes(hero_id, name, image_url, fetched_at) VALUES (?, ?, ?, ?)",
            params![id, name, format!("http://img/{id}.png"), JUNE],
        );
    }
    for (id, name) in [(IT_A, "Headshot Booster"), (IT_B, "Extra Health")] {
        world.exec(
            "INSERT INTO items(item_id, name, image_url, fetched_at) VALUES (?, ?, ?, ?)",
            params![id, name, format!("http://img/i{id}.png"), JUNE],
        );
    }
    world.exec("INSERT INTO tracked_accounts(account_id, is_self, added_at) VALUES (?, 1, ?)", params![ME, JUNE]);
    world.exec(
        "INSERT INTO user_accounts(user_id, account_id, is_self, added_at) VALUES (1, ?, 1, ?)",
        params![ME, JUNE],
    );
    world.exec(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team, average_badge_team0,
                             average_badge_team1, raw_json, ingested_at)
         VALUES (?, ?, 1800, '1', 0, 50, 52, ?, ?)",
        params![MATCH_ID, JUNE, meta().to_string(), JUNE],
    );
    world.exec(
        "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, won) VALUES (?, 1, ?, ?, 0, 1)",
        params![MATCH_ID, ME, H_ME],
    );
    for (item, bought, sold) in [(IT_A, 600, 0), (IT_B, 200, 1500)] {
        world.exec(
            "INSERT INTO match_item_purchases(match_id, player_slot, account_id, item_id, purchase_time_s, sold_time_s)
             VALUES (?, 1, ?, ?, ?, ?)",
            params![MATCH_ID, ME, item, bought, sold],
        );
    }
    world
}

/// The default user's view, from `account_id`'s side (their own account for None).
fn detail(world: &World, account_id: Option<i64>) -> Value {
    world::json(match_detail(&world.ctx(), MATCH_ID, account_id, Some(1)).unwrap().expect("the match is stored"))
}

fn find<'a>(rows: &'a Value, key: &str, value: i64) -> &'a Value {
    rows.as_array().unwrap().iter().find(|row| row[key] == value).unwrap()
}

#[test]
fn players_get_names_and_you_are_marked() {
    let detail = detail(&detail_world(), None);
    assert_eq!(detail["account_id"], ME);
    assert_eq!(detail["game_mode"], "1");
    let me = find(&detail["players"], "account_id", ME);
    assert_eq!(json!([me["hero_name"], me["image_url"]]), json!(["Wraith", "http://img/7.png"]));
    let you: Vec<bool> = detail["players"].as_array().unwrap().iter().map(|p| p["is_you"].as_bool().unwrap()).collect();
    assert_eq!(you, [true, false, false, false]);
}

#[test]
fn a_compressed_archive_reads_the_same_as_plain_text() {
    let world = detail_world();
    let plain = detail(&world, None);
    world.exec("UPDATE matches SET raw_json = ?", [rawstore::dump(&meta().to_string())]);
    assert_eq!(detail(&world, None), plain);
    assert_eq!(plain["players"].as_array().unwrap().len(), 4);
}

#[test]
fn your_purchases_are_in_the_order_you_bought_them() {
    assert_eq!(
        detail(&detail_world(), None)["purchases"],
        json!([
            { "item_id": IT_B, "purchase_time_s": 200, "sold_time_s": 1500, "item_name": "Extra Health",
              "item_image_url": "http://img/i101.png" },
            { "item_id": IT_A, "purchase_time_s": 600, "sold_time_s": 0, "item_name": "Headshot Booster",
              "item_image_url": "http://img/i100.png" },
        ])
    );
}

#[test]
fn your_ability_points_are_in_order_and_an_unknown_ability_shows_its_id() {
    let world = detail_world();
    for (id, name, kind) in [(8001, "Splatter", "signature"), (8002, "Card Trick", "ultimate")] {
        world.exec(
            "INSERT INTO abilities(ability_id, name, ability_type, image_url, fetched_at) VALUES (?, ?, ?, ?, ?)",
            params![id, name, kind, format!("http://img/a{id}.png"), JUNE],
        );
    }
    for (id, point, at) in [(8001, 1, 10), (8002, 2, 60), (8001, 3, 120), (8003, 4, 240)] {
        world.exec(
            "INSERT INTO ability_events(match_id, player_slot, account_id, hero_id, ability_id, point_number, game_time_s)
             VALUES (?, 1, ?, ?, ?, ?, ?)",
            params![MATCH_ID, ME, H_ME, id, point, at],
        );
    }
    let abilities = &detail(&world, None)["abilities"];
    let points: Vec<i64> = abilities.as_array().unwrap().iter().map(|a| a["point_number"].as_i64().unwrap()).collect();
    assert_eq!(points, [1, 2, 3, 4]);
    assert_eq!(
        abilities[0],
        json!({ "ability_id": 8001, "point_number": 1, "game_time_s": 10, "ability_name": "Splatter",
                "ability_type": "signature", "image_url": "http://img/a8001.png" })
    );
    assert_eq!(json!([abilities[3]["ability_name"], abilities[3]["image_url"]]), json!(["8003", null]));
}

#[test]
fn your_kills_and_deaths_are_marked() {
    let deaths = &detail(&detail_world(), None)["deaths"];
    let you = |at: i64| {
        let death = find(deaths, "game_time_s", at);
        json!([death["killer_is_you"], death["victim_is_you"]])
    };
    assert_eq!(you(420), json!([false, true]));
    assert_eq!(you(900), json!([true, false]));
}

#[test]
fn the_view_can_be_from_another_players_side() {
    let detail = detail(&detail_world(), Some(ALLY));
    assert_eq!(detail["account_id"], ALLY);
    assert_eq!(find(&detail["players"], "account_id", ALLY)["is_you"], true);
    assert_eq!(json!([detail["purchases"], detail["abilities"]]), json!([[], []]));
}

/// A visitor with no account is nobody in the match, also where the killer is unknown.
#[test]
fn an_anonymous_visitor_is_nobody() {
    let world = detail_world();
    let detail = world::json(match_detail(&world.ctx(), MATCH_ID, None, None).unwrap().unwrap());
    assert_eq!(detail["account_id"], Value::Null);
    assert!(detail["players"].as_array().unwrap().iter().all(|p| p["is_you"] == false));
    for death in detail["deaths"].as_array().unwrap() {
        assert_eq!(json!([death["killer_is_you"], death["victim_is_you"]]), json!([false, false]));
    }
    assert_eq!(detail["trades"], json!([]));
}

#[test]
fn trades_count_kills_both_ways_against_each_enemy() {
    let world = detail_world();
    for (killer, victim) in [(1, 3), (1, 3), (3, 1), (4, 2)] {
        world.exec(
            "INSERT INTO kill_events(match_id, killer_slot, victim_slot) VALUES (?, ?, ?)",
            params![MATCH_ID, killer, victim],
        );
    }
    let trades = detail(&world, None)["trades"].clone();
    assert_eq!(
        trades[0],
        json!({ "player_slot": 3, "account_id": ENEMY1, "display_name": "333", "hero_id": H_ENEMY1,
                "hero_name": "Bebop", "image_url": "http://img/15.png", "team": 1,
                "kills_by_them_on_you": 1, "kills_by_you_on_them": 2 })
    );
    assert_eq!(json!([trades[1]["player_slot"], trades[1]["kills_by_them_on_you"]]), json!([4, 0]));
    assert_eq!(trades.as_array().unwrap().len(), 2);
}

#[test]
fn a_match_we_do_not_have_is_none() {
    let world = detail_world();
    assert!(match_detail(&world.ctx(), 123_456, None, Some(1)).unwrap().is_none());
}

#[test]
fn the_endpoint_returns_the_detail_or_404() {
    let server = Server::new(detail_world());
    let body = server.client().get(&format!("/api/matches/{MATCH_ID}")).ok();
    let len = |key: &str| body[key].as_array().unwrap().len();
    assert_eq!((len("players"), len("deaths"), len("purchases")), (4, 4, 2));

    let missing = server.client().get("/api/matches/123456");
    assert_eq!((missing.status, missing.detail()), (404, "Match not found".to_string()));
}
