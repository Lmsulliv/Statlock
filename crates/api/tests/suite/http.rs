//! Drives the real router in-process: no socket, no network, and a clock and a Steam
//! that say what the test wants.

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use api::Ctx;
use api::app::{AppState, ROUTES, router};
use api::cache::Caches;
use api::scope::Scope;
use api::service::{
    accounts, baseline_coverage, deaths, heroes, improvement, item_page, items, matches, matchups, metrics, overview,
    ranks, recurring, scoping, skill_order, tilt, trends,
};
use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use ingest::accounts::to_steamid64;
use serde::Serialize;
use serde_json::Value;
use stats::trends::TRENDS_WINDOW_DEFAULT;
use tokio::sync::Semaphore;
use tower::ServiceExt;

use crate::world::{E_ERA, ENEMY, ERA2, HERO_ME, IT_WEAK, ME, World};

/// http, not https, as in a local test deployment.
pub const BASE: &str = "http://stats.example.com";
pub const NOT_AVAILABLE: &str = "This profile isn't available.";

pub struct Server {
    pub world: World,
    router: Router,
}

impl Server {
    pub fn new(world: World) -> Self {
        Self::with_state(world, |_| {})
    }

    /// The seeded world as in local use: no login, writes open.
    pub fn local() -> Self {
        Self::new(World::seeded())
    }

    /// The seeded world as deployed: Steam login on, and Steam confirms every login.
    pub fn with_login() -> Self {
        Self::with_login_on(World::seeded())
    }

    pub fn with_login_on(mut world: World) -> Self {
        world.config.base_url = Some(BASE.to_string());
        Self::new(world)
    }

    /// `edit` changes what the server was given before it starts.
    pub fn with_state(world: World, edit: impl FnOnce(&mut AppState)) -> Self {
        let now = world.now;
        let mut state = AppState::new(world.config.clone());
        state.caches = Caches::with_live_ttl(std::time::Duration::ZERO);
        state.now = Box::new(move || now);
        state.post_to_steam = Box::new(|_| Ok("ns:...\nis_valid:true\n".to_string()));
        edit(&mut state);
        Server { world, router: router(Arc::new(state)) }
    }

    /// A visitor with no cookies.
    pub fn client(&self) -> Client {
        Client { router: self.router.clone(), cookies: BTreeMap::new() }
    }

    /// A visitor who has logged in through the real callback.
    pub fn signed_in(&self, steam_account_id: i64) -> Client {
        let mut client = self.client();
        assert_eq!(client.log_in(steam_account_id).status, 303);
        client
    }
}

/// Where Steam sends a browser back to, with a signed answer.
pub fn callback_path(base: &str, state: &str, steam_account_id: i64) -> String {
    format!(
        "/api/auth/callback?state={state}&openid.signed=signed,claimed_id,return_to\
         &openid.claimed_id=https://steamcommunity.com/openid/id/{}\
         &openid.return_to={base}/api/auth/callback?state%3D{state}",
        to_steamid64(steam_account_id)
    )
}

/// One browser: it keeps the cookies it is given.
#[derive(Clone)]
pub struct Client {
    router: Router,
    pub cookies: BTreeMap<String, String>,
}

impl Client {
    pub fn get(&mut self, path: &str) -> Reply {
        self.send(Method::GET, path, &[], "")
    }

    /// A write as the web app sends it: JSON, echoing the csrf cookie when there is one.
    pub fn write(&mut self, method: Method, path: &str, body: Value) -> Reply {
        let csrf = self.cookies.get("csrf").cloned();
        let mut headers = vec![("content-type", "application/json")];
        headers.extend(csrf.as_deref().map(|token| ("x-csrf-token", token)));
        self.send(method, path, &headers, &body.to_string())
    }

    pub fn post(&mut self, path: &str, body: Value) -> Reply {
        self.write(Method::POST, path, body)
    }

    pub fn put(&mut self, path: &str, body: Value) -> Reply {
        self.write(Method::PUT, path, body)
    }

    pub fn delete(&mut self, path: &str) -> Reply {
        self.write(Method::DELETE, path, Value::Null)
    }

