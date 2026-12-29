//! The account importer, POST /api/accounts. It only records the account; the worker
//! fetches its matches later.

use rusqlite::{OptionalExtension, params};
use serde_json::json;

use crate::http::Server;
use crate::world::{JUNE, ME};

const ACCOUNT_ID: i64 = 891_231_519;
const STEAMID64: &str = "76561198851497247";

fn tracked(server: &Server) -> Option<(Option<String>, bool)> {
    server
        .world
        .db
        .query_row("SELECT display_name, is_self FROM tracked_accounts WHERE account_id = ?", [ACCOUNT_ID], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()
        .unwrap()
}

#[test]
fn adding_needs_a_login_when_login_is_on() {
    let server = Server::with_login();
    assert_eq!(server.client().post("/api/accounts", json!({ "account_id": ACCOUNT_ID })).status, 401);
    assert_eq!(tracked(&server), None);
}

#[test]
fn adding_enqueues_and_returns_202_without_ingesting() {
    let server = Server::local();
    let queued = server.world.db.count("SELECT COUNT(*) FROM fetch_queue");

    let reply = server.client().post("/api/accounts", json!({ "account_id": ACCOUNT_ID, "display_name": "smurf" }));

    assert_eq!(reply.status, 202);
    assert_eq!(reply.json(), json!({ "account_id": ACCOUNT_ID, "display_name": "smurf", "is_self": false }));
    // These two rows are the enqueue: the worker's discovery loop reads them.
    assert_eq!(tracked(&server), Some((Some("smurf".into()), false)));
    assert_eq!(server.world.db.count("SELECT COUNT(*) FROM sync_state WHERE account_id = 891231519"), 1);
    assert_eq!(server.world.db.count("SELECT COUNT(*) FROM fetch_queue"), queued);
}

#[test]
fn a_steamid64_and_a_profile_url_become_the_account_id() {
    let as_number: i64 = STEAMID64.parse().unwrap();
    for identifier in
        [json!(STEAMID64), json!(as_number), json!(format!("https://steamcommunity.com/profiles/{STEAMID64}"))]
    {
        let server = Server::local();
        let reply = server.client().post("/api/accounts", json!({ "account_id": identifier }));
        assert_eq!(reply.status, 202, "{identifier}");
        assert_eq!(reply.json()["account_id"], ACCOUNT_ID, "{identifier}");
        assert!(tracked(&server).is_some(), "{identifier}");
    }
}

#[test]
fn an_unusable_identifier_is_400_with_a_reason() {
    let server = Server::local();
    for identifier in [json!("https://steamcommunity.com/id/somename"), json!(-5), json!(0), json!("not an id")] {
        let reply = server.client().post("/api/accounts", json!({ "account_id": identifier }));
        assert_eq!(reply.status, 400, "{identifier}");
        assert!(!reply.detail().is_empty(), "{identifier}");
    }
}

#[test]
fn adding_twice_keeps_one_row() {
    let server = Server::local();
    for _ in 0..2 {
        assert_eq!(server.client().post("/api/accounts", json!({ "account_id": ACCOUNT_ID })).status, 202);
    }
    assert_eq!(server.world.db.count("SELECT COUNT(*) FROM tracked_accounts WHERE account_id = 891231519"), 1);
}

#[test]
fn adding_with_a_name_writes_a_label() {
    let server = Server::local();
    server.client().post("/api/accounts", json!({ "account_id": ACCOUNT_ID, "display_name": "smurf" }));
    let label: String = server
        .world
        .db
        .query_row("SELECT display_name FROM account_labels WHERE user_id = 1 AND account_id = ?", [ACCOUNT_ID], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(label, "smurf");
}

/// The account switcher's list. The accounts are inserted with mine last.
#[test]
fn accounts_are_listed_with_my_own_first() {
    let server = Server::local();
    let other = 900_001;
    server.world.exec("DELETE FROM user_accounts", []);
    server
        .world
        .exec("INSERT INTO tracked_accounts(account_id, is_self, added_at) VALUES (?, 0, ?)", params![other, JUNE]);
    for (account, is_self) in [(other, 0), (ME, 1)] {
        server.world.exec(
            "INSERT INTO user_accounts(user_id, account_id, is_self, added_at) VALUES (1, ?, ?, ?)",
            params![account, is_self, JUNE],
        );
    }
    server.world.exec(
        "INSERT INTO account_labels(user_id, account_id, display_name, updated_at) VALUES (1, ?, 'Smurf', ?)",
        params![other, JUNE],
    );
    assert_eq!(
        server.client().get("/api/accounts").ok(),
        json!([
            { "account_id": ME, "display_name": "1", "is_self": true },
            { "account_id": other, "display_name": "Smurf", "is_self": false },
        ])
    );
}
