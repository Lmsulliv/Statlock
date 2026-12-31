//! A verified owner can make their profile private. The verified owner of an account is
//! the user whose Steam login IS that account; having added it to a list proves nothing.
//! Scenarios 22-27 and 76 of docs/presentation-spec.md.

use api::app::ROUTES;
use api::{auth, meta, privacy};
use axum::http::Method;
use chrono::TimeDelta;
use rusqlite::params;
use serde_json::{Value, json};
use tracker::time::to_iso;

use crate::http::{Client, Server};
use crate::spa_meta::{SHELL, SITE, add_dist, add_rank, og_title};
use crate::world::{E_TWO, HERO_ME, IT_WEAK, ME, World};

/// A different Steam account, not an owner of ME.
const OTHER: i64 = 555;

/// Every read that takes the scope parameters.
fn scoped() -> Vec<String> {
    let mut paths = vec![
        format!("/api/matchups/{E_TWO}/games?hero_id={HERO_ME}"),
        format!("/api/items?hero_id={HERO_ME}"),
        format!("/api/popular-items?hero_id={HERO_ME}"),
        format!("/api/items/{IT_WEAK}/use"),
        format!("/api/hero-skill-order?hero_id={HERO_ME}"),
    ];
    for path in [
        "/api/matchups",
        "/api/heroes",
        "/api/hero-records",
        "/api/performance",
        "/api/laning",
        "/api/trends",
        "/api/death-patterns",
        "/api/scope-window",
        "/api/scope-comparison",
        "/api/improvement",
        "/api/tilt",
        "/api/recurring-players",
        "/api/overview",
        "/api/overview?nudge=false",
    ] {
        paths.push(path.to_string());
    }
    paths
}

/// `scoped` naming ME, plus the reads with the account in the path.
fn all_reads() -> Vec<String> {
    let mut paths: Vec<String> = scoped()
        .iter()
        .map(|path| format!("{path}{}account_id={ME}", if path.contains('?') { '&' } else { '?' }))
        .collect();
    paths.extend([
        format!("/api/players/{ME}/profile"),
        format!("/api/players/{ME}/coverage"),
        format!("/api/accounts/{ME}/progress"),
    ]);
    paths
}

/// Give ME a verified owner who has gone private. Returns the owner's user id.
fn make_private(world: &World) -> i64 {
    let user_id = auth::find_or_create_user(&world.db, ME, world.now).unwrap();
    world.exec("UPDATE users SET profile_private = 1 WHERE user_id = ?", [user_id]);
    user_id
}

fn flag(world: &World) -> Option<i64> {
    world
        .db
        .query_row("SELECT MAX(profile_private) FROM users WHERE steam_account_id = ?", [ME], |row| row.get(0))
        .unwrap()
}

/// Synced long enough ago that an ungated read would file a discovery request.
fn stale_sync(world: &World) {
    world.exec(
        "INSERT OR REPLACE INTO sync_state(account_id, last_match_id, last_synced_at) VALUES (?, 1, ?)",
        params![ME, to_iso(world.now - TimeDelta::hours(2))],
    );
}

fn requests(world: &World) -> i64 {
    world.db.count("SELECT COUNT(*) FROM discovery_requests")
}

fn private_server() -> Server {
    let server = Server::with_login();
    make_private(&server.world);
    stale_sync(&server.world);
    server
}

/// Signed in as OTHER, who has added ME to their own accounts.
fn linking_non_owner(server: &Server) -> Client {
    let mut client = server.signed_in(OTHER);
    assert_eq!(client.post("/api/accounts", json!({ "account_id": ME })).status, 202);
    client
}

fn set_private(client: &mut Client, private: bool) -> crate::http::Reply {
    client.put(&format!("/api/accounts/{ME}/privacy"), json!({ "private": private }))
}

// ── Setting the flag ─────────────────────────────────────────────────────────

#[test]
fn the_owner_can_go_private_and_public_again() {
    let server = Server::with_login();
    let mut owner = server.signed_in(ME);
    let profile = format!("/api/players/{ME}/profile");
    assert_eq!(owner.get("/api/auth/me").ok()["profile_private"], false);

    assert_eq!(set_private(&mut owner, true).ok(), json!({ "account_id": ME, "private": true }));
    assert_eq!(owner.get("/api/auth/me").ok()["profile_private"], true);
    assert_eq!(flag(&server.world), Some(1));
    assert_eq!(server.client().get(&profile).status, 404);

    assert_eq!(set_private(&mut owner, false).ok(), json!({ "account_id": ME, "private": false }));
    assert_eq!(server.client().get(&profile).status, 200);
}

#[test]
fn setting_the_flag_needs_a_login() {
    let server = Server::with_login();
    assert_eq!(set_private(&mut server.client(), true).status, 401);
    assert_eq!(flag(&server.world), None);
}

