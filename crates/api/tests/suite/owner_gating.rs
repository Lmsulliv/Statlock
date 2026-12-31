//! Era management changes data every user sees, so it goes through the write gate.
//! Reading eras never does.

use serde_json::{Value, json};

use crate::http::Server;
use crate::world::World;

fn add_candidate(server: &Server) -> i64 {
    server.world.exec(
        "INSERT INTO era_candidates(post_url, post_title, posted_at, change_lines, score, status)
         VALUES ('http://x/1', 'Urn rework', '2026-06-04T00:00:00+00:00', 14, 14, 'pending')",
        [],
    );
    server.world.db.last_insert_rowid()
}

#[test]
fn confirming_a_candidate_starts_an_era_and_rebins_matches() {
    let server = Server::local();
    let id = add_candidate(&server);
    let body = server.client().post(&format!("/api/eras/candidates/{id}/confirm"), Value::Null).ok();
    // Only the matches that moved are written and counted.
    let moved = server.world.db.count("SELECT COUNT(*) FROM matches WHERE era_id = 3");
    assert_eq!(body, json!({ "ok": true, "era_id": 3, "rebinned": moved }));
    assert!(moved < server.world.db.count("SELECT COUNT(*) FROM matches"));
    // The June games now belong to the new era, which begins before them.
    assert_eq!(server.world.db.count("SELECT COUNT(*) FROM matches WHERE era_id = 2"), 0);
    assert_eq!(server.world.db.count("SELECT COUNT(*) FROM matches WHERE era_id = 1"), 2);
    assert_eq!(server.world.db.count("SELECT COUNT(*) FROM era_candidates WHERE status = 'confirmed'"), 1);
}

#[test]
fn dismissing_a_candidate_takes_it_off_the_list() {
    let server = Server::local();
    let id = add_candidate(&server);
    let listed = server.client().get("/api/eras").ok();
    assert_eq!(
        listed["pending_candidates"],
        json!([{ "candidate_id": id, "post_url": "http://x/1", "post_title": "Urn rework",
                 "posted_at": "2026-06-04T00:00:00+00:00", "change_lines": 14, "score": 14.0, "status": "pending" }])
    );
    let body = server.client().post(&format!("/api/eras/candidates/{id}/dismiss"), Value::Null).ok();
    assert_eq!(body, json!({ "ok": true }));
    assert_eq!(server.client().get("/api/eras").ok()["pending_candidates"], json!([]));
}

/// A second click, or two admins at once, must not undo or repeat the first decision.
#[test]
fn a_candidate_is_decided_once() {
    for (first, second) in [("confirm", "dismiss"), ("dismiss", "confirm"), ("confirm", "confirm")] {
        let server = Server::local();
        let id = add_candidate(&server);
        server.client().post(&format!("/api/eras/candidates/{id}/{first}"), Value::Null).ok();
        let eras = server.world.db.count("SELECT COUNT(*) FROM patch_eras");
        let reply = server.client().post(&format!("/api/eras/candidates/{id}/{second}"), Value::Null);
        assert_eq!((reply.status, reply.detail()), (409, format!("This candidate was already {first}ed.")));
        assert_eq!(server.world.db.count("SELECT COUNT(*) FROM patch_eras"), eras);
    }
}

#[test]
fn an_unknown_candidate_is_404() {
    for action in ["confirm", "dismiss"] {
        let reply = Server::local().client().post(&format!("/api/eras/candidates/999999/{action}"), Value::Null);
        assert_eq!((reply.status, reply.detail()), (404, "candidate not found".to_string()));
    }
}

#[test]
fn reading_eras_is_open() {
    let mut world = World::seeded();
    world.config.open_writes = false;
    let body = Server::new(world).client().get("/api/eras").ok();
    assert_eq!(body["eras"].as_array().unwrap().len(), 2);
    assert!(body.get("message").is_none());
}

#[test]
fn confirming_needs_a_login_when_login_is_on() {
    assert_eq!(Server::with_login().client().post("/api/eras/candidates/1/confirm", Value::Null).status, 401);
}

/// Eras are shared by everyone, so with login on only the admin decides about them.
#[test]
fn only_the_admin_may_change_eras() {
    const ADMIN: i64 = 777;
    for (admin, viewer, allowed) in [(Some(ADMIN), ADMIN, true), (Some(ADMIN), 555, false), (None, 555, false)] {
        for action in ["confirm", "dismiss"] {
            let mut world = World::seeded();
            world.config.admin_account_id = admin;
            let server = Server::with_login_on(world);
            let id = add_candidate(&server);
            let mut client = server.signed_in(viewer);
            // Having added the admin's account to one's own list proves nothing.
            client.post("/api/accounts", json!({ "account_id": ADMIN }));
            assert_eq!(client.get("/api/auth/me").ok()["is_admin"], allowed);
            let reply = client.post(&format!("/api/eras/candidates/{id}/{action}"), Value::Null);
            assert_eq!(reply.status, if allowed { 200 } else { 403 }, "{}", reply.body);
            let pending = server.world.db.count("SELECT COUNT(*) FROM era_candidates WHERE status = 'pending'");
            assert_eq!(pending, i64::from(!allowed));
        }
    }
}

#[test]
fn with_login_off_whoever_may_write_is_the_admin() {
    for open_writes in [true, false] {
        let mut world = World::seeded();
        world.config.open_writes = open_writes;
        assert_eq!(Server::new(world).client().get("/api/auth/me").ok()["is_admin"], open_writes);
    }
    assert_eq!(Server::with_login().client().get("/api/auth/me").ok()["is_admin"], false);
}

#[test]
fn confirming_is_403_when_writes_were_never_enabled() {
    let mut world = World::seeded();
    world.config.open_writes = false;
    assert_eq!(Server::new(world).client().post("/api/eras/candidates/1/confirm", Value::Null).status, 403);
}
