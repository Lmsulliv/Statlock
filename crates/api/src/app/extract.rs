//! From a request to checked values. A bad or missing one is a 422 that names it.
//!
//! The login and privacy gates are here too, so a route can only get a user, a scope or
//! an account that has passed them.

use axum::body::Bytes;
use axum::extract::{Query, RawPathParams};
use axum::http::request::Parts;
use axum::http::{HeaderMap, header};
use ingest::accounts::DEFAULT_USER_ID;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::AppState;
use crate::scope::{
    CompareTo, DEFAULT_MIN_GAMES, DateWindow, FULL_BADGE_MAX, FULL_BADGE_MIN, GAME_MODE_NORMAL, Scope, parse_era_ids,
};
use crate::service::accounts::is_admin;
use crate::service::scoping::own_account_id;
use crate::{Ctx, Error, Result, auth, privacy};

pub const SESSION_COOKIE: &str = "session";
pub const CSRF_COOKIE: &str = "csrf";
pub const LOGIN_COOKIE: &str = "login_state";
const CSRF_HEADER: &str = "x-csrf-token";

/// The parts of a request the handlers read.
#[derive(Default)]
pub struct Input {
    path: Vec<(String, String)>,
    query: Vec<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
}

impl Input {
    pub fn new(path: &RawPathParams, parts: &Parts, body: Bytes) -> Self {
        Input {
            path: path.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect(),
            query: Query::try_from_uri(&parts.uri).map(|Query(pairs)| pairs).unwrap_or_default(),
            headers: parts.headers.clone(),
            body,
        }
    }

    /// Enough to know who is asking.
    pub fn headers_only(headers: HeaderMap) -> Self {
        Input { headers, ..Default::default() }
    }
}

/// One request being answered.
pub struct Call<'a> {
    pub ctx: Ctx<'a>,
    pub state: &'a AppState,
    pub input: &'a Input,
}

/// A whole number: spaces around it, a sign, single underscores between digits and a zero
/// fraction ("3.0") are fine. None also for one too large to be an id.
fn parse_int(text: &str) -> Option<i64> {
    let whole = match text.trim().split_once('.') {
        Some((whole, zeros)) if !zeros.is_empty() && zeros.bytes().all(|b| b == b'0') => whole,
        Some(_) => return None,
        None => text.trim(),
    };
    let digits = whole.strip_prefix(['+', '-']).unwrap_or(whole);
    let is_number = |group: &str| !group.is_empty() && group.bytes().all(|b| b.is_ascii_digit());
    if !digits.split('_').all(is_number) {
        return None;
    }
    whole.replace('_', "").parse().ok()
}

fn parse_bool(text: &str) -> Option<bool> {
    match text.to_ascii_lowercase().as_str() {
        "true" | "t" | "yes" | "y" | "on" | "1" => Some(true),
        "false" | "f" | "no" | "n" | "off" | "0" => Some(false),
        _ => None,
    }
}

fn checked<T>(name: &str, text: &str, expected: &str, parse: impl Fn(&str) -> Option<T>) -> Result<T> {
    parse(text).ok_or_else(|| Error::Invalid(format!("{name}: {text:?} is not {expected}")))
}

const A_WHOLE_NUMBER: &str = "a whole number";

// ── Parameters and body ──────────────────────────────────────────────────────

