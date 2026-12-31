//! Steam login and server-side sessions.
//!
//! Steam speaks OpenID 2.0: we send the user to Steam, Steam sends them back with signed
//! `openid.*` parameters, and we ask Steam whether it really signed them. The answer names
//! the user's SteamID64, which becomes the same account id the importer uses.
//!
//! A session is a random token stored in the database. Writes also need a CSRF token: a
//! second cookie that the page copies into a header. Another site can make the browser
//! send our cookies, but can't read them to fill in the header.
//!
//! The login itself is tied to the browser that started it: a random `state` is kept in a
//! cookie and in the address Steam sends the user back to, and the two must match.

use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use ingest::accounts::{NewAccount, add_account, to_account_id};
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use tracker::time::to_iso;

use crate::{Error, Result};

const STEAM_OPENID_URL: &str = "https://steamcommunity.com/openid/login";
const OPENID_NS: &str = "http://specs.openid.net/auth/2.0";
const IDENTIFIER_SELECT: &str = "http://specs.openid.net/auth/2.0/identifier_select";
const STEAM_TIMEOUT: Duration = Duration::from_secs(10);

pub const SESSION_TTL: TimeDelta = TimeDelta::days(30);
/// How long a user may take to sign in at Steam.
pub const LOGIN_TTL: TimeDelta = TimeDelta::minutes(10);

static CLAIMED_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"steamcommunity\.com/openid/id/([0-9]+)").expect("valid regex"));

// ── The OpenID exchange ──────────────────────────────────────────────────────

/// Percent-encode a form value, with `+` for a space.
fn form_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn form_body(fields: &[(impl AsRef<str>, impl AsRef<str>)]) -> String {
    let pairs: Vec<String> = fields
        .iter()
        .map(|(key, value)| format!("{}={}", form_encode(key.as_ref()), form_encode(value.as_ref())))
        .collect();
    pairs.join("&")
}

/// Where to send the user to sign in. Steam returns them to `return_to`, and shows them
/// `realm` as the site they are signing in to.
pub fn login_redirect_url(return_to: &str, realm: &str) -> String {
    let query = form_body(&[
        ("openid.ns", OPENID_NS),
        ("openid.mode", "checkid_setup"),
        ("openid.return_to", return_to),
        ("openid.realm", realm),
        ("openid.identity", IDENTIFIER_SELECT),
        ("openid.claimed_id", IDENTIFIER_SELECT),
    ]);
    format!("{STEAM_OPENID_URL}?{query}")
}

/// Sends a form to Steam and returns the body of its answer. Tests pass their own.
pub type SteamPost = dyn Fn(&[(String, String)]) -> Result<String> + Send + Sync;

pub fn post_to_steam(form: &[(String, String)]) -> Result<String> {
    tracker::http::refuse_live_requests_in_tests(STEAM_OPENID_URL)
        .map_err(|e| Error::Internal(format!("Steam login check failed: {e}")))?;
    let unreachable = |e: ureq::Error| Error::Internal(format!("Steam login check failed: {e}"));
    ureq::post(STEAM_OPENID_URL)
        .config()
        .timeout_global(Some(STEAM_TIMEOUT))
        .user_agent(tracker::http::USER_AGENT)
        .build()
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send(form_body(form))
        .map_err(unreachable)?
        .body_mut()
        .read_to_string()
        .map_err(unreachable)
}

