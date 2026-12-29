//! The owner's Refresh, POST /api/accounts/{id}/refresh. It files a discovery request for
//! the worker and never calls the external API itself. Scenarios 17-21 of
//! docs/presentation-spec.md.

use api::service::accounts::{REFRESH_COOLDOWN_S, request_refresh};
use api::{Ctx, Error};
use chrono::TimeDelta;
use rusqlite::params;
use serde_json::Value;
use tracker::time::to_iso;

use crate::http::{Client, Reply, Server};
use crate::world::{ENEMY, ME, World, json};

const OWNER: i64 = 555;
const NEVER_SYNCED: i64 = 4_242;

fn synced(server: &Server, account_id: i64, ago: TimeDelta) {
    server.world.exec(
        "INSERT OR REPLACE INTO sync_state(account_id, last_match_id, last_synced_at) VALUES (?, 1, ?)",
        params![account_id, to_iso(server.world.now - ago)],
    );
}

fn requests(server: &Server, account_id: i64) -> i64 {
    server.world.db.count(&format!("SELECT COUNT(*) FROM discovery_requests WHERE account_id = {account_id}"))
}

fn stamp(server: &Server, account_id: i64) -> Option<String> {
    server
        .world
        .db
        .query_row("SELECT MAX(refresh_requested_at) FROM sync_state WHERE account_id = ?", [account_id], |r| r.get(0))
        .unwrap()
}

fn refresh(client: &mut Client, account_id: i64) -> Reply {
    client.post(&format!("/api/accounts/{account_id}/refresh"), Value::Null)
}

fn coverage(server: &Server, account_id: i64) -> Value {
    server.client().get(&format!("/api/players/{account_id}/coverage")).ok()
}

/// Opening the Overview, which files the automatic request for a stale account.
fn open_overview(server: &Server) {
    server.client().get(&format!("/api/overview?account_id={ME}")).ok();
}

fn assert_nothing_filed(server: &Server, account_id: i64) {
    assert_eq!(requests(server, account_id), 0);
    assert_eq!(stamp(server, account_id), None);
}

#[test]
fn coverage_carries_the_last_sync_and_writes_nothing() {
    let server = Server::local();
    synced(&server, ME, TimeDelta::hours(2));
    let body = coverage(&server, ME);
    assert_eq!(body["last_synced_at"], "2026-12-28T10:00:00+00:00");
    assert_eq!(body["discovery_requested"], false);
    assert_eq!(requests(&server, ME), 0);
}

#[test]
fn coverage_reports_a_waiting_request() {
    let server = Server::local();
    synced(&server, ME, TimeDelta::hours(2));
    open_overview(&server);
    assert_eq!(coverage(&server, ME)["discovery_requested"], true);
}

/// The progress poll also asks for a check of a stale account, like opening the Overview.
#[test]
fn polling_progress_files_a_request_only_for_a_stale_account() {
    for (synced_ago, expected) in [(Some(TimeDelta::hours(2)), 1), (Some(TimeDelta::zero()), 0), (None, 0)] {
        let server = Server::local();
        match synced_ago {
            Some(ago) => synced(&server, ME, ago),
            None => server.world.exec("INSERT INTO sync_state(account_id) VALUES (?)", [ME]),
        }
        server.client().get(&format!("/api/accounts/{ME}/progress")).ok();
        assert_eq!(requests(&server, ME), expected, "{synced_ago:?}");
    }
}

#[test]
fn an_owners_refresh_files_one_request() {
    let server = Server::local();
    synced(&server, ME, TimeDelta::hours(2));
    let reply = refresh(&mut server.client(), ME);
    assert_eq!(reply.status, 202);
    assert_eq!(
        reply.json(),
        serde_json::json!({ "account_id": ME, "status": "queued", "requested_at": "2026-12-28T12:00:00+00:00" })
    );
    assert_eq!(requests(&server, ME), 1);
    assert_eq!(stamp(&server, ME).as_deref(), Some("2026-12-28T12:00:00+00:00"));
}

/// Synced 15 minutes ago: too recent for the automatic nudge, old enough for a press.
#[test]
fn a_refresh_ignores_the_automatic_30_minute_floor() {
    let server = Server::local();
    synced(&server, ME, TimeDelta::minutes(15));
    open_overview(&server);
    assert_eq!(requests(&server, ME), 0);
    assert_eq!(refresh(&mut server.client(), ME).status, 202);
    assert_eq!(requests(&server, ME), 1);
}

#[test]
fn a_second_press_inside_the_cooldown_files_nothing_and_says_why() {
    let server = Server::local();
    synced(&server, ME, TimeDelta::hours(2));
    assert_eq!(refresh(&mut server.client(), ME).status, 202);
    let first_stamp = stamp(&server, ME);

    let second = refresh(&mut server.client(), ME);
    assert_eq!(second.status, 429);
    assert_eq!(second.header("retry-after"), Some("600"));
    assert_eq!(second.detail(), "Refresh already requested just now. You can refresh again in 10 minutes.");
    assert_eq!(requests(&server, ME), 1);
    assert_eq!(stamp(&server, ME), first_stamp);
}