impl Call<'_> {
    /// A query parameter. Given twice, the last one counts.
    fn query(&self, name: &str) -> Option<&str> {
        self.input.query.iter().rev().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }

    /// All query parameters, for the login callback.
    pub fn query_pairs(&self) -> impl Iterator<Item = (String, String)> + '_ {
        self.input.query.iter().cloned()
    }

    fn optional<T>(&self, name: &str, expected: &str, parse: impl Fn(&str) -> Option<T>) -> Result<Option<T>> {
        self.query(name).map(|text| checked(name, text, expected, parse)).transpose()
    }

    pub fn optional_int(&self, name: &str) -> Result<Option<i64>> {
        self.optional(name, A_WHOLE_NUMBER, parse_int)
    }

    pub fn required_int(&self, name: &str) -> Result<i64> {
        self.optional_int(name)?.ok_or_else(|| Error::Invalid(format!("{name}: required")))
    }

    pub fn int_or(&self, name: &str, default: i64) -> Result<i64> {
        Ok(self.optional_int(name)?.unwrap_or(default))
    }

    pub fn bool_or(&self, name: &str, default: bool) -> Result<bool> {
        Ok(self.optional(name, "true or false", parse_bool)?.unwrap_or(default))
    }

    pub fn text_or<'s>(&'s self, name: &str, default: &'s str) -> &'s str {
        self.query(name).unwrap_or(default)
    }

    /// An id in the path.
    pub fn path_id(&self, name: &str) -> Result<i64> {
        let text = self.input.path.iter().find(|(key, _)| key == name).map_or("", |(_, value)| value.as_str());
        checked(name, text, A_WHOLE_NUMBER, parse_int)
    }

    /// The body, a JSON object. It must be labelled as JSON: another site's form can't
    /// send that label without the browser asking us first.
    pub fn body<T: DeserializeOwned>(&self) -> Result<T> {
        let invalid = |e: serde_json::Error| Error::Invalid(format!("body: {e}"));
        let labelled = self.header(header::CONTENT_TYPE.as_str()).map(|value| value.split(';').next().unwrap_or(""));
        if !labelled.is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json")) {
            return Err(Error::Invalid("body: Content-Type must be application/json".into()));
        }
        let fields: Map<String, Value> = serde_json::from_slice(&self.input.body).map_err(invalid)?;
        serde_json::from_value(Value::Object(fields)).map_err(invalid)
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.input.headers.get(name)?.to_str().ok()
    }

    /// Each cookie is decoded by itself, so an odd one that another program set for this
    /// host doesn't hide ours.
    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.input
            .headers
            .get_all(header::COOKIE)
            .iter()
            .flat_map(|line| line.as_bytes().split(|byte| *byte == b';'))
            .filter_map(|pair| std::str::from_utf8(pair).ok()?.split_once('='))
            .filter(|(key, _)| key.trim() == name)
            .map(|(_, value)| value.trim().trim_matches('"'))
            .next_back()
    }
}

// ── Who is asking ────────────────────────────────────────────────────────────

impl Call<'_> {
    /// The user this request's session belongs to, or None when nobody is logged in. With
    /// login off everyone is the default user. Handlers read it from `ctx.user_id`.
    pub fn find_user(&self) -> Result<Option<i64>> {
        if !self.ctx.config.auth_enabled() {
            return Ok(Some(DEFAULT_USER_ID));
        }
        match self.cookie(SESSION_COOKIE) {
            Some(token) if !token.is_empty() => auth::user_for_session(self.ctx.conn, token, self.ctx.now),
            _ => Ok(None),
        }
    }

    /// The gate in front of every write: the user it is for, or an error. It fails closed,
    /// so a deployment that forgot its settings refuses writes instead of letting every
    /// visitor write as the default user.
    pub fn require_user(&self) -> Result<i64> {
        // Browsers say where a request comes from. This also covers writes without a body
        // on a server without login, which no other check protects from another site's form.
        if self.header("sec-fetch-site").is_some_and(|site| !matches!(site, "same-origin" | "none")) {
            return Err(Error::Forbidden("Changes can only be made from this site's own pages.".into()));
        }
        if !self.ctx.config.auth_enabled() {
            if self.ctx.config.open_writes {
                return Ok(DEFAULT_USER_ID);
            }
            return Err(Error::Forbidden(
                "Writes are disabled: set DEADLOCK_BASE_URL to enable Steam login, \
                 or DEADLOCK_OPEN_WRITES=1 for a private single-user deploy."
                    .into(),
            ));
        }
        let user_id = self.ctx.user_id.ok_or_else(|| Error::Unauthorized("Login required.".into()))?;
        let cookie = self.cookie(CSRF_COOKIE).unwrap_or_default();
        let header = self.header(CSRF_HEADER).unwrap_or_default();
        if cookie.is_empty() || !auth::same_secret(cookie, header) {
            return Err(Error::Forbidden(
                "Your session looks stale (invalid or missing CSRF token). \
                 Reload the page and log in again."
                    .into(),
            ));
        }
        Ok(user_id)
    }

    /// The gate in front of what all users share.
    pub fn require_admin(&self) -> Result<i64> {
        let user_id = self.require_user()?;
        if !is_admin(&self.ctx)? {
            return Err(Error::Forbidden("Only this site's admin can change the eras.".into()));
        }
        Ok(user_id)
    }
}

