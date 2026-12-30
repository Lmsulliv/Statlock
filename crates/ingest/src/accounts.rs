//! Account ids: normalizing what people paste, and registering tracked accounts.
//!
//! Everything becomes the 32-bit account id before it touches the API, because
//! deadlock-api accepting a SteamID64 is undocumented behavior (docs/api-findings.md).

use std::sync::LazyLock;

use chrono::{DateTime, Utc};
use regex::Regex;
use rusqlite::Connection;
use tracker::time::to_iso;

/// The local user, seeded by migration 011. With login off, every read and write
/// belongs to this one user.
pub const DEFAULT_USER_ID: i64 = 1;

pub const STEAMID64_OFFSET: i64 = 76561197960265728;

static PROFILE_URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"steamcommunity\.com/profiles/([0-9]+)").expect("valid regex"));

/// What was pasted is not an account. The message is shown to the user as it is.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AccountIdError {
    #[error(
        "Vanity URLs (steamcommunity.com/id/...) can't be resolved offline. \
         Open the profile and copy the /profiles/<number> URL, or paste the \
         SteamID64 / friend ID directly."
    )]
    VanityUrl,
    #[error("Not a recognizable account ID, SteamID64, or profile URL: '{0}'")]
    Unrecognized(String),
    #[error("Account ID must be positive: '{0}'")]
    NotPositive(String),
}

/// Normalize an account id, SteamID64 or profile URL to a 32-bit account id.
pub fn to_account_id(value: &str) -> Result<i64, AccountIdError> {
    let text = value.trim().trim_end_matches('/');
    if text.contains("steamcommunity.com/id/") {
        return Err(AccountIdError::VanityUrl);
    }
    let digits = PROFILE_URL.captures(text).map_or(text, |found| found.get(1).map_or(text, |m| m.as_str()));
    let unrecognized = || AccountIdError::Unrecognized(value.to_string());
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(unrecognized());
    }
    let number: i64 = digits.parse().map_err(|_| unrecognized())?;
    let account_id = if number >= STEAMID64_OFFSET { number - STEAMID64_OFFSET } else { number };
    // 0 is what the API calls every anonymized player, so it is nobody's account.
    if account_id <= 0 {
        return Err(AccountIdError::NotPositive(value.to_string()));
    }
    if account_id > i64::from(u32::MAX) {
        return Err(unrecognized());
    }
    Ok(account_id)
}

/// The inverse of `to_account_id`.
pub fn to_steamid64(account_id: i64) -> i64 {
    account_id + STEAMID64_OFFSET
}

/// Who an account is registered for, and how.
#[derive(Debug, Clone, Copy)]
pub struct NewAccount<'a> {
    pub display_name: Option<&'a str>,
    pub is_self: bool,
    pub user_id: i64,
}

impl Default for NewAccount<'_> {
    fn default() -> Self {
        NewAccount { display_name: None, is_self: false, user_id: DEFAULT_USER_ID }
    }
}

/// Register a tracked account and link it to a user. `tracked_accounts` is the global
/// ingestion list; `user_accounts` is the per-user link and holds the is_self flag.
/// Idempotent: adding it again changes nothing. Commits, or joins an open transaction.
pub fn add_account(
    conn: &Connection,
    account_id: i64,
    options: NewAccount<'_>,
    now: DateTime<Utc>,
) -> rusqlite::Result<()> {
    let added_at = to_iso(now);
    let insert = |conn: &Connection| -> rusqlite::Result<()> {
        conn.execute(
            "INSERT OR IGNORE INTO tracked_accounts(account_id, display_name, is_self, added_at)
             VALUES (?, ?, ?, ?)",
            (account_id, options.display_name, options.is_self, &added_at),
        )?;
        conn.execute(
            "INSERT OR IGNORE INTO user_accounts(user_id, account_id, is_self, added_at)
             VALUES (?, ?, ?, ?)",
            (options.user_id, account_id, options.is_self, &added_at),
        )?;
        conn.execute("INSERT OR IGNORE INTO sync_state(account_id) VALUES (?)", [account_id])?;
        Ok(())
    };
    if !conn.is_autocommit() {
        return insert(conn);
    }
    let tx = conn.unchecked_transaction()?;
    insert(&tx)?;
    tx.commit()
}
