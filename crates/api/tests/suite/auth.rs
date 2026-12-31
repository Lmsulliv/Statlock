//! Steam login: checking Steam's answer, sessions, cookies and the write gate.

use std::collections::BTreeMap;

use api::auth::{self, verify_callback};
use axum::http::Method;
use chrono::TimeDelta;
use rusqlite::OptionalExtension;
use serde_json::{Value, json};

use crate::http::{BASE, Server, callback_path};
use crate::world::World;

const STEAM_ACCOUNT_ID: i64 = 555;
const RETURN_TO: &str = "http://stats.example.com/api/auth/callback";

/// A well-formed answer with one field replaced, or removed for None.
fn answer_with(field: &str, value: Option<&str>) -> BTreeMap<String, String> {
    let mut params: BTreeMap<String, String> = [
        ("openid.signed", "signed,claimed_id,return_to"),
        ("openid.claimed_id", "https://steamcommunity.com/openid/id/76561198851497247"),
        ("openid.return_to", RETURN_TO),
        ("openid.sig", "abc"),
    ]
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .into();
    match value {
        Some(value) => params.insert(field.to_string(), value.to_string()),
        None => params.remove(field),
    };
    params
}

fn answer() -> BTreeMap<String, String> {
    answer_with("openid.sig", Some("abc"))
}

fn login_world() -> World {
    let mut world = World::seeded();
    world.config.base_url = Some(BASE.to_string());
    world
}

fn user_id(world: &World) -> Option<i64> {
    world
        .db
        .query_row("SELECT user_id FROM users WHERE steam_account_id = ?", [STEAM_ACCOUNT_ID], |r| r.get(0))
        .optional()
        .unwrap()
}

// ── Steam's answer ───────────────────────────────────────────────────────────

#[test]
fn a_confirmed_answer_gives_the_account_id() {
    let post = |form: &[(String, String)]| {
        // Everything Steam sent goes back, with only the mode changed.
        assert!(form.contains(&("openid.mode".into(), "check_authentication".into())));
        assert!(form.contains(&("openid.sig".into(), "abc".into())));
        assert!(form.iter().all(|(key, _)| key.starts_with("openid.")));
        Ok("ns:...\nis_valid:true\n".to_string())
    };
    let mut params = answer();
    params.insert("openid.mode".into(), "id_res".into());
    params.insert("unrelated".into(), "x".into());
    assert_eq!(verify_callback(&params, RETURN_TO, &post).unwrap(), Some(891_231_519));
}

#[test]
fn an_answer_steam_denies_is_rejected() {
    let post = |_: &[(String, String)]| Ok("is_valid:false\n".to_string());
    assert_eq!(verify_callback(&answer(), RETURN_TO, &post).unwrap(), None);
}

#[test]
fn a_claimed_id_that_is_no_steam_id_is_rejected() {
    let post = |_: &[(String, String)]| Ok("is_valid:true\n".to_string());
    let params = answer_with("openid.claimed_id", Some("not-a-steam-id"));
    assert_eq!(verify_callback(&params, RETURN_TO, &post).unwrap(), None);
}

/// Each of these is a forgery that Steam's own check would not catch, so it must be
/// refused before Steam is even asked.
#[test]
fn forged_answers_are_rejected_without_asking_steam() {
    let post = |_: &[(String, String)]| panic!("contacted Steam before checking the signed fields");
    for (what, params) in [
        ("claimed_id unsigned", answer_with("openid.signed", Some("signed,return_to"))),
        ("return_to unsigned", answer_with("openid.signed", Some("signed,claimed_id"))),
        ("nothing signed", answer_with("openid.signed", None)),
        ("meant for another site", answer_with("openid.return_to", Some("http://evil.example.com/api/auth/callback"))),
        ("no return_to", answer_with("openid.return_to", None)),
    ] {
        assert_eq!(verify_callback(&params, RETURN_TO, &post).unwrap(), None, "{what}");
    }
}

#[test]
fn a_forged_callback_is_400_and_creates_nothing() {
    let server = Server::with_login();
    let reply = server.client().get(
        "/api/auth/callback?openid.signed=signed,return_to\
         &openid.claimed_id=https://steamcommunity.com/openid/id/76561198851497247\
         &openid.return_to=http://stats.example.com/api/auth/callback",
    );
    assert_eq!(reply.status, 400);
    assert_eq!(reply.header("set-cookie"), None);
    assert_eq!(server.world.db.count("SELECT COUNT(*) FROM sessions"), 0);
}