    /// Go to Steam and come back with a well-formed, signed answer for this account.
    pub fn log_in(&mut self, steam_account_id: i64) -> Reply {
        self.get("/api/auth/login");
        let state = self.cookies.get("login_state").cloned().unwrap_or_default();
        self.get(&callback_path(BASE, &state, steam_account_id))
    }

    pub fn send(&mut self, method: Method, path: &str, headers: &[(&str, &str)], body: &str) -> Reply {
        let mut request = Request::builder().method(method).uri(path);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        if !self.cookies.is_empty() {
            let pairs: Vec<String> = self.cookies.iter().map(|(name, value)| format!("{name}={value}")).collect();
            request = request.header(header::COOKIE, pairs.join("; ").as_bytes());
        }
        let request = request.body(Body::from(body.to_string())).expect("valid request");
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
        let router = self.router.clone();
        let (status, headers, body) = runtime.block_on(async move {
            let response = router.oneshot(request).await.expect("the router never fails");
            let (parts, body) = response.into_parts();
            let body = axum::body::to_bytes(body, usize::MAX).await.expect("read the body");
            (parts.status, parts.headers, body)
        });
        self.keep_cookies(&headers);
        Reply { status: status.as_u16(), headers, body: String::from_utf8(body.to_vec()).expect("UTF-8 body") }
    }

    fn keep_cookies(&mut self, headers: &HeaderMap) {
        for cookie in headers.get_all(header::SET_COOKIE) {
            let cookie = cookie.to_str().expect("text cookie");
            let (name, rest) = cookie.split_once('=').expect("name=value");
            if cookie.contains("Max-Age=0") {
                self.cookies.remove(name);
            } else {
                let value = rest.split(';').next().unwrap_or_default();
                self.cookies.insert(name.to_string(), value.to_string());
            }
        }
    }
}

#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: String,
}

impl Reply {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("not JSON ({e}): {} {}", self.status, self.body))
    }

    /// The JSON of a 200.
    pub fn ok(&self) -> Value {
        assert_eq!(self.status, StatusCode::OK, "{}", self.body);
        self.json()
    }

    pub fn detail(&self) -> String {
        self.json()["detail"].as_str().expect("a text detail").to_string()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(|value| value.to_str().expect("text header"))
    }

    pub fn assert_not_available(&self, context: &str) {
        assert_eq!(self.status, 404, "{context}: {}", self.body);
        assert_eq!(self.json(), serde_json::json!({ "detail": NOT_AVAILABLE }), "{context}");
    }
}

// ── The HTTP rules every route shares ────────────────────────────────────────

/// A 422 whose `detail` is a list naming the bad value. The page shows a text `detail` to
/// the user, and this is not for them.
fn assert_invalid(reply: &Reply, names: &str, context: &str) {
    assert_eq!(reply.status, 422, "{context}: {}", reply.body);
    let message = reply.json()["detail"][0]["msg"].as_str().expect("a message").to_string();
    assert!(message.contains(names), "{context}: {message}");
}

#[test]
fn a_bad_query_parameter_is_422() {
    let server = Server::local();
    for (name, bad) in [
        ("account_id", vec!["", "abc", "1.5", "null", "99999999999999999999"]),
        ("badge_min", vec!["", "x"]),
        ("badge_max", vec!["x"]),
        ("min_games", vec!["x"]),
        ("in_lane", vec!["", "2", "maybe"]),
        ("era_ids", vec!["x", "1,x", "1.5"]),
        ("date_window", vec!["", "yesterday", "last-30-DAYS"]),
        ("compare_to", vec!["", "everyone"]),
    ] {
        for value in bad {
            let path = format!("/api/scope-window?{name}={value}");
            assert_invalid(&server.client().get(&path), name, &path);
        }
    }
    for (path, name) in [
        ("/api/ranks?date_window=x", "date_window"),
        ("/api/overview?nudge=maybe", "nudge"),
        ("/api/trends?window_games=x", "window_games"),
        ("/api/matchups?hero_id=x", "hero_id"),
        ("/api/matches/1?account_id=x", "account_id"),
        // Missing though required.
        ("/api/items", "hero_id"),
        ("/api/popular-items", "hero_id"),
        ("/api/hero-skill-order", "hero_id"),
        ("/api/matchups/17/games", "hero_id"),
    ] {
        assert_invalid(&server.client().get(path), name, path);
    }
}

