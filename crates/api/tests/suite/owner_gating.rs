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
    let matches = server.world.db.count("SELECT COUNT(*) FROM matches");
    assert_eq!(body, json!({ "ok": true, "era_id": 3, "rebinned": matches }));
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

#[test]
fn confirming_is_403_when_writes_were_never_enabled() {
    let mut world = World::seeded();
    world.config.open_writes = false;
    assert_eq!(Server::new(world).client().post("/api/eras/candidates/1/confirm", Value::Null).status, 403);
}
