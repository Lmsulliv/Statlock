//! The names a user gives accounts are private: another user and a visitor who isn't
//! logged in see the persona or the bare id. Covers both reads that name other players.

use rusqlite::params;
use serde_json::{Value, json};

use crate::http::{Client, Server};
use crate::world::{ENEMY, JUNE, ME};

const LABEL: &str = "SmurfAlt";
/// Two Steam accounts, so two users.
const LABELLER: i64 = 555;
const OTHER: i64 = 556;
const MATCH_ID: i64 = 99_001;

/// What the labeller, another user and a visitor get from `path` for the enemy they all
/// see in `lists`, after the labeller has named them.
fn names_seen(server: &Server, path: &str, lists: &[&str]) -> [Value; 3] {
    let mut labeller = server.signed_in(LABELLER);
    let labelled = labeller.put(&format!("/api/accounts/{ENEMY}/name"), json!({ "display_name": LABEL }));
    assert_eq!(labelled.status, 200, "{}", labelled.body);
    let name = |mut client: Client| {
        let body = client.get(path).ok();
        let mut rows = lists.iter().flat_map(|list| body[*list].as_array().unwrap());
        rows.find(|row| row["account_id"] == ENEMY).expect("the enemy is listed")["display_name"].clone()
    };
    [name(labeller), name(server.signed_in(OTHER)), name(server.client())]
}

#[test]
fn a_label_shows_only_to_its_user_among_recurring_players() {
    let server = Server::with_login();
    let path = format!("/api/recurring-players?account_id={ME}");
    assert_eq!(names_seen(&server, &path, &["opponents", "teammates"]), [LABEL, "900000", "900000"]);
}

#[test]
fn a_label_shows_only_to_its_user_in_match_detail() {
    let server = Server::with_login();
    let raw = json!({ "match_info": { "winning_team": 0, "players": [
        { "player_slot": 1, "account_id": ME, "hero_id": 7, "team": 0 },
        { "player_slot": 2, "account_id": ENEMY, "hero_id": 17, "team": 1 },
    ] } });
    server.world.exec(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team, era_id,
                             average_badge_team0, average_badge_team1, raw_json, ingested_at)
         VALUES (?, ?, 1800, '1', 0, 2, 50, 50, ?, ?)",
        params![MATCH_ID, JUNE, raw.to_string(), JUNE],
    );
    let path = format!("/api/matches/{MATCH_ID}");
    assert_eq!(names_seen(&server, &path, &["players"]), [LABEL, "900000", "900000"]);
}

/// The tracking list is shared, so the name the first user typed must not reach the next
/// one who adds the same account.
#[test]
fn a_name_given_while_adding_an_account_shows_only_to_its_user() {
    let server = Server::with_login();
    let add = |mut client: Client, body: Value| client.post("/api/accounts", body).json()["display_name"].clone();
    let named = json!({ "account_id": 4242, "display_name": LABEL });
    assert_eq!(add(server.signed_in(LABELLER), named), LABEL);
    assert_eq!(add(server.signed_in(OTHER), json!({ "account_id": 4242 })), "4242");
    assert_eq!(server.world.db.count("SELECT COUNT(*) FROM tracked_accounts WHERE display_name IS NOT NULL"), 0);
}
