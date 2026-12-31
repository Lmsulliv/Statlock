//! The names of the fields in the responses the web app reads, kept in
//! `tests/response_keys.txt`. Other tests compare a route with its own service
//! function, so a renamed or dropped field would pass them.
//!
//! After an intended change, rewrite the file and check its diff:
//! `UPDATE_RESPONSE_KEYS=1 cargo test -p api response_keys`

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{Value, json};

use crate::http::Server;
use crate::world::{E_ERA, E_TWO, ENEMY, HERO_ME, IT_WEAK, ME, World};

/// Every key path in `value`. All elements of a list share the path `name[]`. An empty
/// list is noted as such: the fields of its elements are not checked.
fn key_paths(value: &Value, at: &str, paths: &mut BTreeSet<String>) {
    match value {
        Value::Object(fields) => {
            for (name, field) in fields {
                let path = if at.is_empty() { name.clone() } else { format!("{at}.{name}") };
                paths.insert(path.clone());
                key_paths(field, &path, paths);
            }
        }
        Value::Array(elements) => {
            if elements.is_empty() {
                paths.insert(format!("{at}[] (empty in the test data)"));
            }
            for element in elements {
                key_paths(element, &format!("{at}[]"), paths);
            }
        }
        _ => {}
    }
}

/// The seeded world, with enough added that the lists in the responses have entries.
fn world() -> World {
    let world = World::seeded();
    world.exec(
        "UPDATE match_players SET kills = 5, deaths = 4, assists = 3, net_worth = 30000, last_hits = 200,
                                  denies = 10, player_damage = 20000, obj_damage = 3000, healing = 1000,
                                  player_damage_taken = 15000",
        [],
    );
    world.exec(
        "INSERT INTO laning_stats(match_id, player_slot, net_worth, last_hits, denies, sampled_at_s)
         SELECT match_id, player_slot, 4000, 40, 3, 540 FROM match_players",
        [],
    );
    world.exec("INSERT INTO kill_events(match_id, game_time_s, victim_slot, killer_slot) SELECT match_id, 300, 1, 2 FROM matches", []);
    world.exec("INSERT INTO kill_events(match_id, game_time_s, victim_slot, killer_slot) SELECT match_id, 900, 2, 1 FROM matches", []);
    world.exec(
        "INSERT INTO account_rank_history(account_id, match_id, badge, recorded_at)
         SELECT ?, match_id, 55, start_time FROM matches",
        [ME],
    );
    world.exec(
        "INSERT INTO era_candidates(post_url, post_title, posted_at, change_lines, score) VALUES ('u', 't', 'd', 1, 1.0)",
        [],
    );
    world.exec(
        "INSERT OR REPLACE INTO ranks(rank_system, tier, name, color, fetched_at)
         VALUES ('legacy', 5, 'Ritualist', '#fff', 't'), ('seasonal', 5, 'Mystic', '#fff', 't')",
        [],
    );
    world.exec(
        r#"UPDATE items SET details_json =
           '[{"type": "active", "text": ["Text"], "stats": [{"label": "Duration", "value": "4s"}]}]'"#,
        [],
    );
    world.exec("INSERT INTO item_components(item_id, component_item_id) SELECT ?, item_id FROM items", [IT_WEAK]);
    // A teammate, so that the recurring players have one.
    world.exec(
        "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, won, kills, deaths, assists)
         SELECT match_id, 3, 222, ?, team, won, 1, 1, 1 FROM match_players WHERE player_slot = 1",
        [E_TWO],
    );
    // The roster and kill feed of a match are read from its archived metadata.
    let player = |slot: i64, account: i64, team: i64, hero: i64, killer: i64| {
        json!({
            "player_slot": slot, "account_id": account, "team": team, "hero_id": hero, "assigned_lane": 1,
            "kills": 1, "deaths": 1, "assists": 1, "net_worth": 30000,
            "death_details": [{"game_time_s": 300, "killer_player_slot": killer}],
        })
    };
    let roster = [player(1, ME, 0, HERO_ME, 2), player(2, ENEMY, 1, E_ERA, 1)];
    let metadata = json!({"match_info": {"players": roster}}).to_string();
    world.exec("UPDATE matches SET raw_json = ? WHERE match_id = 4000", [metadata]);
    for ability in [1, 2] {
        world.exec("INSERT INTO abilities(ability_id, name, fetched_at) VALUES (?, 'Ability', 't')", [ability]);
    }
    world.exec(
        "WITH RECURSIVE point(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM point WHERE n < 8)
         INSERT INTO ability_events(match_id, player_slot, account_id, hero_id, ability_id, point_number, game_time_s)
         SELECT match_id, 1, ?, ?, 1 + (n > 4), n, n * 60 FROM matches, point",
        [ME, HERO_ME],
    );
    world
}

fn requests() -> Vec<(&'static str, String)> {
    let plain = [
        "overview",
        "matchups",
        "performance",
        "laning",
        "trends",
        "death-patterns",
        "improvement",
        "tilt",
        "recurring-players",
        "hero-records",
        "heroes",
        "item-list",
        "scope-window",
        "scope-comparison",
        "ranks",
        "sync-status",
        "accounts",
        "eras",
        "auth/me",
    ];
    let mut requests: Vec<(&str, String)> = plain.iter().map(|name| (*name, format!("/api/{name}"))).collect();
    requests.extend([
        ("matchup games", format!("/api/matchups/{E_ERA}/games?hero_id={HERO_ME}")),
        ("items", format!("/api/items?hero_id={HERO_ME}")),
        ("item page", format!("/api/items/{IT_WEAK}")),
        ("item use", format!("/api/items/{IT_WEAK}/use")),
        ("popular items", format!("/api/popular-items?hero_id={HERO_ME}")),
        ("skill order", format!("/api/hero-skill-order?hero_id={HERO_ME}")),
        ("match", "/api/matches/4000".to_string()),
        ("progress", format!("/api/accounts/{ME}/progress")),
        ("profile", format!("/api/players/{ME}/profile")),
        ("coverage", format!("/api/players/{ME}/coverage")),
    ]);
    requests
}

fn current_keys() -> String {
    let server = Server::new(world());
    let mut lines = String::new();
    for (name, path) in requests() {
        let mut paths = BTreeSet::new();
        key_paths(&server.client().get(&path).ok(), "", &mut paths);
        for key in paths {
            lines.push_str(&format!("{name}: {key}\n"));
        }
    }
    lines
}

#[test]
fn response_keys_are_the_recorded_ones() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/response_keys.txt");
    let current = current_keys();
    if std::env::var_os("UPDATE_RESPONSE_KEYS").is_some() {
        std::fs::write(&file, &current).expect("write the key list");
        return;
    }
    let recorded = std::fs::read_to_string(&file).unwrap_or_default();
    let recorded: BTreeSet<&str> = recorded.lines().collect();
    let current: BTreeSet<&str> = current.lines().collect();
    let gone: Vec<&&str> = recorded.difference(&current).collect();
    let new: Vec<&&str> = current.difference(&recorded).collect();
    assert!(
        gone.is_empty() && new.is_empty(),
        "the fields of the API's responses changed\n\
         gone (the web app may still read them): {gone:#?}\n\
         new: {new:#?}\n\
         If this is intended: UPDATE_RESPONSE_KEYS=1 cargo test -p api response_keys"
    );
}