/// The bracket list has one entry per ten badges, so a range without limits let one
/// request use up the server's memory.
#[test]
fn a_badge_range_off_the_ladder_is_422() {
    let server = Server::local();
    let item = format!("/api/items/{IT_WEAK}?");
    for (query, name) in [
        ("badge_min=-1", "badge_min"),
        ("badge_min=-9000000000000000000&badge_max=59", "badge_min"),
        ("badge_min=117", "badge_min"),
        ("badge_max=117", "badge_max"),
        ("badge_max=9223372036854775807", "badge_max"),
        ("badge_max=-1", "badge_max"),
        ("badge_min=60&badge_max=59", "badge_min"),
    ] {
        for path in ["/api/scope-window?", "/api/ranks?", "/api/popular-items?hero_id=7&", &item] {
            assert_invalid(&server.client().get(&format!("{path}{query}")), name, &format!("{path}{query}"));
        }
    }
    for query in ["badge_min=0&badge_max=116", "badge_min=50&badge_max=59", "badge_min=116", "badge_max=0"] {
        let reply = server.client().get(&format!("{item}{query}"));
        assert_eq!(reply.status, 200, "{query}: {}", reply.body);
    }
}

/// Rolling windows cost games times width, so the width has a limit. The answer says which
/// width was used.
#[test]
fn a_trend_window_is_at_most_200_games() {
    let server = Server::local();
    for (asked, used) in [(200, 200), (201, 200), (i64::MAX, 200), (0, TRENDS_WINDOW_DEFAULT)] {
        let body = server.client().get(&format!("/api/trends?window_games={asked}")).ok();
        assert_eq!(body["window_games"], used, "{asked}");
    }
}

#[test]
fn repeated_eras_count_once_and_too_many_are_422() {
    let server = Server::local();
    let once = server.client().get("/api/matchups?era_ids=1,2").ok();
    assert_eq!(server.client().get(&format!("/api/matchups?era_ids=2,1{}", ",2".repeat(9_000))).ok(), once);
    let many: Vec<String> = (0..501).map(|id| id.to_string()).collect();
    assert_invalid(&server.client().get(&format!("/api/matchups?era_ids={}", many.join(","))), "era_ids", "many");
}

/// With no slot free a request waits a little and is then told to come back, and a login
/// waiting for Steam takes no slot from the pages.
#[test]
fn a_full_server_answers_503() {
    let no_slots = |state: &mut AppState| {
        state.slots = Arc::new(Semaphore::new(0));
        state.max_wait = Duration::from_millis(20);
    };
    let mut world = World::seeded();
    world.config.base_url = Some(BASE.to_string());
    let server = Server::with_state(world, no_slots);
    let reply = server.client().get("/api/eras");
    assert_eq!((reply.status, reply.detail()), (503, "The server is busy. Try again in a moment.".to_string()));
    assert_eq!(reply.header("retry-after"), Some("5"));
    // It got as far as finding no login cookie.
    assert_eq!(server.client().get("/api/auth/callback").status, 400);

    let server = Server::with_state(World::seeded(), |state| state.slots = Arc::new(Semaphore::new(1)));
    for _ in 0..3 {
        assert_eq!(server.client().get("/api/eras").status, 200, "a slot is given back");
    }
}

/// Only another site's page sends these; a program sends nothing.
#[test]
fn a_write_from_another_site_is_403() {
    let server = Server::local();
    let path = "/api/accounts/1/name";
    for (site, status) in [("cross-site", 403), ("same-site", 403), ("same-origin", 200), ("none", 200)] {
        let reply = server.client().send(Method::DELETE, path, &[("sec-fetch-site", site)], "");
        assert_eq!(reply.status, status, "{site}");
    }
}