#[test]
fn a_user_who_only_added_the_account_cannot_set_or_clear_the_flag() {
    let server = Server::with_login();
    auth::find_or_create_user(&server.world.db, ME, server.world.now).unwrap();
    let mut other = linking_non_owner(&server);
    assert_eq!(set_private(&mut other, true).status, 403);
    assert_eq!(flag(&server.world), Some(0));
    assert_eq!(server.client().get(&format!("/api/players/{ME}/profile")).status, 200);

    make_private(&server.world);
    assert_eq!(set_private(&mut other, false).status, 403);
    assert_eq!(flag(&server.world), Some(1));
}

/// Without login the local user has no Steam account, so it can prove nothing.
#[test]
fn the_flag_cannot_be_set_with_login_off() {
    let server = Server::local();
    assert_eq!(set_private(&mut server.client(), true).status, 403);
    assert_eq!(flag(&server.world), None);
    assert_eq!(server.client().get("/api/auth/me").ok()["profile_private"], Value::Null);
}

// ── Who sees a private account ───────────────────────────────────────────────

#[test]
fn an_anonymous_visitor_gets_not_available_everywhere() {
    let server = private_server();
    for path in all_reads() {
        server.client().get(&path).assert_not_available(&path);
    }
    assert_eq!(requests(&server.world), 0);
}

/// Without an account_id a read is about the viewer's own account, so nobody but the owner
/// can reach a private one that way.
#[test]
fn leaving_the_account_out_does_not_get_around_the_gate() {
    let server = private_server();
    let (mut owner, mut linked) = (server.signed_in(ME), linking_non_owner(&server));
    for path in scoped() {
        let named = format!("{path}{}account_id={ME}", if path.contains('?') { '&' } else { '?' });
        let private = owner.get(&named).ok();
        assert_eq!(owner.get(&path).ok(), private, "{path}");
        // These bodies differ between accounts in the seeded world. All others must answer.
        let telling = ["/api/overview", "/api/matchups", "/api/heroes"].contains(&path.as_str());
        for client in [&mut server.client(), &mut linked] {
            let body = client.get(&path).ok();
            assert!(!telling || body != private, "{path}");
        }
    }
    assert_eq!(server.client().get("/api/overview").ok()["account_id"], Value::Null);
    assert_eq!(linked.get("/api/overview").ok()["account_id"], OTHER);
}

#[test]
fn a_user_who_only_added_the_account_gets_not_available_everywhere() {
    let server = private_server();
    let mut client = linking_non_owner(&server);
    for path in all_reads() {
        client.get(&path).assert_not_available(&path);
    }
    assert_eq!(requests(&server.world), 0);
}

/// Otherwise the cooldown message would tell a non-owner when the account last synced.
#[test]
fn a_user_who_only_added_the_account_cannot_refresh_it() {
    let server = private_server();
    let mut client = linking_non_owner(&server);
    client.post(&format!("/api/accounts/{ME}/refresh"), Value::Null).assert_not_available("refresh");
    assert_eq!(requests(&server.world), 0);
    assert_eq!(server.world.db.count("SELECT COUNT(refresh_requested_at) FROM sync_state"), 0);
}

#[test]
fn a_public_account_is_open_to_everyone() {
    let server = Server::with_login();
    auth::find_or_create_user(&server.world.db, ME, server.world.now).unwrap();
    for path in all_reads() {
        assert_eq!(server.client().get(&path).status, 200, "{path}");
    }
}

#[test]
fn the_owner_sees_the_same_after_going_private() {
    let server = Server::with_login();
    let mut owner = server.signed_in(ME);
    let before: Vec<(String, Value)> = all_reads()
        .into_iter()
        .map(|path| {
            let body = owner.get(&path).ok();
            (path, body)
        })
        .collect();
    assert_eq!(set_private(&mut owner, true).status, 200);
    for (path, body) in before {
        assert_eq!(owner.get(&path).ok(), body, "{path}");
    }
}

#[test]
fn login_off_ignores_the_flag() {
    let server = Server::local();
    make_private(&server.world);
    assert!(!privacy::is_hidden(&server.world.ctx(), Some(ME), None).unwrap());
    for path in all_reads() {
        assert_eq!(server.client().get(&path).status, 200, "{path}");
    }
}

// ── Pages that are not about an account ──────────────────────────────────────

/// The answer for a private account must be the one a visitor with no account gets.
fn assert_same_as_no_account(server: &Server, path: &str) {
    let mut linked = linking_non_owner(server);
    let without = server.client().get(path).ok();
    for client in [&mut server.client(), &mut linked] {
        assert_eq!(client.get(&format!("{path}&account_id={ME}")).ok(), without, "{path}");
    }
}

const ACCOUNT_SETTINGS: [&str; 5] = [
    "",
    "&date_window=since-return",
    "&date_window=last-30-days",
    "&compare_to=bracket-above",
    "&compare_to=bracket-above&date_window=since-return",
];

