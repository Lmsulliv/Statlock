//! Accounts: the viewer's own, adding and naming them, privacy, how complete their data
//! is, and the owner's Refresh.

use chrono::{DateTime, TimeDelta, Utc};
use ingest::accounts::{NewAccount, to_account_id};
use serde::Serialize;
use tracker::time::{parse_instant, to_iso};

use super::overview::maybe_request_discovery;
use super::ranks::{RankPoint, SeasonEntry, rank_timeline};
use crate::queries::accounts::{self as rows, ProgressCounts, SyncInfo, UserAccount};
use crate::{Ctx, Error, Result, queries};

/// How many accounts a user may link, their own included. Every account costs the worker
/// calls out of one shared request budget.
pub const MAX_ACCOUNTS_PER_USER: i64 = 10;

/// Steam's own names have at most 32 characters.
pub const MAX_NAME_CHARS: usize = 64;

/// How many accounts a user may name.
pub const MAX_NAMES_PER_USER: i64 = 1000;

/// How long after a press of Refresh, or after a completed sync, another press is refused.
/// Each press costs the worker one API call, so this caps it at 6 an hour per account. It
/// is longer than the worker takes to serve a request, and shorter than a match.
pub const REFRESH_COOLDOWN_S: i64 = 10 * 60;

// ── The viewer ───────────────────────────────────────────────────────────────

fn resolve_name(ctx: &Ctx<'_>, account_id: i64, user_id: Option<i64>) -> Result<String> {
    let names = queries::resolve_names(ctx.conn, &[account_id], user_id)?;
    Ok(queries::name_or_id(&names, account_id))
}

/// The user's accounts, under the names the rest of the app shows.
pub fn accounts(ctx: &Ctx<'_>, user_id: i64) -> Result<Vec<UserAccount>> {
    let mut accounts = rows::list_tracked_accounts(ctx.conn, user_id)?;
    let ids: Vec<i64> = accounts.iter().map(|account| account.account_id).collect();
    let names = queries::resolve_names(ctx.conn, &ids, Some(user_id))?;
    for account in &mut accounts {
        account.display_name = Some(queries::name_or_id(&names, account.account_id));
    }
    Ok(accounts)
}

/// Who the viewer is. All None for a visitor who isn't logged in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Me {
    pub user_id: Option<i64>,
    pub account_id: Option<i64>,
    pub display_name: Option<String>,
    /// None when the user has no Steam account to hide, so there is no switch to show.
    pub profile_private: Option<bool>,
}

pub fn me(ctx: &Ctx<'_>, user_id: i64) -> Result<Me> {
    let account_id = queries::resolve_self_account_id(ctx.conn, user_id)?;
    Ok(Me {
        user_id: Some(user_id),
        account_id,
        display_name: account_id.map(|id| resolve_name(ctx, id, Some(user_id))).transpose()?,
        profile_private: rows::profile_private_for_user(ctx.conn, user_id)?,
    })
}

/// Whether the viewer may change what all users share. With login on that is the one Steam
/// account named in the settings, and nobody without that setting. With login off it is
/// whoever may write at all.
pub fn is_admin(ctx: &Ctx<'_>) -> Result<bool> {
    if !ctx.config.auth_enabled() {
        return Ok(ctx.config.open_writes);
    }
    let (Some(admin), Some(user_id)) = (ctx.config.admin_account_id, ctx.user_id) else { return Ok(false) };
    Ok(rows::steam_account_id(ctx.conn, user_id)? == Some(admin))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProfilePrivacy {
    pub account_id: i64,
    pub private: bool,
}

/// Make a profile private or public again. Only the user whose Steam login is the account
/// may; having linked it is no proof of ownership.
pub fn set_profile_privacy(ctx: &Ctx<'_>, account_id: i64, private: bool, user_id: i64) -> Result<ProfilePrivacy> {
    if !rows::set_profile_private(ctx.conn, user_id, account_id, private)? {
        return Err(Error::Forbidden("Only the Steam account's owner can change its privacy.".into()));
    }
    Ok(ProfilePrivacy { account_id, private })
}

// ── The public profile ───────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlayerProfile {
    pub account_id: i64,
    pub display_name: String,
    pub current_rank: Option<RankPoint>,
    pub seasons: Vec<SeasonEntry>,
    /// Whether the account appears anywhere in our data, if only as someone's opponent.
    pub has_data: bool,
}

/// The header of /player/{id} and its link preview. Visitors and crawlers get this, so
/// it uses nobody's private labels and never writes.
pub fn player_profile(ctx: &Ctx<'_>, account_id: i64) -> Result<PlayerProfile> {
    let timeline = rank_timeline(ctx, account_id)?;
    let counts = rows::account_progress_counts(ctx.conn, account_id)?;
    Ok(PlayerProfile {
        account_id,
        display_name: resolve_name(ctx, account_id, None)?,
        current_rank: timeline.current_rank,
        seasons: timeline.seasons,
        has_data: counts.known > 0 || counts.analyzed > 0,
    })
}