#[test]
fn accepted_spellings_repeats_and_unknown_parameters() {
    let server = Server::local();
    let plain = server.client().get("/api/scope-window").ok();
    for query in [
        "account_id=1",
        "account_id=%2B1",
        "account_id=%201%20",
        "account_id=1.0",
        "account_id=abc&account_id=1",
        "in_lane=YES",
        "in_lane=off",
        "era_ids=",
        "era_ids=all",
        "date_window=x&date_window=since-return&unknown=1",
        "nothing",
    ] {
        let reply = server.client().get(&format!("/api/scope-window?{query}"));
        assert_eq!(reply.status, 200, "{query}: {}", reply.body);
        if !query.contains("date_window") {
            assert_eq!(reply.json(), plain, "{query}");
        }
    }
    // The last one counts, so a bad last one is an error.
    assert_invalid(&server.client().get("/api/scope-window?account_id=1&account_id=x"), "account_id", "repeated");
}

#[test]
fn a_bad_path_id_is_422() {
    let server = Server::local();
    for (path, name) in [
        ("/api/matches/abc", "match_id"),
        ("/api/players/abc/profile", "account_id"),
        ("/api/players/1.5/coverage", "account_id"),
        ("/api/accounts/x/progress", "account_id"),
        ("/api/items/x", "item_id"),
        ("/api/items/x/use", "item_id"),
        ("/api/matchups/x/games?hero_id=7", "enemy_hero_id"),
    ] {
        assert_invalid(&server.client().get(path), name, path);
    }
    assert_eq!(server.client().get("/api/players/%ff/profile").status, 422);
    let named = serde_json::json!({ "display_name": "x" });
    assert_invalid(&server.client().put("/api/accounts/x/name", named), "account_id", "name");
    assert_invalid(&server.client().post("/api/eras/candidates/x/confirm", Value::Null), "candidate_id", "confirm");
}