#[test]
fn a_press_soon_after_a_completed_sync_is_refused() {
    let server = Server::local();
    synced(&server, ME, TimeDelta::minutes(2));
    let reply = refresh(&mut server.client(), ME);
    assert_eq!(reply.status, 429);
    assert_eq!(reply.detail(), "This account was checked 2 minutes ago. You can refresh again in 8 minutes.");
    assert_nothing_filed(&server, ME);
}

/// The worker deletes the request after its visit, and a FAILED visit doesn't move
/// last_synced_at, so only the stored press holds the cooldown.
#[test]
fn a_press_after_a_failed_visit_is_still_cooling_down() {
    let server = Server::local();
    synced(&server, ME, TimeDelta::hours(2));
    assert_eq!(refresh(&mut server.client(), ME).status, 202);
    server.world.exec("DELETE FROM discovery_requests", []);
    assert_eq!(refresh(&mut server.client(), ME).status, 429);
    assert_eq!(requests(&server, ME), 0);
}

#[test]
fn the_cooldown_ends_after_ten_minutes() {
    let world = World::seeded();
    world.exec(
        "INSERT INTO sync_state(account_id, last_synced_at) VALUES (?, ?)",
        params![ME, to_iso(world.now - TimeDelta::hours(2))],
    );
    let press = |seconds: i64| {
        let ctx = Ctx { now: world.now + TimeDelta::seconds(seconds), ..world.ctx() };
        request_refresh(&ctx, ME, 1)
    };
    assert_eq!(json(press(0).unwrap())["status"], "queued");
    world.exec("DELETE FROM discovery_requests", []);

    let refused = press(REFRESH_COOLDOWN_S - 1).unwrap_err();
    assert!(matches!(refused, Error::Cooldown { retry_after_s: 1, .. }), "{refused:?}");

    assert_eq!(json(press(REFRESH_COOLDOWN_S + 1).unwrap())["status"], "queued");
    assert_eq!(world.db.count("SELECT COUNT(*) FROM discovery_requests"), 1);
}

#[test]
fn a_press_with_a_request_already_waiting_files_nothing_new() {
    let server = Server::local();
    synced(&server, ME, TimeDelta::hours(2));
    open_overview(&server);
    let reply = refresh(&mut server.client(), ME);
    assert_eq!(reply.status, 202);
    assert_eq!(reply.json(), serde_json::json!({ "account_id": ME, "status": "already_queued", "requested_at": null }));
    assert_eq!(requests(&server, ME), 1);
    assert_eq!(stamp(&server, ME), None);
}

#[test]
fn an_anonymous_press_is_401() {
    let server = Server::with_login();
    synced(&server, ME, TimeDelta::hours(2));
    assert_eq!(refresh(&mut server.client(), ME).status, 401);
    assert_nothing_filed(&server, ME);
}

#[test]
fn a_signed_in_non_owners_press_is_403() {
    let server = Server::with_login();
    synced(&server, ME, TimeDelta::hours(2));
    assert_eq!(refresh(&mut server.signed_in(OWNER), ME).status, 403);
    assert_nothing_filed(&server, ME);
}

#[test]
fn a_signed_in_owner_can_refresh() {
    let server = Server::with_login();
    let mut client = server.signed_in(OWNER);
    synced(&server, OWNER, TimeDelta::hours(2));
    assert_eq!(refresh(&mut client, OWNER).status, 202);
    assert_eq!(requests(&server, OWNER), 1);
}

#[test]
fn an_untracked_account_cannot_be_refreshed() {
    let server = Server::local();
    assert_eq!(refresh(&mut server.client(), ENEMY).status, 403);
    assert_eq!(requests(&server, ENEMY), 0);
}

#[test]
fn a_press_is_403_when_writes_were_never_enabled() {
    let mut world = World::seeded();
    world.config.open_writes = false;
    let server = Server::new(world);
    synced(&server, ME, TimeDelta::hours(2));
    assert_eq!(refresh(&mut server.client(), ME).status, 403);
    assert_eq!(requests(&server, ME), 0);
}

#[test]
fn a_never_synced_account_has_no_time_and_refuses_a_refresh() {
    let server = Server::local();
    let now = to_iso(server.world.now);
    server.world.exec(
        "INSERT INTO tracked_accounts(account_id, is_self, added_at) VALUES (?, 0, ?)",
        params![NEVER_SYNCED, now],
    );
    server.world.exec("INSERT INTO sync_state(account_id) VALUES (?)", [NEVER_SYNCED]);
    server.world.exec(
        "INSERT INTO user_accounts(user_id, account_id, is_self, added_at) VALUES (1, ?, 0, ?)",
        params![NEVER_SYNCED, now],
    );
    let body = coverage(&server, NEVER_SYNCED);
    assert_eq!(body["tracked"], true);
    assert_eq!(body["last_synced_at"], Value::Null);
    assert_eq!(body["discovery_requested"], false);

    assert_eq!(refresh(&mut server.client(), NEVER_SYNCED).status, 409);
    assert_nothing_filed(&server, NEVER_SYNCED);
}

#[test]
fn an_untracked_account_has_no_sync_time() {
    let body = coverage(&Server::local(), ENEMY);
    assert_eq!(body["tracked"], false);
    assert_eq!(body["last_synced_at"], Value::Null);
    assert_eq!(body["discovery_requested"], false);
}