// ── Adding and naming ────────────────────────────────────────────────────────

/// Link an account to a user and start tracking it. Nothing is fetched here: the worker
/// reads the list of tracked accounts and does that later. Adding an account the user
/// already has returns it unchanged and never counts against the cap.
pub fn add_account(ctx: &Ctx<'_>, identifier: &str, display_name: Option<&str>, user_id: i64) -> Result<UserAccount> {
    let account_id = to_account_id(identifier).map_err(|e| Error::BadRequest(e.to_string()))?;
    if !rows::owns_account(ctx.conn, user_id, account_id)?
        && rows::linked_account_count(ctx.conn, user_id)? >= MAX_ACCOUNTS_PER_USER
    {
        return Err(Error::Conflict(format!("Account limit reached ({MAX_ACCOUNTS_PER_USER} accounts per user).")));
    }
    let tx = ctx.conn.unchecked_transaction()?;
    // The name becomes this user's label and stays out of the tracking list, which is shared.
    ingest::accounts::add_account(&tx, account_id, NewAccount { user_id, ..Default::default() }, ctx.now)?;
    if let Some(name) = display_name.map(str::trim).filter(|name| !name.is_empty()) {
        save_label(&Ctx { conn: &tx, ..*ctx }, account_id, name, user_id)?;
    }
    tx.commit()?;
    let mut added = rows::get_tracked_account(ctx.conn, account_id, user_id)?
        .ok_or_else(|| Error::Internal(format!("account {account_id} is missing after it was added")))?;
    added.display_name = Some(resolve_name(ctx, account_id, Some(user_id))?);
    Ok(added)
}

fn save_label(ctx: &Ctx<'_>, account_id: i64, name: &str, user_id: i64) -> Result<()> {
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(Error::BadRequest(format!("A name can have at most {MAX_NAME_CHARS} characters.")));
    }
    if rows::other_label_count(ctx.conn, user_id, account_id)? >= MAX_NAMES_PER_USER {
        return Err(Error::Conflict(format!("Name limit reached ({MAX_NAMES_PER_USER} named accounts per user).")));
    }
    Ok(rows::set_label(ctx.conn, user_id, account_id, name, &to_iso(ctx.now))?)
}

/// An account and the name the user now sees for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccountName {
    pub account_id: i64,
    pub display_name: String,
}

/// Set the user's private label for any account, tracked or not: naming opponents and
/// teammates is the point.
pub fn set_account_name(ctx: &Ctx<'_>, account_id: i64, display_name: &str, user_id: i64) -> Result<AccountName> {
    save_label(ctx, account_id, display_name, user_id)?;
    Ok(AccountName { account_id, display_name: resolve_name(ctx, account_id, Some(user_id))? })
}

/// Remove the user's label, if there is one, and return the name that is left.
pub fn clear_account_name(ctx: &Ctx<'_>, account_id: i64, user_id: i64) -> Result<AccountName> {
    rows::delete_label(ctx.conn, user_id, account_id)?;
    Ok(AccountName { account_id, display_name: resolve_name(ctx, account_id, Some(user_id))? })
}

// ── Progress and coverage ────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccountProgress {
    pub account_id: i64,
    #[serde(flatten)]
    pub counts: ProgressCounts,
}

/// Polled while an import runs, and read when an idle account is reopened, so it also
/// asks the worker to check a stale account again.
pub fn account_progress(ctx: &Ctx<'_>, account_id: i64) -> Result<AccountProgress> {
    maybe_request_discovery(ctx, account_id)?;
    Ok(AccountProgress { account_id, counts: rows::account_progress_counts(ctx.conn, account_id)? })
}

/// What is going on with one known match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisState {
    Analyzed,
    Queued,
    WaitingUpstream,
    Unavailable,
    /// Nothing is going to analyze it for this account.
    NotQueued,
}