/// The account id Steam vouches for, or None if the callback can't be trusted.
/// `return_to` is the callback address this browser's login was started with.
///
/// Two checks come before asking Steam, because Steam only confirms its signature:
///
/// - `openid.signed` lists the fields the signature covers, and must include the two we
///   rely on. Otherwise a forger could leave `claimed_id` out of a validly signed answer,
///   put any SteamID there, and log in as anyone.
/// - `openid.return_to` must be exactly ours, so an answer that was signed for another site
///   or another browser's login can't be used here.
pub fn verify_callback(params: &BTreeMap<String, String>, return_to: &str, post: &SteamPost) -> Result<Option<i64>> {
    let param = |name: &str| params.get(name).map_or("", String::as_str);
    let signed: HashSet<&str> = param("openid.signed").split(',').collect();
    if !signed.contains("claimed_id") || !signed.contains("return_to") {
        return Ok(None);
    }
    if param("openid.return_to") != return_to {
        return Ok(None);
    }
    // Steam checks exactly what it sent, so every field goes back with only the mode changed.
    let mut form: BTreeMap<String, String> =
        params.iter().filter(|(key, _)| key.starts_with("openid.")).map(|(k, v)| (k.clone(), v.clone())).collect();
    form.insert("openid.mode".into(), "check_authentication".into());
    let form: Vec<(String, String)> = form.into_iter().collect();
    if !post(&form)?.contains("is_valid:true") {
        return Ok(None);
    }
    Ok(CLAIMED_ID.captures(param("openid.claimed_id")).and_then(|found| to_account_id(&found[1]).ok()))
}

// ── Users and sessions ───────────────────────────────────────────────────────

/// The user of a Steam account. The first login creates them and registers the account as
/// their own, so the worker starts importing its matches.
pub fn find_or_create_user(conn: &Connection, steam_account_id: i64, now: DateTime<Utc>) -> Result<i64> {
    let existing = conn
        .query_row("SELECT user_id FROM users WHERE steam_account_id = ?", [steam_account_id], |row| row.get(0))
        .optional()?;
    if let Some(user_id) = existing {
        return Ok(user_id);
    }
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO users(steam_account_id, created_at) VALUES (?, ?)",
        params![steam_account_id, to_iso(now)],
    )?;
    let user_id = tx.last_insert_rowid();
    add_account(&tx, steam_account_id, NewAccount { is_self: true, user_id, ..Default::default() }, now)?;
    tx.commit()?;
    Ok(user_id)
}

/// Open a session and return its token, the value of the cookie.
pub fn create_session(conn: &Connection, user_id: i64, now: DateTime<Utc>) -> Result<String> {
    let token = new_token();
    conn.execute(
        "INSERT INTO sessions(token, user_id, created_at, expires_at) VALUES (?, ?, ?, ?)",
        params![token, user_id, to_iso(now), to_iso(now + SESSION_TTL)],
    )?;
    Ok(token)
}

/// The user a token belongs to, or None if it is unknown or expired. Maintenance deletes
/// the expired ones, so that a read never has to wait for the write lock.
pub fn user_for_session(conn: &Connection, token: &str, now: DateTime<Utc>) -> Result<Option<i64>> {
    let user_id = conn
        .prepare_cached("SELECT user_id FROM sessions WHERE token = ? AND expires_at > ?")?
        .query_row([token, &to_iso(now)], |row| row.get(0))
        .optional()?;
    Ok(user_id)
}

pub fn delete_session(conn: &Connection, token: &str) -> Result<()> {
    conn.execute("DELETE FROM sessions WHERE token = ?", [token])?;
    Ok(())
}

// ── Tokens ───────────────────────────────────────────────────────────────────

/// A session or CSRF token: 32 bytes from the cryptographic generator, as cookie-safe text.
pub fn new_token() -> String {
    base64_url(&rand::random::<[u8; 32]>())
}

/// URL-safe base64 without padding (RFC 4648, section 5).
pub fn base64_url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        // Three bytes are 24 bits, which four characters carry 6 at a time. A short last
        // chunk is filled up with zero bits and needs one character more than its bytes.
        let bits = (0..3).fold(0, |bits, i| bits << 8 | u32::from(chunk.get(i).copied().unwrap_or(0)));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[(bits >> (18 - 6 * i) & 0x3f) as usize] as char);
        }
    }
    out
}

/// Compare two secrets in constant time: always reading to the end means the response
/// time doesn't tell an attacker how many leading characters were right.
pub fn same_secret(a: &str, b: &str) -> bool {
    let difference = a.bytes().zip(b.bytes()).fold(0, |diff, (x, y)| std::hint::black_box(diff | (x ^ y)));
    a.len() == b.len() && difference == 0
}