// ── Tokens ───────────────────────────────────────────────────────────────────

#[test]
fn base64_url_matches_the_rfc_4648_vectors_without_padding() {
    for (bytes, text) in [
        (&b""[..], ""),
        (b"f", "Zg"),
        (b"fo", "Zm8"),
        (b"foo", "Zm9v"),
        (b"foob", "Zm9vYg"),
        (b"fooba", "Zm9vYmE"),
        (b"foobar", "Zm9vYmFy"),
        (&[0xfb, 0xff, 0xfe], "-__-"),
    ] {
        assert_eq!(auth::base64_url(bytes), text);
    }
}

#[test]
fn tokens_are_32_random_bytes() {
    let (a, b) = (auth::new_token(), auth::new_token());
    assert_eq!(a.len(), 43);
    assert_ne!(a, b);
}

#[test]
fn secrets_match_only_when_equal() {
    assert!(auth::same_secret("abc", "abc"));
    for other in ["abd", "ab", "abcd", ""] {
        assert!(!auth::same_secret("abc", other), "{other:?}");
    }
}

// ── Login and callback ───────────────────────────────────────────────────────

#[test]
fn login_redirects_to_steam() {
    let server = Server::with_login();
    let mut client = server.client();
    let reply = client.get("/api/auth/login");
    assert_eq!(reply.status, 307);
    let state = &client.cookies["login_state"];
    assert_eq!(state.len(), 43);
    assert_eq!(
        reply.header("set-cookie").unwrap(),
        format!("login_state={state}; HttpOnly; Max-Age=600; Path=/api/auth; SameSite=lax")
    );
    assert_eq!(
        reply.header("location").unwrap(),
        format!(
            "https://steamcommunity.com/openid/login?openid.ns=http%3A%2F%2Fspecs.openid.net%2Fauth%2F2.0\
             &openid.mode=checkid_setup\
             &openid.return_to=http%3A%2F%2Fstats.example.com%2Fapi%2Fauth%2Fcallback%3Fstate%3D{state}\
             &openid.realm=http%3A%2F%2Fstats.example.com%2F\
             &openid.identity=http%3A%2F%2Fspecs.openid.net%2Fauth%2F2.0%2Fidentifier_select\
             &openid.claimed_id=http%3A%2F%2Fspecs.openid.net%2Fauth%2F2.0%2Fidentifier_select"
        )
    );
}

/// Otherwise an attacker could send a victim their own unused callback link, and the
/// victim would go on in the attacker's account.
#[test]
fn a_login_started_in_another_browser_is_400() {
    let server = Server::with_state(login_world(), |state| {
        state.post_to_steam = Box::new(|_| panic!("asked Steam about a login this browser didn't start"));
    });
    let mut attacker = server.client();
    attacker.get("/api/auth/login");
    let link = callback_path(BASE, &attacker.cookies["login_state"], STEAM_ACCOUNT_ID);
    // One victim has never started a login, the other is in the middle of their own.
    let mut busy = server.client();
    busy.get("/api/auth/login");
    let mut blank = server.client();
    blank.cookies.insert("login_state".into(), String::new());
    for mut victim in [server.client(), busy, blank] {
        let reply = victim.get(&link);
        assert_eq!(reply.status, 400, "{}", reply.body);
        assert!(!victim.cookies.contains_key("session"));
    }
    assert_eq!(server.world.db.count("SELECT COUNT(*) FROM sessions"), 0);
}

#[test]
fn a_callback_works_once() {
    let server = Server::with_login();
    let mut client = server.client();
    client.get("/api/auth/login");
    let link = callback_path(BASE, &client.cookies["login_state"], STEAM_ACCOUNT_ID);
    assert_eq!(client.get(&link).status, 303);
    assert!(!client.cookies.contains_key("login_state"));
    assert_eq!(client.get(&link).status, 400);
}

/// A cookie of another program on the same host must not hide ours.
#[test]
fn an_odd_cookie_does_not_log_anyone_out() {
    let server = Server::with_login();
    let mut client = server.signed_in(STEAM_ACCOUNT_ID);
    client.cookies.insert("odd".into(), "café".into());
    assert_eq!(client.get("/api/auth/me").ok()["authenticated"], true);
}