impl AnalysisState {
    /// The state of a match without metadata. `failed` is a retry in progress, so it
    /// reads as queued. The coverage counts and the recent matches both use this.
    pub fn of_queue_status(status: Option<&str>) -> Self {
        match status {
            Some("pending" | "backfill" | "failed") => AnalysisState::Queued,
            Some("deferred") => AnalysisState::WaitingUpstream,
            Some("unavailable") => AnalysisState::Unavailable,
            _ => AnalysisState::NotQueued,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AccountCoverage {
    pub account_id: i64,
    /// Whether the account's own history is discovered. If not, we know only the games it
    /// shared with tracked players.
    pub tracked: bool,
    /// Analyzed matches plus the four states below.
    pub known: i64,
    pub analyzed: i64,
    pub queued: i64,
    pub waiting_upstream: i64,
    pub unavailable: i64,
    pub not_queued: i64,
    pub complete: bool,
    /// None means never synced or untracked; it must not be shown as a time.
    pub last_synced_at: Option<String>,
    pub discovery_requested: bool,
}

/// How complete an account's data is, over all modes and eras. The public player page
/// reads this, so unlike `account_progress` it never files a discovery request.
pub fn account_coverage(ctx: &Ctx<'_>, account_id: i64) -> Result<AccountCoverage> {
    let counts = rows::account_coverage_counts(ctx.conn, account_id)?;
    let sync = rows::sync_info(ctx.conn, account_id)?;
    let in_state = |state: AnalysisState| -> i64 {
        let matching =
            |(status, _): &(&Option<String>, &i64)| AnalysisState::of_queue_status(status.as_deref()) == state;
        counts.unanalyzed_by_status.iter().filter(matching).map(|(_, n)| n).sum()
    };
    let known = counts.analyzed + counts.unanalyzed_by_status.values().sum::<i64>();
    Ok(AccountCoverage {
        account_id,
        tracked: queries::is_tracked(ctx.conn, account_id)?,
        known,
        analyzed: counts.analyzed,
        queued: in_state(AnalysisState::Queued),
        waiting_upstream: in_state(AnalysisState::WaitingUpstream),
        unavailable: in_state(AnalysisState::Unavailable),
        not_queued: in_state(AnalysisState::NotQueued),
        complete: known > 0 && known == counts.analyzed,
        last_synced_at: sync.last_synced_at,
        discovery_requested: sync.requested,
    })
}

// ── Refresh ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RefreshStatus {
    Queued,
    /// A request was already waiting, so this press filed nothing.
    AlreadyQueued,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Refresh {
    pub account_id: i64,
    pub status: RefreshStatus,
    pub requested_at: Option<String>,
}

/// Ask the worker to check the account soon. Like the automatic request this only files a
/// row for the worker, so the web server never calls the rate-limited API. It skips the
/// automatic one's 30-minute floor, which would block most presses right after a match,
/// and has its own shorter cooldown instead.
pub fn request_refresh(ctx: &Ctx<'_>, account_id: i64, user_id: i64) -> Result<Refresh> {
    if !rows::owns_account(ctx.conn, user_id, account_id)? {
        return Err(Error::Forbidden("You can only refresh accounts linked to your login.".into()));
    }
    let sync = rows::sync_info(ctx.conn, account_id)?;
    if sync.last_synced_at.is_none() {
        return Err(Error::Conflict(
            "This account hasn't been synced yet. Its first import starts automatically; \
             there's nothing to refresh yet."
                .into(),
        ));
    }
    check_refresh_cooldown(&sync, ctx.now)?;
    if sync.requested {
        return Ok(Refresh { account_id, status: RefreshStatus::AlreadyQueued, requested_at: None });
    }

    let stamp = to_iso(ctx.now);
    let cutoff = to_iso(ctx.now - TimeDelta::seconds(REFRESH_COOLDOWN_S));
    let tx = ctx.conn.unchecked_transaction()?;
    if !rows::stamp_refresh(&tx, account_id, &stamp, &cutoff)? {
        // Another press got in between our read and this write.
        drop(tx);
        check_refresh_cooldown(&rows::sync_info(ctx.conn, account_id)?, ctx.now)?;
        return Err(cooldown("Refresh already requested just now.", REFRESH_COOLDOWN_S as f64));
    }
    rows::file_discovery_request(&tx, account_id, &stamp)?;
    tx.commit()?;
    Ok(Refresh { account_id, status: RefreshStatus::Queued, requested_at: Some(stamp) })
}

/// Refuse when the last press or the last completed sync is too recent. The later of the
/// two is the reason given.
fn check_refresh_cooldown(sync: &SyncInfo, now: DateTime<Utc>) -> Result<()> {
    let pressed = sync.refresh_requested_at.as_deref().map(parse_instant).transpose()?;
    let synced = sync.last_synced_at.as_deref().map(parse_instant).transpose()?;
    let Some(latest) = pressed.max(synced) else { return Ok(()) };
    let elapsed = (now - latest).as_seconds_f64();
    let remaining = REFRESH_COOLDOWN_S as f64 - elapsed;
    if remaining <= 0.0 {
        return Ok(());
    }
    let ago = minutes_ago(elapsed);
    let reason = if pressed == Some(latest) {
        format!("Refresh already requested {ago}.")
    } else {
        format!("This account was checked {ago}.")
    };
    Err(cooldown(&reason, remaining))
}

/// The wait is rounded up, so the time we name is never too early.
fn cooldown(reason: &str, remaining_s: f64) -> Error {
    let minutes = (remaining_s / 60.0).ceil().max(1.0) as i64;
    let unit = if minutes == 1 { "minute" } else { "minutes" };
    Error::Cooldown {
        detail: format!("{reason} You can refresh again in {minutes} {unit}."),
        retry_after_s: remaining_s.ceil() as i64,
    }
}

fn minutes_ago(seconds: f64) -> String {
    match (seconds / 60.0).floor() as i64 {
        ..=0 => "just now".into(),
        1 => "1 minute ago".into(),
        n => format!("{n} minutes ago"),
    }
}
