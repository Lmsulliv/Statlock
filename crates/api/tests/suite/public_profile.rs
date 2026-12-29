//! GET /api/players/{id}/profile: the public header of /player/{id}. It uses no viewer's
//! private labels, never writes, and an unknown account is a 200 without data.

use rusqlite::params;
use serde_json::{Value, json};

use crate::http::Server;
use crate::world::{ENEMY, ME};

const UNTRACKED: i64 = 777_777;

fn profile(server: &Server, account_id: i64) -> Value {
    server.client().get(&format!("/api/players/{account_id}/profile")).ok()
}

fn add_rank(server: &Server, match_id: i64, badge: i64, at: &str) {
    server.world.exec(
        "INSERT INTO account_rank_history(account_id, match_id, badge, recorded_at) VALUES (?, ?, ?, ?)",
        params![ME, match_id, badge, at],
    );
}

#[test]
fn the_name_falls_back_to_the_bare_id() {
    let body = profile(&Server::local(), ME);
    assert_eq!(body["account_id"], ME);
    assert_eq!(body["display_name"], ME.to_string());
    assert_eq!(body["has_data"], true);
}

#[test]
fn a_persona_beats_the_bare_id() {
    let server = Server::local();
    server.world.exec(
        "INSERT INTO steam_personas(account_id, persona_name, fetched_at) VALUES (?, 'CoolName', '2026-06-15')",
        [ME],
    );
    assert_eq!(profile(&server, ME)["display_name"], "CoolName");
}

#[test]
fn private_labels_never_show() {
    let server = Server::local();
    server
        .world
        .exec("INSERT INTO account_labels(user_id, account_id, display_name) VALUES (1, ?, 'SecretNickname')", [ME]);
    assert_eq!(profile(&server, ME)["display_name"], ME.to_string());
}

#[test]
fn the_current_rank_is_the_latest_one() {
    let server = Server::local();
    add_rank(&server, 900, 40, "2026-06-01T00:00:00+00:00");
    add_rank(&server, 901, 52, "2026-06-10T00:00:00+00:00");
    let rank = &profile(&server, ME)["current_rank"];
    assert_eq!(
        json!([rank["badge"], rank["tier"], rank["subtier"], rank["name"], rank["season"]]),
        json!([52, 5, 2, "Ritualist", "legacy"])
    );
}

#[test]
fn a_rank_without_rank_names_still_answers() {
    let server = Server::local();
    server.world.exec("DELETE FROM ranks", []);
    add_rank(&server, 902, 33, "2026-06-10T00:00:00+00:00");
    let rank = &profile(&server, ME)["current_rank"];
    assert_eq!(json!([rank["tier"], rank["subtier"], rank["name"]]), json!([3, 3, null]));
}

#[test]
fn a_co_player_has_data() {
    assert_eq!(profile(&Server::local(), ENEMY)["has_data"], true);
}

#[test]
fn an_unknown_account_is_200_without_data() {
    let body = profile(&Server::local(), UNTRACKED);
    assert_eq!(body["has_data"], false);
    assert_eq!(body["display_name"], UNTRACKED.to_string());
    assert_eq!(body["current_rank"], Value::Null);
}

#[test]
fn a_profile_view_files_no_discovery_request() {
    let server = Server::local();
    server
        .world
        .exec("INSERT INTO sync_state(account_id, last_synced_at) VALUES (?, '2026-01-01T00:00:00+00:00')", [ME]);
    profile(&server, ME);
    assert_eq!(server.world.db.count("SELECT COUNT(*) FROM discovery_requests"), 0);
}
