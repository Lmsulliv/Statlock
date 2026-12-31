//! Accounts: who tracks which, who owns and hides them, and how far ingestion has got.

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

type Rows<T> = rusqlite::Result<T>;

/// One of a user's accounts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UserAccount {
    pub account_id: i64,
    /// Filled in by `service`, because it depends on who is asking.
    pub display_name: Option<String>,
    pub is_self: bool,
}

fn user_account(row: &Row<'_>) -> Rows<UserAccount> {
    Ok(UserAccount { account_id: row.get(0)?, display_name: None, is_self: row.get(1)? })
}

/// The user's own account first, then by id.
pub fn list_tracked_accounts(conn: &Connection, user_id: i64) -> Rows<Vec<UserAccount>> {
    conn.prepare_cached(
        "SELECT account_id, is_self FROM user_accounts WHERE user_id = ? ORDER BY is_self DESC, account_id",
    )?
    .query_map([user_id], user_account)?
    .collect()
}

pub fn get_tracked_account(conn: &Connection, account_id: i64, user_id: i64) -> Rows<Option<UserAccount>> {
    conn.query_row(
        "SELECT account_id, is_self FROM user_accounts WHERE account_id = ? AND user_id = ?",
        [account_id, user_id],
        user_account,
    )
    .optional()
}

pub fn linked_account_count(conn: &Connection, user_id: i64) -> Rows<i64> {
    conn.query_row("SELECT COUNT(*) FROM user_accounts WHERE user_id = ?", [user_id], |row| row.get(0))
}

/// Whether the user has linked this account. Enough to refresh it, but no proof that it
/// is theirs: anyone can add any account.
pub fn owns_account(conn: &Connection, user_id: i64, account_id: i64) -> Rows<bool> {
    conn.prepare_cached("SELECT 1 FROM user_accounts WHERE user_id = ? AND account_id = ?")?
        .exists([user_id, account_id])
}

/// The Steam account the user logs in with. None for the local user, who has no login.
pub fn steam_account_id(conn: &Connection, user_id: i64) -> Rows<Option<i64>> {
    conn.query_row("SELECT steam_account_id FROM users WHERE user_id = ?", [user_id], |row| row.get(0))
        .optional()
        .map(Option::flatten)
}

// ── Labels ───────────────────────────────────────────────────────────────────

pub fn set_label(conn: &Connection, user_id: i64, account_id: i64, name: &str, updated_at: &str) -> Rows<()> {
    conn.execute(
        "INSERT INTO account_labels(user_id, account_id, display_name, updated_at)
         VALUES (?, ?, ?, ?)
         ON CONFLICT(user_id, account_id) DO UPDATE SET
           display_name = excluded.display_name, updated_at = excluded.updated_at",
        params![user_id, account_id, name, updated_at],
    )?;
    Ok(())
}

/// How many accounts the user has named, not counting this one.
pub fn other_label_count(conn: &Connection, user_id: i64, account_id: i64) -> Rows<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM account_labels WHERE user_id = ? AND account_id != ?",
        [user_id, account_id],
        |row| row.get(0),
    )
}

pub fn delete_label(conn: &Connection, user_id: i64, account_id: i64) -> Rows<()> {
    conn.execute("DELETE FROM account_labels WHERE user_id = ? AND account_id = ?", [user_id, account_id])?;
    Ok(())
}

// ── Privacy ──────────────────────────────────────────────────────────────────

/// The account's verified owner if they have made it private. None when it is public or
/// nobody has logged in as it.
pub fn private_owner_user_id(conn: &Connection, account_id: i64) -> Rows<Option<i64>> {
    conn.prepare_cached("SELECT user_id FROM users WHERE steam_account_id = ? AND profile_private = 1")?
        .query_row([account_id], |row| row.get(0))
        .optional()
}

/// The user's own privacy flag, or None when they have no Steam account to hide.
pub fn profile_private_for_user(conn: &Connection, user_id: i64) -> Rows<Option<bool>> {
    conn.query_row(
        "SELECT profile_private FROM users WHERE user_id = ? AND steam_account_id IS NOT NULL",
        [user_id],
        |row| row.get(0),
    )
    .optional()
}

/// Set the flag if the user is the account's verified owner. False, with nothing
/// written, for anyone else.
pub fn set_profile_private(conn: &Connection, user_id: i64, account_id: i64, private: bool) -> Rows<bool> {
    let changed = conn.execute(
        "UPDATE users SET profile_private = ? WHERE user_id = ? AND steam_account_id = ?",
        params![private, user_id, account_id],
    )?;
    Ok(changed > 0)
}