#[test]
fn login_does_not_exist_without_a_base_url() {
    for path in ["/api/auth/login", "/api/auth/callback"] {
        assert_eq!(Server::local().client().get(path).status, 404, "{path}");
    }
}

#[test]
fn the_callback_creates_a_user_a_session_and_cookies() {
    let server = Server::with_login();
    let mut client = server.client();
    let reply = client.log_in(STEAM_ACCOUNT_ID);

    assert_eq!(reply.status, 303);
    assert_eq!(reply.header("location"), Some("http://stats.example.com/"));
    assert!(client.cookies.contains_key("session") && client.cookies.contains_key("csrf"));
    let user = user_id(&server.world).expect("a user keyed by the Steam account");
    let is_self: bool = server
        .world
        .db
        .query_row(
            "SELECT is_self FROM user_accounts WHERE user_id = ? AND account_id = ?",
            [user, STEAM_ACCOUNT_ID],
            |r| r.get(0),
        )
        .unwrap();
    assert!(is_self);
    assert_eq!(server.world.db.count(&format!("SELECT COUNT(*) FROM sessions WHERE user_id = {user}")), 1);
}

/// The session must stay out of reach of scripts; the csrf cookie must not.
#[test]
fn cookie_attributes() {
    for (base, secure) in [(BASE, ""), ("https://stats.example.com", "; Secure")] {
        let mut world = World::seeded();
        world.config.base_url = Some(base.to_string());
        let server = Server::new(world);
        let mut client = server.client();
        client.get("/api/auth/login");
        let reply = client.get(&callback_path(base, &client.cookies["login_state"].clone(), STEAM_ACCOUNT_ID));
        let cookies: Vec<&str> =
            reply.headers.get_all("set-cookie").iter().map(|cookie| cookie.to_str().unwrap()).collect();
        let (session, csrf) = (&client.cookies["session"], &client.cookies["csrf"]);
        assert_eq!(
            cookies,
            [
                format!("session={session}; HttpOnly; Max-Age=2592000; Path=/; SameSite=lax{secure}"),
                format!("csrf={csrf}; Max-Age=2592000; Path=/; SameSite=lax{secure}"),
                "login_state=\"\"; Max-Age=0; Path=/api/auth; SameSite=lax".to_string(),
            ]
        );
    }
}

#[test]
fn a_login_steam_does_not_confirm_is_400() {
    let server = Server::with_state(login_world(), |state| {
        state.post_to_steam = Box::new(|_| Ok("is_valid:false\n".to_string()));
    });
    assert_eq!(server.client().log_in(STEAM_ACCOUNT_ID).status, 400);
}

#[test]
fn logging_in_again_reuses_the_user() {
    let server = Server::with_login();
    server.signed_in(STEAM_ACCOUNT_ID);
    server.signed_in(STEAM_ACCOUNT_ID);
    assert_eq!(server.world.db.count("SELECT COUNT(*) FROM users WHERE steam_account_id = 555"), 1);
}

#[test]
fn an_expired_session_is_logged_out() {
    let world = World::seeded();
    let user = auth::find_or_create_user(&world.db, STEAM_ACCOUNT_ID, world.now).unwrap();
    let token = auth::create_session(&world.db, user, world.now).unwrap();
    let last_moment = world.now + auth::SESSION_TTL - TimeDelta::seconds(1);
    assert_eq!(auth::user_for_session(&world.db, &token, last_moment).unwrap(), Some(user));
    assert_eq!(auth::user_for_session(&world.db, &token, world.now + auth::SESSION_TTL).unwrap(), None);
    // Reading never writes: maintenance deletes it.
    assert_eq!(world.db.count("SELECT COUNT(*) FROM sessions"), 1);
}

// ── /api/auth/me ─────────────────────────────────────────────────────────────

#[test]
fn me_is_anonymous_when_logged_out() {
    assert_eq!(
        Server::with_login().client().get("/api/auth/me").ok(),
        json!({ "auth_enabled": true, "authenticated": false, "user_id": null, "account_id": null,
                "display_name": null, "profile_private": null, "demo_account_id": null, "is_admin": false })
    );
}

#[test]
fn me_after_login() {
    let server = Server::with_login();
    let mut client = server.signed_in(STEAM_ACCOUNT_ID);
    assert_eq!(
        client.get("/api/auth/me").ok(),
        json!({ "auth_enabled": true, "authenticated": true, "user_id": user_id(&server.world),
                "account_id": STEAM_ACCOUNT_ID, "display_name": "555", "profile_private": false,
                "demo_account_id": null, "is_admin": false })
    );
}