#[test]
fn the_item_page_treats_a_private_account_as_no_account() {
    let server = private_server();
    add_rank(&server.world);
    for settings in ACCOUNT_SETTINGS {
        assert_same_as_no_account(&server, &format!("/api/items/{IT_WEAK}?badge_min=0{settings}"));
    }
    assert_eq!(requests(&server.world), 0);
}

#[test]
fn the_rank_list_treats_a_private_account_as_no_account() {
    let server = private_server();
    add_rank(&server.world);
    for settings in ACCOUNT_SETTINGS {
        assert_same_as_no_account(&server, &format!("/api/ranks?badge_min=0{settings}"));
    }
}

#[test]
fn the_item_page_applies_account_settings_for_the_owner() {
    let server = private_server();
    let body = server.signed_in(ME).get(&format!("/api/items/{IT_WEAK}?account_id={ME}&date_window=since-return")).ok();
    assert_eq!(body["population"]["not_applied"], json!([]));
}

// ── Link previews ────────────────────────────────────────────────────────────

#[test]
fn a_private_players_preview_is_personal_only_for_the_owner() {
    let mut world = World::seeded();
    add_dist(&mut world);
    let server = Server::with_login_on(world);
    add_rank(&server.world);
    let owner_id = make_private(&server.world);
    let path = format!("/player/{ME}");
    let personal = format!("{ME} — {SITE}");

    let anonymous = server.client().get(&path).body;
    assert_eq!(og_title(&anonymous), SITE);
    assert!(!anonymous.contains("og:image"));
    assert_eq!(og_title(&server.signed_in(OTHER).get(&path).body), SITE);
    assert_eq!(og_title(&server.signed_in(ME).get(&path).body), personal);

    let ctx = server.world.ctx();
    let page = format!("player/{ME}");
    assert_eq!(og_title(&meta::render_index(&ctx, SHELL, &page, None)), SITE);
    assert_eq!(og_title(&meta::render_index(&ctx, SHELL, &page, Some(owner_id))), personal);
}

// ── The demo account ─────────────────────────────────────────────────────────

fn demo_world() -> World {
    let mut world = World::seeded();
    add_dist(&mut world);
    world.config.demo_account_id = Some(ME);
    world
}

#[test]
fn a_public_demo_account_works_for_anyone() {
    let server = Server::with_login_on(demo_world());
    auth::find_or_create_user(&server.world.db, ME, server.world.now).unwrap();
    let mut client = server.client();
    assert_eq!(client.get("/api/auth/me").ok()["demo_account_id"], ME);
    assert_eq!(client.get(&format!("/api/players/{ME}/profile")).ok()["has_data"], true);
    client.get(&format!("/api/players/{ME}/coverage")).ok();
    client.get(&format!("/api/overview?account_id={ME}&nudge=false")).ok();
    assert_eq!(og_title(&client.get(&format!("/player/{ME}")).body), format!("{ME} — {SITE}"));
}

#[test]
fn a_private_demo_account_is_not_advertised() {
    let server = Server::with_login_on(demo_world());
    make_private(&server.world);
    let demo = |mut client: Client| client.get("/api/auth/me").ok()["demo_account_id"].clone();
    assert_eq!(demo(server.client()), Value::Null);
    assert_eq!(demo(server.signed_in(OTHER)), Value::Null);
    assert_eq!(demo(server.signed_in(ME)), ME);
}

// ── No route gets past the gate ──────────────────────────────────────────────

/// The GET routes that answer although the account is private, each for a reason. A new
/// route that isn't gated fails the test below until it is added here on purpose.
const NOT_GATED: [&str; 10] = [
    // About no account.
    "/api/item-list",
    "/api/sync-status",
    "/api/eras",
    // About the viewer.
    "/api/accounts",
    "/api/auth/login",
    "/api/auth/callback",
    "/api/auth/me",
    // Drop a private account instead of refusing it (tested above).
    "/api/items/{item_id}",
    "/api/ranks",
    // One match's roster, where a private player still appears (by decision, in the spec).
    "/api/matches/{match_id}",
];

#[test]
fn every_get_route_refuses_a_private_account_unless_listed() {
    let server = private_server();
    let mut gated = Vec::new();
    for route in ROUTES.iter().filter(|route| route.method == Method::GET) {
        if NOT_GATED.contains(&route.path) {
            continue;
        }
        let path: Vec<String> = route
            .path
            .split('/')
            .map(|part| if part.starts_with('{') { ME.to_string() } else { part.to_string() })
            .collect();
        let path = format!("{}?account_id={ME}&hero_id={HERO_ME}", path.join("/"));
        server.client().get(&path).assert_not_available(route.path);
        gated.push(route.path);
    }
    // The walk found what it guards, and the exemptions are real routes.
    assert!(gated.contains(&"/api/overview") && gated.contains(&"/api/players/{account_id}/profile"));
    for path in NOT_GATED {
        assert!(ROUTES.iter().any(|route| route.path == path), "{path} is not a route");
    }
}