// ── Ingestion progress ───────────────────────────────────────────────────────

/// How far a fresh import has got.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProgressCounts {
    /// Matches known from discovery summaries.
    pub known: i64,
    /// Matches with full metadata.
    pub analyzed: i64,
    pub prioritized_pending: i64,
    pub backfill_pending: i64,
    pub deferred: i64,
    pub unavailable: i64,
}

/// The queue counts cover only matches this account discovered first. Every count reads
/// one index, because the page polls this.
pub fn account_progress_counts(conn: &Connection, account_id: i64) -> Rows<ProgressCounts> {
    let count = |sql: &str| conn.prepare_cached(sql)?.query_row([account_id], |row| row.get(0));
    let queued = |filter: &str| {
        count(&format!("SELECT COUNT(*) FROM fetch_queue WHERE discovered_for_account = ? AND {filter}"))
    };
    Ok(ProgressCounts {
        known: count("SELECT COUNT(*) FROM account_match_summaries WHERE account_id = ?")?,
        analyzed: count("SELECT COUNT(*) FROM match_players WHERE account_id = ?")?,
        prioritized_pending: queued("status = 'pending' AND priority > 0")?,
        backfill_pending: queued("status = 'backfill'")?,
        deferred: queued("status = 'deferred'")?,
        unavailable: queued("status = 'unavailable'")?,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverageCounts {
    pub analyzed: i64,
    /// Known but unanalyzed matches per fetch_queue status; None is a match that was
    /// never queued.
    pub unanalyzed_by_status: BTreeMap<Option<String>, i64>,
}

/// The queue row is found by match and not by who discovered it: a match first seen
/// through another account still belongs to this one's coverage.
pub fn account_coverage_counts(conn: &Connection, account_id: i64) -> Rows<CoverageCounts> {
    let analyzed =
        conn.query_row("SELECT COUNT(*) FROM match_players WHERE account_id = ?", [account_id], |row| row.get(0))?;
    let unanalyzed_by_status = conn
        .prepare_cached(
            "SELECT q.status, COUNT(*)
               FROM account_match_summaries s
               LEFT JOIN fetch_queue q ON q.match_id = s.match_id
              WHERE s.account_id = ?
                AND NOT EXISTS (SELECT 1 FROM match_players mp
                                 WHERE mp.account_id = s.account_id
                                   AND mp.match_id = s.match_id)
              GROUP BY q.status",
        )?
        .query_map([account_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Rows<_>>()?;
    Ok(CoverageCounts { analyzed, unanalyzed_by_status })
}

/// One account's discovery bookkeeping. An untracked account has none of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncInfo {
    pub last_synced_at: Option<String>,
    /// When an owner last pressed Refresh.
    pub refresh_requested_at: Option<String>,
    /// Whether a discovery request is waiting for the worker.
    pub requested: bool,
}

pub fn sync_info(conn: &Connection, account_id: i64) -> Rows<SyncInfo> {
    let requested =
        conn.prepare_cached("SELECT 1 FROM discovery_requests WHERE account_id = ?")?.exists([account_id])?;
    let times = conn
        .prepare_cached("SELECT last_synced_at, refresh_requested_at FROM sync_state WHERE account_id = ?")?
        .query_row([account_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let (last_synced_at, refresh_requested_at) = times.unwrap_or_default();
    Ok(SyncInfo { last_synced_at, refresh_requested_at, requested })
}

/// Ask the worker to check an account soon. Does nothing when a request is waiting.
pub fn file_discovery_request(conn: &Connection, account_id: i64, requested_at: &str) -> Rows<()> {
    conn.execute(
        "INSERT OR IGNORE INTO discovery_requests(account_id, requested_at) VALUES (?, ?)",
        params![account_id, requested_at],
    )?;
    Ok(())
}

/// Record a Refresh press unless there was one after `cutoff`. Checking and writing in
/// one statement means two presses at the same moment can't both pass.
pub fn stamp_refresh(conn: &Connection, account_id: i64, stamp: &str, cutoff: &str) -> Rows<bool> {
    let changed = conn.execute(
        "UPDATE sync_state SET refresh_requested_at = ?
          WHERE account_id = ?
            AND (refresh_requested_at IS NULL OR refresh_requested_at < ?)",
        params![stamp, account_id, cutoff],
    )?;
    Ok(changed > 0)
}