#[test]
fn me_reports_local_mode() {
    let body = Server::local().client().get("/api/auth/me").ok();
    assert_eq!(json!([body["auth_enabled"], body["authenticated"], body["user_id"]]), json!([false, false, 1]));
    assert_eq!(body["demo_account_id"], Value::Null);
}

#[test]
fn me_carries_the_demo_account_with_and_without_login() {
    for base_url in [None, Some(BASE.to_string())] {
        let mut world = World::seeded();
        world.config.demo_account_id = Some(424_242);
        world.config.base_url = base_url;
        assert_eq!(Server::new(world).client().get("/api/auth/me").ok()["demo_account_id"], 424_242);
    }
}

// ── The write gate ───────────────────────────────────────────────────────────

const NAME_PATH: &str = "/api/accounts/900/name";

#[test]
fn a_write_without_a_session_is_401() {
    assert_eq!(Server::with_login().client().put(NAME_PATH, json!({ "display_name": "x" })).status, 401);
    // The gate comes before the body and the path are judged.
    assert_eq!(Server::with_login().client().put("/api/accounts/x/name", json!({})).status, 401);
}

#[test]
fn a_write_without_the_right_csrf_token_is_403() {
    let server = Server::with_login();
    let mut client = server.signed_in(STEAM_ACCOUNT_ID);
    let session = client.cookies["session"].clone();
    let json_type = ("content-type", "application/json");
    let body = r#"{"display_name":"x"}"#;
    assert_eq!(client.send(Method::PUT, NAME_PATH, &[json_type], body).status, 403);
    assert_eq!(client.send(Method::PUT, NAME_PATH, &[json_type, ("x-csrf-token", "wrong")], body).status, 403);
    // Two empty tokens are equal, but prove nothing.
    client.cookies = BTreeMap::from([("session".to_string(), session), ("csrf".to_string(), String::new())]);
    assert_eq!(client.send(Method::PUT, NAME_PATH, &[json_type, ("x-csrf-token", "")], body).status, 403);
    assert_eq!(server.world.db.count("SELECT COUNT(*) FROM account_labels"), 0);
}

#[test]
fn a_write_with_session_and_csrf_belongs_to_that_user() {
    let server = Server::with_login();
    let mut client = server.signed_in(STEAM_ACCOUNT_ID);
    assert_eq!(client.put(NAME_PATH, json!({ "display_name": "Rival" })).status, 200);
    let owner: i64 = server
        .world
        .db
        .query_row("SELECT user_id FROM account_labels WHERE account_id = 900 AND display_name = 'Rival'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(Some(owner), user_id(&server.world));
    assert_ne!(owner, 1);
}

#[test]
fn logging_out_revokes_the_session() {
    let server = Server::with_login();
    let mut client = server.signed_in(STEAM_ACCOUNT_ID);
    let reply = client.post("/api/auth/logout", Value::Null);
    assert_eq!((reply.status, reply.body.as_str()), (204, ""));
    assert!(client.cookies.is_empty());
    assert_eq!(server.world.db.count("SELECT COUNT(*) FROM sessions"), 0);
}

#[test]
fn local_writes_run_as_the_default_user() {
    let server = Server::local();
    assert_eq!(server.client().put(NAME_PATH, json!({ "display_name": "LocalName" })).status, 200);
    let sql = "SELECT COUNT(*) FROM account_labels WHERE user_id = 1 AND display_name = 'LocalName'";
    assert_eq!(server.world.db.count(sql), 1);
}

#[test]
fn writes_fail_closed_and_reads_stay_open() {
    let mut world = World::seeded();
    world.config.open_writes = false;
    let server = Server::new(world);
    let reply = server.client().put(NAME_PATH, json!({ "display_name": "x" }));
    assert_eq!(reply.status, 403);
    let detail = reply.detail();
    assert!(detail.contains("DEADLOCK_BASE_URL") && detail.contains("DEADLOCK_OPEN_WRITES"), "{detail}");
    assert_eq!(server.client().get("/api/matchups").status, 200);
}

#[test]
fn a_test_build_never_reaches_steam() {
    assert!(api::auth::post_to_steam(&[]).unwrap_err().to_string().contains("test build"));
}