#[test]
fn a_bad_body_is_422_and_writes_nothing() {
    let server = Server::local();
    let is_json = ("content-type", "application/json");
    let accounts = server.world.db.count("SELECT COUNT(*) FROM tracked_accounts");
    for body in [
        "",
        "{bad",
        "null",
        "[]",
        r#"[5, "x"]"#,
        r#""x""#,
        "{}",
        r#"{"account_id":null}"#,
        r#"{"account_id":1.5}"#,
        r#"{"account_id":[5]}"#,
        r#"{"account_id":5,"display_name":7}"#,
    ] {
        assert_invalid(&server.client().send(Method::POST, "/api/accounts", &[is_json], body), "", body);
    }
    // A form on another site can send this, but not with the JSON label.
    for headers in [&[][..], &[("content-type", "text/plain")][..]] {
        let reply = server.client().send(Method::POST, "/api/accounts", headers, r#"{"account_id":5}"#);
        assert_invalid(&reply, "Content-Type", "unlabelled");
    }
    assert_eq!(server.world.db.count("SELECT COUNT(*) FROM tracked_accounts"), accounts);

    let mut client = server.client();
    assert_invalid(&client.put("/api/accounts/1/name", serde_json::json!({ "display_name": 5 })), "", "name");
    assert_invalid(&client.put("/api/accounts/1/privacy", serde_json::json!({ "private": null })), "", "privacy");
}

#[test]
fn a_json_label_may_carry_a_charset_and_unknown_fields_are_ignored() {
    let server = Server::local();
    let headers = [("content-type", "application/json; charset=utf-8")];
    let reply = server.client().send(Method::POST, "/api/accounts", &headers, r#"{"account_id":"5","x":1}"#);
    assert_eq!(reply.status, 202, "{}", reply.body);
}

#[test]
fn an_oversized_body_is_413() {
    let body = serde_json::json!({ "account_id": "9".repeat(100_000) });
    assert_eq!(Server::local().client().post("/api/accounts", body).status, 413);
}

#[test]
fn the_wrong_method_is_a_json_405() {
    let reply = Server::local().client().post("/api/overview", Value::Null);
    assert_eq!((reply.status, reply.detail()), (405, "Method Not Allowed".to_string()));
    assert!(reply.header("allow").is_some_and(|allow| allow.contains("GET")));
}

#[test]
fn a_database_error_is_a_500_that_says_nothing_about_it() {
    let server = Server::local();
    server.world.exec("DROP TABLE era_candidates", []);
    let reply = server.client().get("/api/eras");
    assert_eq!((reply.status, reply.body.as_str()), (500, "Internal Server Error"));
}

// ── Every read answers with its service function's result ────────────────────

/// The user of a server without login.
const LOCAL_USER: i64 = 1;
const A_MATCH: i64 = 1000;

/// Each read's path with its required parameters, and the body its service function gives.
/// None stands for a 404.
fn reads(ctx: &Ctx<'_>, scope: &Scope) -> Vec<(&'static str, String, Option<String>)> {
    fn text(answer: api::Result<impl Serialize>) -> Option<String> {
        Some(serde_json::to_string(&answer.unwrap()).unwrap())
    }
    fn found(answer: api::Result<Option<impl Serialize>>) -> Option<String> {
        answer.unwrap().map(|value| serde_json::to_string(&value).unwrap())
    }
    let on_hero = |path: &str| format!("{path}?hero_id={HERO_ME}");
    let (week, window) = ("week", TRENDS_WINDOW_DEFAULT);
    vec![
        ("/api/matchups", "/api/matchups?".into(), text(matchups::matchups(ctx, scope, None))),
        (
            "/api/matchups/{enemy_hero_id}/games",
            on_hero(&format!("/api/matchups/{E_ERA}/games")),
            text(matchups::matchup_games(ctx, scope, HERO_ME, E_ERA)),
        ),
        ("/api/items", on_hero("/api/items"), text(items::items(ctx, scope, HERO_ME))),
        ("/api/popular-items", on_hero("/api/popular-items"), text(items::popular_items(ctx, scope, HERO_ME))),
        ("/api/item-list", "/api/item-list?".into(), text(items::item_list(ctx))),
        ("/api/items/{item_id}", format!("/api/items/{IT_WEAK}?"), found(item_page::item_page(ctx, scope, IT_WEAK))),
        (
            "/api/items/{item_id}/use",
            format!("/api/items/{IT_WEAK}/use?"),
            found(item_page::item_use(ctx, scope, IT_WEAK)),
        ),
        (
            "/api/hero-skill-order",
            on_hero("/api/hero-skill-order"),
            text(skill_order::hero_skill_order(ctx, scope, HERO_ME)),
        ),
        ("/api/heroes", "/api/heroes?".into(), text(heroes::played_heroes(ctx, scope))),
        ("/api/hero-records", "/api/hero-records?".into(), text(heroes::hero_records(ctx, scope))),
        ("/api/performance", "/api/performance?".into(), text(metrics::performance(ctx, scope))),
        ("/api/laning", "/api/laning?".into(), text(metrics::laning(ctx, scope))),
        ("/api/trends", "/api/trends?".into(), text(trends::trends(ctx, scope, "rolling", week, window, None))),
        ("/api/death-patterns", "/api/death-patterns?".into(), text(deaths::death_patterns(ctx, scope))),
        ("/api/improvement", "/api/improvement?".into(), text(improvement::improvement_with_summary(ctx, scope, None))),
        ("/api/tilt", "/api/tilt?".into(), text(tilt::tilt(ctx, scope))),
        (
            "/api/recurring-players",
            "/api/recurring-players?".into(),
            text(recurring::recurring_players(ctx, scope, None, Some(LOCAL_USER))),
        ),
        (
            "/api/baseline-coverage",
            "/api/baseline-coverage?".into(),
            text(baseline_coverage::baseline_coverage(ctx, scope)),
        ),
        ("/api/scope-window", "/api/scope-window?".into(), text(scoping::scope_window(ctx, scope))),
        ("/api/scope-comparison", "/api/scope-comparison?".into(), text(scoping::scope_comparison(ctx, scope))),
        ("/api/ranks", "/api/ranks?".into(), text(ranks::ranks(ctx, scope))),
        // A nudge would write, and so change the next answer.
        ("/api/overview", "/api/overview?nudge=false".into(), text(overview::overview(ctx, scope, false))),
        (
            "/api/matches/{match_id}",
            format!("/api/matches/{A_MATCH}?"),
            found(matches::match_detail(ctx, A_MATCH, None, Some(LOCAL_USER))),
        ),
        ("/api/sync-status", "/api/sync-status?".into(), text(overview::sync_status(ctx))),
        ("/api/accounts", "/api/accounts?".into(), text(accounts::accounts(ctx, LOCAL_USER))),
        (
            "/api/accounts/{account_id}/progress",
            format!("/api/accounts/{ME}/progress?"),
            text(accounts::account_progress(ctx, ME)),
        ),
        (
            "/api/players/{account_id}/profile",
            format!("/api/players/{ME}/profile?"),
            text(accounts::player_profile(ctx, ME)),
        ),
        (
            "/api/players/{account_id}/coverage",
            format!("/api/players/{ME}/coverage?"),
            text(accounts::account_coverage(ctx, ME)),
        ),
        ("/api/eras", "/api/eras?".into(), text(overview::eras(ctx))),
    ]
}

/// The body of a read, or None for a 404.
fn read(server: &Server, path: &str) -> Option<String> {
    let reply = server.client().get(path);
    if reply.status == 404 {
        return None;
    }
    assert_eq!(reply.status, 200, "{path}: {}", reply.body);
    Some(reply.body)
}

#[test]
fn every_read_answers_with_its_service_functions_result() {
    let narrow = Scope {
        account_id: Some(ME),
        era_ids: Some(vec![ERA2]),
        badge_min: 50,
        badge_max: 59,
        min_games: 1,
        ..Scope::default()
    };
    let query = format!("&account_id={ME}&era_ids={ERA2}&badge_min=50&badge_max=59&min_games=1");
    for server in [Server::local(), Server::new(World::empty())] {
        for (scope, query) in [(&Scope::default(), ""), (&narrow, query.as_str())] {
            for (_, path, expected) in reads(&server.world.ctx(), scope) {
                let path = path + query;
                assert_eq!(read(&server, &path), expected, "{path}");
            }
        }
    }
    // A new route has to join the table. The login routes have no service function.
    let world = World::empty();
    let listed: BTreeSet<&str> = reads(&world.ctx(), &Scope::default()).iter().map(|(route, ..)| *route).collect();
    let gets = ROUTES.iter().filter(|route| route.method == Method::GET && !route.path.starts_with("/api/auth/"));
    assert_eq!(listed, gets.map(|route| route.path).collect());
}

/// Each path differs from the plain one, so a parameter that got lost would show.
#[test]
fn a_reads_own_parameters_reach_its_service_function() {
    fn text(answer: api::Result<impl Serialize>) -> String {
        serde_json::to_string(&answer.unwrap()).unwrap()
    }
    let server = Server::local();
    server.world.exec("UPDATE match_players SET kills = match_id % 7, deaths = 5, assists = 6", []);
    let (ctx, scope) = (server.world.ctx(), Scope::default());
    let window = TRENDS_WINDOW_DEFAULT;
    // A hero I never played in this mode.
    let other = E_ERA;
    let cases = [
        ("/api/matchups", format!("hero_id={other}"), text(matchups::matchups(&ctx, &scope, Some(other)))),
        (
            "/api/improvement",
            format!("hero_id={other}"),
            text(improvement::improvement_with_summary(&ctx, &scope, Some(other))),
        ),
        (
            "/api/recurring-players",
            format!("hero_id={other}"),
            text(recurring::recurring_players(&ctx, &scope, Some(other), Some(LOCAL_USER))),
        ),
        (
            "/api/trends",
            format!("hero_id={other}"),
            text(trends::trends(&ctx, &scope, "rolling", "week", window, Some(other))),
        ),
        ("/api/trends", "window_games=5".into(), text(trends::trends(&ctx, &scope, "rolling", "week", 5, None))),
        ("/api/trends", "mode=calendar".into(), text(trends::trends(&ctx, &scope, "calendar", "week", window, None))),
        (
            "/api/trends?mode=calendar",
            "granularity=month".into(),
            text(trends::trends(&ctx, &scope, "calendar", "month", window, None)),
        ),
        (
            "/api/matches/1000",
            format!("account_id={ENEMY}"),
            text(matches::match_detail(&ctx, A_MATCH, Some(ENEMY), Some(LOCAL_USER))),
        ),
    ];
    for (plain, parameter, expected) in cases {
        let path = format!("{plain}{}{parameter}", if plain.contains('?') { '&' } else { '?' });
        assert_eq!(read(&server, &path).as_deref(), Some(expected.as_str()), "{path}");
        assert_ne!(read(&server, plain).as_deref(), Some(expected.as_str()), "{parameter} changes nothing");
    }
}
