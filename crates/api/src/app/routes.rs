//! Every API route, in one table: the router is built from it, and a test walks it to
//! prove that no read about an account skips the privacy gate.

use std::collections::BTreeMap;

use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use serde::{Deserialize, Serialize};
use stats::trends::TRENDS_WINDOW_DEFAULT;

use super::extract::{CSRF_COOKIE, Call, LOGIN_COOKIE, SESSION_COOKIE};
use super::json;
use crate::scope::Scope;
use crate::service::accounts::{self, Me};
use crate::service::{
    baseline_coverage, deaths, heroes, improvement, item_page, items, matches, matchups, metrics, overview, ranks,
    recurring, scoping, skill_order, tilt, trends,
};
use crate::{Error, Result, auth, privacy};

pub struct Route {
    pub method: Method,
    pub path: &'static str,
    pub access: Access,
}

/// What a request must pass before its handler runs, and so what the handler is given.
pub enum Access {
    /// Nothing. For what isn't about an account, or only about the viewer.
    Open(fn(&Call<'_>) -> Result<Response>),
    /// A read about the scope's account, refused when that is private.
    Scoped(fn(&Call<'_>, &Scope) -> Result<Response>),
    /// A read that isn't about an account: a private one in the scope is dropped.
    Population(fn(&Call<'_>, &Scope) -> Result<Response>),
    /// A read about the account in the path, refused when that is private.
    Account(fn(&Call<'_>, i64) -> Result<Response>),
    /// A write by the given user.
    Write(fn(&Call<'_>, i64) -> Result<Response>),
    /// A write to what all users share, by the site's admin.
    Admin(fn(&Call<'_>, i64) -> Result<Response>),
    /// Coming back from Steam. It waits for Steam's answer, so it has its own request slots.
    Login(fn(&Call<'_>) -> Result<Response>),
}

impl Access {
    pub(super) fn answer(&self, call: &Call<'_>) -> Result<Response> {
        match self {
            Access::Open(handler) | Access::Login(handler) => handler(call),
            Access::Scoped(handler) => handler(call, &call.visible_scope()?),
            Access::Population(handler) => handler(call, &call.population_scope()?),
            Access::Account(handler) => handler(call, call.visible_account()?),
            Access::Write(handler) => handler(call, call.require_user()?),
            Access::Admin(handler) => handler(call, call.require_admin()?),
        }
    }
}

const fn get(path: &'static str, access: Access) -> Route {
    Route { method: Method::GET, path, access }
}

const fn post(path: &'static str, access: Access) -> Route {
    Route { method: Method::POST, path, access }
}

const fn put(path: &'static str, access: Access) -> Route {
    Route { method: Method::PUT, path, access }
}

const fn delete(path: &'static str, access: Access) -> Route {
    Route { method: Method::DELETE, path, access }
}

use Access::{Account, Admin, Login, Open, Population, Scoped, Write};

pub static ROUTES: &[Route] = &[
    // Matchups and items
    get("/api/matchups", Scoped(|c, scope| json(matchups::matchups(&c.ctx, scope, c.optional_int("hero_id")?)?))),
    get("/api/matchups/{enemy_hero_id}/games", Scoped(matchup_games)),
    get("/api/items", Scoped(|c, scope| json(items::items(&c.ctx, scope, c.required_int("hero_id")?)?))),
    get(
        "/api/popular-items",
        Scoped(|c, scope| json(items::popular_items(&c.ctx, scope, c.required_int("hero_id")?)?)),
    ),
    get("/api/item-list", Open(|c| json(items::item_list(&c.ctx)?))),
    get(
        "/api/items/{item_id}",
        Population(|c, scope| item(item_page::item_page(&c.ctx, scope, c.path_id("item_id")?)?)),
    ),
    get(
        "/api/items/{item_id}/use",
        Scoped(|c, scope| item(item_page::item_use(&c.ctx, scope, c.path_id("item_id")?)?)),
    ),
    // Heroes and performance
    get(
        "/api/hero-skill-order",
        Scoped(|c, scope| json(skill_order::hero_skill_order(&c.ctx, scope, c.required_int("hero_id")?)?)),
    ),
    get("/api/heroes", Scoped(|c, scope| json(heroes::played_heroes(&c.ctx, scope)?))),
    get("/api/hero-records", Scoped(|c, scope| json(heroes::hero_records(&c.ctx, scope)?))),
    get("/api/performance", Scoped(|c, scope| json(metrics::performance(&c.ctx, scope)?))),
    get("/api/laning", Scoped(|c, scope| json(metrics::laning(&c.ctx, scope)?))),
    get("/api/trends", Scoped(performance_trends)),
    get("/api/death-patterns", Scoped(|c, scope| json(deaths::death_patterns(&c.ctx, scope)?))),
    get(
        "/api/improvement",
        Scoped(|c, scope| json(improvement::improvement_with_summary(&c.ctx, scope, c.optional_int("hero_id")?)?)),
    ),
    get("/api/tilt", Scoped(|c, scope| json(tilt::tilt(&c.ctx, scope)?))),
    get("/api/recurring-players", Scoped(recurring_players)),
    // The scope itself
    get("/api/scope-window", Scoped(|c, scope| json(scoping::scope_window(&c.ctx, scope)?))),
    get("/api/baseline-coverage", Scoped(|c, scope| json(baseline_coverage::baseline_coverage(&c.ctx, scope)?))),
    get("/api/scope-comparison", Scoped(|c, scope| json(scoping::scope_comparison(&c.ctx, scope)?))),
    get("/api/ranks", Population(|c, scope| json(ranks::ranks(&c.ctx, scope)?))),
    // Overview and matches
    get("/api/overview", Scoped(|c, scope| json(overview::overview(&c.ctx, scope, c.bool_or("nudge", true)?)?))),
    get("/api/matches/{match_id}", Open(match_detail)),
    get("/api/sync-status", Open(|c| json(overview::sync_status(&c.ctx)?))),
    // Accounts
    get("/api/accounts", Open(viewer_accounts)),
    post("/api/accounts", Write(add_account)),
    put("/api/accounts/{account_id}/name", Write(set_name)),
    delete(
        "/api/accounts/{account_id}/name",
        Write(|c, user_id| json(accounts::clear_account_name(&c.ctx, c.path_id("account_id")?, user_id)?)),
    ),
    put("/api/accounts/{account_id}/privacy", Write(set_privacy)),
    get("/api/accounts/{account_id}/progress", Account(|c, id| json(accounts::account_progress(&c.ctx, id)?))),
    post("/api/accounts/{account_id}/refresh", Write(refresh)),
    get("/api/players/{account_id}/profile", Account(|c, id| json(accounts::player_profile(&c.ctx, id)?))),
    get("/api/players/{account_id}/coverage", Account(|c, id| json(accounts::account_coverage(&c.ctx, id)?))),
    // Eras. All users share them, so only the admin changes them.
    get("/api/eras", Open(|c| json(overview::eras(&c.ctx)?))),
    post(
        "/api/eras/candidates/{candidate_id}/confirm",
        Admin(|c, _| json(overview::confirm_candidate(&c.ctx, c.path_id("candidate_id")?)?)),
    ),
    post(
        "/api/eras/candidates/{candidate_id}/dismiss",
        Admin(|c, _| json(overview::dismiss_candidate(&c.ctx, c.path_id("candidate_id")?)?)),
    ),
    // Login
    get("/api/auth/login", Open(login)),
    get("/api/auth/callback", Login(login_callback)),
    post("/api/auth/logout", Write(logout)),
    get("/api/auth/me", Open(who_am_i)),
];

/// 202: we have noted it, and the worker does the work later.
fn accepted(body: impl Serialize) -> Result<Response> {
    let mut response = json(body)?;
    *response.status_mut() = StatusCode::ACCEPTED;
    Ok(response)
}

// ── Reads ────────────────────────────────────────────────────────────────────

fn matchup_games(c: &Call<'_>, scope: &Scope) -> Result<Response> {
    let (enemy_hero_id, hero_id) = (c.path_id("enemy_hero_id")?, c.required_int("hero_id")?);
    json(matchups::matchup_games(&c.ctx, scope, hero_id, enemy_hero_id)?)
}

fn item(found: Option<impl Serialize>) -> Result<Response> {
    json(found.ok_or_else(|| Error::NotFound("Item not found".into()))?)
}

fn performance_trends(c: &Call<'_>, scope: &Scope) -> Result<Response> {
    let window_games = c.int_or("window_games", TRENDS_WINDOW_DEFAULT)?;
    let hero_id = c.optional_int("hero_id")?;
    let (mode, granularity) = (c.text_or("mode", "rolling"), c.text_or("granularity", "week"));
    json(trends::trends(&c.ctx, scope, mode, granularity, window_games, hero_id)?)
}

fn recurring_players(c: &Call<'_>, scope: &Scope) -> Result<Response> {
    json(recurring::recurring_players(&c.ctx, scope, c.optional_int("hero_id")?, c.ctx.user_id)?)
}

/// One match is not about one account: `account_id` only picks whose side is shown, and
/// the full roster is public by decision (presentation-spec).
fn match_detail(c: &Call<'_>) -> Result<Response> {
    let (match_id, account_id) = (c.path_id("match_id")?, c.optional_int("account_id")?);
    let found = matches::match_detail(&c.ctx, match_id, account_id, c.ctx.user_id)?;
    json(found.ok_or_else(|| Error::NotFound("Match not found".into()))?)
}

fn viewer_accounts(c: &Call<'_>) -> Result<Response> {
    match c.ctx.user_id {
        Some(user_id) => json(accounts::accounts(&c.ctx, user_id)?),
        None => json([(); 0]),
    }
}

// ── Writes ───────────────────────────────────────────────────────────────────

/// An account id, a SteamID64 or a profile link; `add_account` works out which.
#[derive(Deserialize)]
#[serde(untagged)]
enum Identifier {
    Number(i64),
    Text(String),
}

#[derive(Deserialize)]
struct AddAccountBody {
    account_id: Identifier,
    display_name: Option<String>,
}

fn add_account(c: &Call<'_>, user_id: i64) -> Result<Response> {
    let body: AddAccountBody = c.body()?;
    let identifier = match body.account_id {
        Identifier::Number(number) => number.to_string(),
        Identifier::Text(text) => text,
    };
    accepted(accounts::add_account(&c.ctx, &identifier, body.display_name.as_deref(), user_id)?)
}

#[derive(Deserialize)]
struct SetNameBody {
    display_name: String,
}

fn set_name(c: &Call<'_>, user_id: i64) -> Result<Response> {
    let account_id = c.path_id("account_id")?;
    let body: SetNameBody = c.body()?;
    let name = body.display_name.trim();
    if name.is_empty() {
        return Err(Error::BadRequest("display_name must not be empty".into()));
    }
    json(accounts::set_account_name(&c.ctx, account_id, name, user_id)?)
}

#[derive(Deserialize)]
struct SetPrivacyBody {
    private: bool,
}

fn set_privacy(c: &Call<'_>, user_id: i64) -> Result<Response> {
    let account_id = c.path_id("account_id")?;
    let body: SetPrivacyBody = c.body()?;
    json(accounts::set_profile_privacy(&c.ctx, account_id, body.private, user_id)?)
}

/// The privacy gate comes before the ownership and cooldown checks, whose messages would
/// tell someone who merely linked a private account when it last synced.
fn refresh(c: &Call<'_>, user_id: i64) -> Result<Response> {
    accepted(accounts::request_refresh(&c.ctx, c.visible_account()?, user_id)?)
}

// ── Login ────────────────────────────────────────────────────────────────────

/// The only paths that need the login cookie.
const LOGIN_PATH: &str = "/api/auth";

/// The public address. Without one there is no login, and these routes don't exist.
fn base_url<'a>(c: &Call<'a>) -> Result<&'a str> {
    c.ctx.config.base_url.as_deref().ok_or_else(|| Error::NotFound("Authentication is not enabled.".into()))
}

/// Our callback's address for the login with this `state`.
fn callback_url(base: &str, state: &str) -> String {
    format!("{base}/api/auth/callback?state={state}")
}

/// Send the user to Steam, and remember in a cookie that this browser started the login.
fn login(c: &Call<'_>) -> Result<Response> {
    let base = base_url(c)?;
    let state = auth::new_token();
    let url = auth::login_redirect_url(&callback_url(base, &state), &format!("{base}/"));
    let mut response = Redirect::temporary(&url).into_response();
    let max_age = auth::LOGIN_TTL.num_seconds();
    let secure = secure_attribute(base);
    let attributes = format!("HttpOnly; Max-Age={max_age}; Path={LOGIN_PATH}; SameSite=lax{secure}");
    set_cookie(&mut response, &format!("{LOGIN_COOKIE}={state}; {attributes}"))?;
    Ok(response)
}

/// Steam sends the user back here. Sets the session cookie, which scripts can't read, and
/// the CSRF cookie, which the page must read to copy into its writes.
fn login_callback(c: &Call<'_>) -> Result<Response> {
    let base = base_url(c)?;
    let state = c.cookie(LOGIN_COOKIE).filter(|state| !state.is_empty()).ok_or_else(|| {
        Error::BadRequest("This login was not started in this browser, or took too long. Please log in again.".into())
    })?;
    let params: BTreeMap<String, String> = c.query_pairs().collect();
    let account_id = auth::verify_callback(&params, &callback_url(base, state), &*c.state.post_to_steam)?
        .ok_or_else(|| Error::BadRequest("Steam login could not be verified.".into()))?;
    let user_id = auth::find_or_create_user(c.ctx.conn, account_id, c.ctx.now)?;
    let session = auth::create_session(c.ctx.conn, user_id, c.ctx.now)?;

    let secure = secure_attribute(base);
    let max_age = auth::SESSION_TTL.num_seconds();
    let shared = format!("Max-Age={max_age}; Path=/; SameSite=lax{secure}");
    let mut response = Redirect::to(&format!("{base}/")).into_response();
    set_cookie(&mut response, &format!("{SESSION_COOKIE}={session}; HttpOnly; {shared}"))?;
    set_cookie(&mut response, &format!("{CSRF_COOKIE}={}; {shared}", auth::new_token()))?;
    set_cookie(&mut response, &format!("{LOGIN_COOKIE}=\"\"; Max-Age=0; Path={LOGIN_PATH}; SameSite=lax"))?;
    Ok(response)
}

/// Keeps cookies off unencrypted connections. A local test deployment has only those.
fn secure_attribute(base: &str) -> &'static str {
    if base.starts_with("https") { "; Secure" } else { "" }
}

fn set_cookie(response: &mut Response, cookie: &str) -> Result<()> {
    let value = HeaderValue::from_str(cookie).map_err(|e| Error::Internal(format!("bad cookie: {e}")))?;
    response.headers_mut().append(header::SET_COOKIE, value);
    Ok(())
}

fn logout(c: &Call<'_>, _user_id: i64) -> Result<Response> {
    if let Some(token) = c.cookie(SESSION_COOKIE) {
        auth::delete_session(c.ctx.conn, token)?;
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    for name in [SESSION_COOKIE, CSRF_COOKIE] {
        set_cookie(&mut response, &format!("{name}=\"\"; Max-Age=0; Path=/; SameSite=lax"))?;
    }
    Ok(response)
}

#[derive(Serialize)]
struct Viewer {
    /// Whether login exists here at all; the page hides its login button without it.
    auth_enabled: bool,
    authenticated: bool,
    demo_account_id: Option<i64>,
    /// Whether the viewer may change the eras.
    is_admin: bool,
    #[serde(flatten)]
    me: Me,
}

fn who_am_i(c: &Call<'_>) -> Result<Response> {
    let viewer = c.ctx.user_id;
    let auth_enabled = c.ctx.config.auth_enabled();
    let demo = c.ctx.config.demo_account_id;
    // A demo account that went private isn't advertised: its link would lead nowhere.
    let demo_account_id = if privacy::is_hidden(&c.ctx, demo, viewer)? { None } else { demo };
    let me = viewer.map(|user_id| accounts::me(&c.ctx, user_id)).transpose()?.unwrap_or_default();
    let is_admin = accounts::is_admin(&c.ctx)?;
    json(Viewer { auth_enabled, authenticated: auth_enabled && viewer.is_some(), demo_account_id, is_admin, me })
}