// ── Which account may be read ────────────────────────────────────────────────

impl Call<'_> {
    fn require_visible(&self, account_id: Option<i64>) -> Result<()> {
        if privacy::is_hidden(&self.ctx, account_id, self.ctx.user_id)? {
            return Err(Error::NotFound(privacy::NOT_AVAILABLE.into()));
        }
        Ok(())
    }

    fn scope_params(&self) -> Result<Scope> {
        Scope {
            account_id: self.optional_int("account_id")?,
            era_ids: parse_era_ids(self.query("era_ids"))?,
            badge_min: self.int_or("badge_min", FULL_BADGE_MIN)?,
            badge_max: self.int_or("badge_max", FULL_BADGE_MAX)?,
            game_mode: self.text_or("game_mode", GAME_MODE_NORMAL).to_string(),
            date_window: self.optional(
                "date_window",
                &format!("one of {}", DateWindow::NAMES.join(", ")),
                DateWindow::parse,
            )?,
            compare_to: self.optional(
                "compare_to",
                &format!("one of {}", CompareTo::NAMES.join(", ")),
                CompareTo::parse,
            )?,
            ..Scope::default()
        }
        .validated()
    }

    /// The scope of a read about an account, refused when that account is private. Without
    /// an account_id the read serves the viewer's own account, so that is the one checked.
    pub fn visible_scope(&self) -> Result<Scope> {
        let scope = Scope {
            min_games: self.int_or("min_games", DEFAULT_MIN_GAMES)?,
            in_lane: self.bool_or("in_lane", false)?,
            ..self.scope_params()?
        };
        let served = match scope.account_id {
            Some(account_id) => Some(account_id),
            None => own_account_id(&self.ctx)?,
        };
        self.require_visible(served)?;
        Ok(scope)
    }

    /// The scope of a read that isn't about an account. A private account is dropped, not
    /// refused, so the answer is the one a visitor without an account gets and says
    /// nothing about it. A missing one stays missing.
    pub fn population_scope(&self) -> Result<Scope> {
        let mut scope = self.scope_params()?;
        if privacy::is_hidden(&self.ctx, scope.account_id, self.ctx.user_id)? {
            scope.account_id = None;
        }
        Ok(scope)
    }

    /// The account in the path, refused when it is private.
    pub fn visible_account(&self) -> Result<i64> {
        let account_id = self.path_id("account_id")?;
        self.require_visible(Some(account_id))?;
        Ok(account_id)
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_bool, parse_int};

    #[test]
    fn whole_numbers() {
        for (text, number) in
            [("5", 5), ("+5", 5), ("-3", -3), (" 5 ", 5), ("007", 7), ("1_000", 1000), ("1.0", 1), ("1.000", 1)]
        {
            assert_eq!(parse_int(text), Some(number), "{text:?}");
        }
        for text in [
            "",
            " ",
            "abc",
            "1.5",
            "1.",
            ".0",
            "1e3",
            "1__0",
            "_1",
            "1_",
            "--1",
            "+",
            "null",
            "١",
            "99999999999999999999",
        ] {
            assert_eq!(parse_int(text), None, "{text:?}");
        }
    }

    #[test]
    fn booleans() {
        for text in ["true", "True", "tRuE", "1", "yes", "Y", "t", "on"] {
            assert_eq!(parse_bool(text), Some(true), "{text:?}");
        }
        for text in ["false", "FALSE", "0", "no", "n", "f", "off"] {
            assert_eq!(parse_bool(text), Some(false), "{text:?}");
        }
        for text in ["", "2", "truee", " true"] {
            assert_eq!(parse_bool(text), None, "{text:?}");
        }
    }
}
