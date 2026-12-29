//! Rank over time, from the match history that discovery already fetches.
//!
//! Every Ranked game carries `ranked_display_badge`, the account's rank after it, as
//! tier * 10 + subtier (docs/api-findings.md, "Ranked seasons and rank systems").
//! Calibration games carry 0 and Standard games null, so neither gives a row.
//!
//! Rows from before Ranked seasons came from an endpoint that is gone. They cannot be
//! derived again, so nothing here touches a match that has no badge.

use rusqlite::Connection;
use serde_json::Value;

use crate::Result;
use crate::parse::{int, start_time_iso};

const RANKED_MATCH_MODE: i64 = 4;

/// Write a rank row for each Ranked game in a match history; returns how many. It does
/// not commit: the rows belong in the transaction of the discovery that fetched them.
pub fn upsert_ranks_from_history(conn: &Connection, account_id: i64, history: &[Value]) -> Result<usize> {
    let mut upsert = conn.prepare_cached(
        "INSERT INTO account_rank_history(account_id, match_id, badge, recorded_at)
         VALUES (?, ?, ?, ?)
         ON CONFLICT(account_id, match_id) DO UPDATE SET
           badge       = excluded.badge,
           recorded_at = excluded.recorded_at",
    )?;
    let mut written = 0;
    for game in history {
        let Some((match_id, badge)) = ranked_game(game) else { continue };
        let Some(recorded_at) = start_time_iso(game) else {
            tracing::warn!("ranks: account {account_id} match {match_id} bad start_time; skipping rank row");
            continue;
        };
        upsert.execute((account_id, match_id, badge, recorded_at))?;
        written += 1;
    }
    Ok(written)
}

/// (match id, badge) of a Ranked game that has a rank.
fn ranked_game(game: &Value) -> Option<(i64, i64)> {
    if int(game, "match_mode") != Some(RANKED_MATCH_MODE) {
        return None;
    }
    let badge = int(game, "ranked_display_badge").filter(|badge| *badge > 0)?;
    Some((int(game, "match_id")?, badge))
}
