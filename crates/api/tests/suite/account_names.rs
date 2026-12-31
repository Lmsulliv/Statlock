//! Manual account labels: the viewer's own label beats the Steam persona, which beats
//! the bare id, and nobody sees another user's labels.

use std::collections::HashMap;

use api::queries::resolve_names;
use rusqlite::{OptionalExtension, params};
use serde_json::json;

use crate::http::Server;
use crate::world::World;

const REF: &str = "2026-06-20T00:00:00+00:00";

fn label(world: &World, account_id: i64, name: &str, user_id: i64) {
    world.exec(
        "INSERT INTO account_labels(user_id, account_id, display_name, updated_at) VALUES (?, ?, ?, ?)",
        params![user_id, account_id, name, REF],
    );
}

fn persona(world: &World, account_id: i64, name: Option<&str>) {
    world.exec(
        "INSERT INTO steam_personas(account_id, persona_name, avatar_url, fetched_at) VALUES (?, ?, NULL, ?)",
        params![account_id, name, REF],
    );
}

fn stored_label(world: &World, account_id: i64) -> Option<String> {
    world
        .db
        .query_row("SELECT display_name FROM account_labels WHERE user_id = 1 AND account_id = ?", [account_id], |r| {
            r.get(0)
        })
        .optional()
        .unwrap()
}

fn names(world: &World, ids: &[i64], user_id: i64) -> HashMap<i64, String> {
    resolve_names(&world.db, ids, Some(user_id)).unwrap()
}

fn expected(pairs: &[(i64, &str)]) -> HashMap<i64, String> {
    pairs.iter().map(|(id, name)| (*id, name.to_string())).collect()
}

#[test]
fn a_label_beats_a_persona_beats_the_id() {
    let world = World::empty();
    label(&world, 10, "LabelTen", 1);
    persona(&world, 10, Some("PersonaTen"));
    persona(&world, 20, Some("PersonaTwenty"));
    assert_eq!(names(&world, &[10, 20, 30], 1), expected(&[(10, "LabelTen"), (20, "PersonaTwenty"), (30, "30")]));
}

#[test]
fn a_persona_without_a_name_falls_through_to_the_id() {
    let world = World::empty();
    persona(&world, 40, None);
    assert_eq!(names(&world, &[40], 1), expected(&[(40, "40")]));
}

#[test]
fn labels_are_private_to_their_user() {
    let world = World::empty();
    world.exec("INSERT INTO users(user_id, created_at) VALUES (5, NULL)", []);
    label(&world, 50, "DefaultFifty", 1);
    label(&world, 50, "FiveFifty", 5);
    label(&world, 60, "DefaultSixty", 1);
    assert_eq!(names(&world, &[50], 5)[&50], "FiveFifty");
    assert_eq!(names(&world, &[50], 1)[&50], "DefaultFifty");
    assert_eq!(names(&world, &[60], 5)[&60], "60");
}

#[test]
fn repeated_ids_resolve_once_and_every_id_is_covered() {
    let world = World::empty();
    label(&world, 10, "Ten", 1);
    assert_eq!(names(&world, &[10, 10, 99], 1), expected(&[(10, "Ten"), (99, "99")]));
}

#[test]
fn naming_needs_a_login_when_login_is_on() {
    let server = Server::with_login();
    assert_eq!(server.client().put("/api/accounts/1/name", json!({ "display_name": "x" })).status, 401);
    assert_eq!(server.client().delete("/api/accounts/1/name").status, 401);
}

#[test]
fn putting_a_name_sets_the_label_and_returns_it() {
    let server = Server::local();
    let reply = server.client().put("/api/accounts/1/name", json!({ "display_name": "  Main " }));
    assert_eq!(reply.ok(), json!({ "account_id": 1, "display_name": "Main" }));
    assert_eq!(stored_label(&server.world, 1).as_deref(), Some("Main"));
}

#[test]
fn putting_a_name_again_replaces_it() {
    let server = Server::local();
    server.client().put("/api/accounts/1/name", json!({ "display_name": "First" }));
    let reply = server.client().put("/api/accounts/1/name", json!({ "display_name": "Second" }));
    assert_eq!(reply.ok()["display_name"], "Second");
    assert_eq!(server.world.db.count("SELECT COUNT(*) FROM account_labels WHERE user_id = 1 AND account_id = 1"), 1);
}

#[test]
fn deleting_a_name_goes_back_to_the_persona() {
    let server = Server::local();
    server.client().put("/api/accounts/1/name", json!({ "display_name": "Main" }));
    persona(&server.world, 1, Some("SteamName"));
    let reply = server.client().delete("/api/accounts/1/name");
    assert_eq!(reply.ok(), json!({ "account_id": 1, "display_name": "SteamName" }));
    assert_eq!(stored_label(&server.world, 1), None);
}

#[test]
fn deleting_a_name_that_was_never_set_is_fine() {
    let reply = Server::local().client().delete("/api/accounts/999/name");
    assert_eq!(reply.ok(), json!({ "account_id": 999, "display_name": "999" }));
}

#[test]
fn an_untracked_account_can_be_named() {
    let server = Server::local();
    assert_eq!(server.client().put("/api/accounts/900000/name", json!({ "display_name": "Rival" })).status, 200);
    assert_eq!(stored_label(&server.world, 900_000).as_deref(), Some("Rival"));
}

#[test]
fn a_blank_name_is_400() {
    assert_eq!(Server::local().client().put("/api/accounts/1/name", json!({ "display_name": "   " })).status, 400);
}

#[test]
fn the_account_switcher_shows_resolved_names() {
    let server = Server::local();
    persona(&server.world, 1, Some("SteamSelf"));
    let body = server.client().get("/api/accounts").ok();
    assert_eq!(body, json!([{ "account_id": 1, "display_name": "SteamSelf", "is_self": true }]));
}

#[test]
fn a_name_has_at_most_64_characters() {
    let server = Server::local();
    let mut client = server.client();
    for (name, status) in [("é".repeat(64), 200), ("é".repeat(65), 400)] {
        assert_eq!(client.put("/api/accounts/1/name", json!({ "display_name": name })).status, status);
    }
    let added = client.post("/api/accounts", json!({ "account_id": 77, "display_name": "x".repeat(65) }));
    assert_eq!(added.status, 400);
    assert_eq!(server.world.db.count("SELECT COUNT(*) FROM tracked_accounts WHERE account_id = 77"), 0);
}

#[test]
fn a_user_has_a_limited_number_of_names() {
    let server = Server::local();
    server.world.exec(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1000)
         INSERT INTO account_labels(user_id, account_id, display_name) SELECT 1, 5000 + i, 'x' FROM n",
        [],
    );
    let mut client = server.client();
    let name = json!({ "display_name": "Rival" });
    assert_eq!(client.put("/api/accounts/4000/name", name.clone()).status, 409);
    assert_eq!(client.put("/api/accounts/5001/name", name.clone()).status, 200);
    client.delete("/api/accounts/5002/name").ok();
    assert_eq!(client.put("/api/accounts/4000/name", name).status, 200);
}
