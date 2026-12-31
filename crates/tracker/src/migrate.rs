//! Database migration: apply pending schema steps and advance `user_version`.
//!
//! `PRAGMA user_version` is SQLite's built-in integer slot for schema versioning.
//! Migrations are an ordered list of SQL files; a database at version N gets every
//! step after the Nth, in order. Running it again is a no-op (idempotent: doing it
//! twice has the same effect as doing it once), so it is safe on every startup, and in
//! two processes at once. Each step is one transaction, so the scripts must not contain
//! BEGIN or COMMIT.
//!
//! The SQL is compiled into the binary, so a deployed server needs no db/ folder.

use std::time::Duration;

use rusqlite::{Connection, Transaction, TransactionBehavior};

use crate::db::BUSY_TIMEOUT;

/// Step k (0-based) upgrades a database from user_version k to k + 1.
pub const STEPS: &[(&str, &str)] = &[
    ("schema.sql", include_str!("../../../db/schema.sql")),
    ("002_ingest_worker.sql", include_str!("../../../db/migrations/002_ingest_worker.sql")),
    ("003_ranks_and_same_lane.sql", include_str!("../../../db/migrations/003_ranks_and_same_lane.sql")),
    ("004_baseline_refresh_state.sql", include_str!("../../../db/migrations/004_baseline_refresh_state.sql")),
    ("005_player_slot.sql", include_str!("../../../db/migrations/005_player_slot.sql")),
    ("006_kill_events.sql", include_str!("../../../db/migrations/006_kill_events.sql")),
    ("007_deferred_status.sql", include_str!("../../../db/migrations/007_deferred_status.sql")),
    ("008_steam_personas.sql", include_str!("../../../db/migrations/008_steam_personas.sql")),
    ("009_account_labels.sql", include_str!("../../../db/migrations/009_account_labels.sql")),
    ("010_laning_stats.sql", include_str!("../../../db/migrations/010_laning_stats.sql")),
    ("011_per_user_identity.sql", include_str!("../../../db/migrations/011_per_user_identity.sql")),
    ("012_auth.sql", include_str!("../../../db/migrations/012_auth.sql")),
    ("013_curated_eras.sql", include_str!("../../../db/migrations/013_curated_eras.sql")),
    ("014_rank_history_time.sql", include_str!("../../../db/migrations/014_rank_history_time.sql")),
    ("015_damage_taken.sql", include_str!("../../../db/migrations/015_damage_taken.sql")),
    ("016_fetch_queue_drain_index.sql", include_str!("../../../db/migrations/016_fetch_queue_drain_index.sql")),
    ("017_account_match_summaries.sql", include_str!("../../../db/migrations/017_account_match_summaries.sql")),
    ("018_drain_priority.sql", include_str!("../../../db/migrations/018_drain_priority.sql")),
    ("019_account_matches_view.sql", include_str!("../../../db/migrations/019_account_matches_view.sql")),
    ("020_discovery_cadence.sql", include_str!("../../../db/migrations/020_discovery_cadence.sql")),
    ("021_ability_events.sql", include_str!("../../../db/migrations/021_ability_events.sql")),
    ("022_ranked_seasons.sql", include_str!("../../../db/migrations/022_ranked_seasons.sql")),
    ("023_manual_refresh.sql", include_str!("../../../db/migrations/023_manual_refresh.sql")),
    ("024_profile_privacy.sql", include_str!("../../../db/migrations/024_profile_privacy.sql")),
    ("025_baseline_fetch_failures.sql", include_str!("../../../db/migrations/025_baseline_fetch_failures.sql")),
    ("026_item_reference.sql", include_str!("../../../db/migrations/026_item_reference.sql")),
    ("027_overall_matchup_refetch.sql", include_str!("../../../db/migrations/027_overall_matchup_refetch.sql")),
    ("028_era_first_baselines.sql", include_str!("../../../db/migrations/028_era_first_baselines.sql")),
];

pub fn schema_version(conn: &Connection) -> rusqlite::Result<usize> {
    conn.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0)).map(|v| v as usize)
}

/// How long to wait for another process to finish a step. Rebuilding a large table takes
/// far longer than the ordinary busy timeout.
const STEP_WAIT: Duration = Duration::from_secs(120);

#[derive(Debug, thiserror::Error)]
pub enum MigrateError {
    #[error(transparent)]
    Db(#[from] rusqlite::Error),
    #[error("{step}: {count} rows break a foreign key, the first in {table}; the step was undone")]
    ForeignKeys { step: &'static str, table: String, count: usize },
}

/// Apply every pending step. Returns the names of the files applied, oldest first.
pub fn migrate(conn: &Connection) -> Result<Vec<&'static str>, MigrateError> {
    migrate_to(conn, STEPS.len())
}

/// Apply steps up to `target` only. Tests use it to stand on an older schema.
pub fn migrate_to(conn: &Connection, target: usize) -> Result<Vec<&'static str>, MigrateError> {
    conn.busy_timeout(STEP_WAIT)?;
    let applied = apply_pending(conn, target);
    conn.busy_timeout(BUSY_TIMEOUT)?;
    applied
}

fn apply_pending(conn: &Connection, target: usize) -> Result<Vec<&'static str>, MigrateError> {
    let mut applied = Vec::new();
    loop {
        let done = schema_version(conn)?;
        let Some((name, sql)) = STEPS.iter().take(target).nth(done) else { return Ok(applied) };
        // SQLite ignores this pragma inside a transaction, so a script that asks for it
        // needs it set out here.
        let rebuilds_tables = sql.contains("PRAGMA foreign_keys = OFF");
        if rebuilds_tables {
            conn.pragma_update(None, "foreign_keys", false)?;
        }
        let outcome = apply_step(conn, done, name, sql, rebuilds_tables);
        if rebuilds_tables {
            conn.pragma_update(None, "foreign_keys", true)?;
        }
        if outcome? {
            tracing::debug!("migrated to schema version {} ({name})", done + 1);
            applied.push(*name);
        }
    }
}

/// Run one step and record it in one transaction, so an interrupted step leaves nothing
/// behind. False when another process applied it while this one waited for the lock.
fn apply_step(
    conn: &Connection,
    done: usize,
    name: &'static str,
    sql: &str,
    check_foreign_keys: bool,
) -> Result<bool, MigrateError> {
    // Immediate takes the write lock up front, so the version read next can't change.
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    if schema_version(&tx)? != done {
        return Ok(false);
    }
    tx.execute_batch(sql)?;
    if check_foreign_keys {
        refuse_broken_foreign_keys(&tx, name)?;
    }
    tx.pragma_update(None, "user_version", (done + 1) as i64)?;
    tx.commit()?;
    Ok(true)
}

fn refuse_broken_foreign_keys(conn: &Connection, step: &'static str) -> Result<(), MigrateError> {
    let tables: Vec<String> =
        conn.prepare("PRAGMA foreign_key_check")?.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
    match tables.first() {
        Some(table) => Err(MigrateError::ForeignKeys { step, table: table.clone(), count: tables.len() }),
        None => Ok(()),
    }
}
