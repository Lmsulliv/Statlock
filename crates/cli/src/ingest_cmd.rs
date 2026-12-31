//! `statlock ingest`: run the worker, look at its queue, and tidy its archive.

use std::io::Write;
use std::path::PathBuf;

use clap::{Args, Subcommand};
use ingest::accounts::{NewAccount, add_account, to_account_id};
use ingest::maintenance::archive::{
    BATCH_SIZE, compress_legacy_raw_json, compress_response_archive, prune_metadata_archive,
};
use ingest::maintenance::{queue_counts, queue_depth};
use ingest::reprocess::reprocess_archive;
use ingest::runner::{run_daemon, run_once};
use rusqlite::{Connection, OptionalExtension};
use tracker::config::Config;
use tracker::http::Client;
use tracker::time::Clock;

use crate::CliResult;
use crate::db_cmd::open_migrated;
use crate::signals::exit_on_signal;

#[derive(Args)]
pub struct IngestArgs {
    /// Path to the SQLite database [default: $DEADLOCK_DB, else data/tracker.db]
    #[arg(long)]
    pub db: Option<PathBuf>,
    #[command(subcommand)]
    pub command: IngestCommand,
}

#[derive(Subcommand)]
pub enum IngestCommand {
    /// Maintenance if due, discovery, drain and baselines once, then exit
    RunOnce,
    /// Run all three loops until stopped
    RunDaemon,
    /// Print queue depth and counts by status
    Status,
    /// Track a new account
    AddAccount {
        /// Account ID, SteamID64, or profile URL
        identifier: String,
        /// Display name
        #[arg(long)]
        name: Option<String>,
        /// Mark as your own account (used by the my-stats views)
        #[arg(long = "self")]
        is_self: bool,
    },
    /// Rebuild derived rows and recover matches from the archive (no API calls)
    ReprocessArchive,
    /// Delete raw_api_responses rows duplicated by matches.raw_json
    PruneArchive,
    /// Compress legacy uncompressed matches.raw_json rows
    CompressRawJson,
    /// Compress legacy uncompressed raw_api_responses bodies
    CompressArchive,
}

const VACUUM_HINT: &str = "Disk is reclaimed only by an offline VACUUM -- see docs/deploy.md.";

pub fn run(out: &mut dyn Write, args: IngestArgs, config: &Config, clock: &dyn Clock) -> CliResult {
    let conn = open_migrated(out, args.db.as_deref().unwrap_or(&config.db_path))?;
    match args.command {
        IngestCommand::RunOnce => once(out, &conn, config, clock),
        IngestCommand::RunDaemon => daemon(&conn, config, clock),
        IngestCommand::Status => status(out, &conn),
        IngestCommand::AddAccount { identifier, name, is_self } => {
            track_account(out, &conn, &identifier, name.as_deref(), is_self, clock)
        }
        IngestCommand::ReprocessArchive => reprocess(out, &conn, clock),
        IngestCommand::PruneArchive => prune(out, &conn),
        IngestCommand::CompressRawJson => compress(out, compress_legacy_raw_json(&conn)?, "legacy raw_json row(s)"),
        IngestCommand::CompressArchive => compress(out, compress_response_archive(&conn)?, "archived response(s)"),
    }
}

fn once(out: &mut dyn Write, conn: &Connection, config: &Config, clock: &dyn Clock) -> CliResult {
    let client = Client::for_deadlock_api(config)?;
    exit_on_signal(130)?; // the shell's code for "interrupted": the run did not finish
    let summary = run_once(conn, &client, config, clock)?;
    writeln!(out, "Discovered {} new match(es), drained {}.", summary.discovered, summary.drained)?;
    Ok(())
}

fn daemon(conn: &Connection, config: &Config, clock: &dyn Clock) -> CliResult {
    let client = Client::for_deadlock_api(config)?;
    exit_on_signal(0)?; // being stopped is how a daemon normally ends
    run_daemon(conn, &client, config, clock, None)?;
    Ok(())
}

fn track_account(
    out: &mut dyn Write,
    conn: &Connection,
    identifier: &str,
    name: Option<&str>,
    is_self: bool,
    clock: &dyn Clock,
) -> CliResult {
    let account_id = to_account_id(identifier)?;
    add_account(conn, account_id, NewAccount { display_name: name, is_self, ..NewAccount::default() }, clock.now())?;
    let label = name.filter(|name| !name.is_empty()).map(|name| format!(" ({name})")).unwrap_or_default();
    writeln!(out, "Tracking account {account_id}{label}{}.", self_flag(is_self))?;
    Ok(())
}

fn self_flag(is_self: bool) -> &'static str {
    if is_self { " [self]" } else { "" }
}

fn status(out: &mut dyn Write, conn: &Connection) -> CliResult {
    let counts = queue_counts(conn)?;
    writeln!(out, "Queue")?;
    writeln!(out, "  depth (pending + retryable failed): {}", queue_depth(&counts))?;
    for status in ["pending", "fetched", "failed", "backfill", "deferred", "unavailable"] {
        writeln!(out, "  {status:<12} {}", counts.get(status).unwrap_or(&0))?;
    }
    writeln!(out, "Tracked accounts")?;
    write_accounts(out, conn)?;

    let candidates: i64 =
        conn.query_row("SELECT COUNT(*) FROM era_candidates WHERE status = 'pending'", [], |row| row.get(0))?;
    writeln!(out, "Pending era candidates: {candidates}")?;
    let maintenance: Option<String> = conn
        .query_row("SELECT value FROM worker_meta WHERE key = 'last_maintenance_at'", [], |row| row.get(0))
        .optional()?;
    writeln!(out, "Last maintenance: {}", maintenance.as_deref().unwrap_or("never"))?;
    Ok(())
}

struct AccountStatus {
    account_id: i64,
    name: Option<String>,
    is_self: bool,
    last_synced_at: Option<String>,
    last_match_id: Option<i64>,
}

fn write_accounts(out: &mut dyn Write, conn: &Connection) -> CliResult {
    let accounts: Vec<AccountStatus> = conn
        .prepare(
            "SELECT t.account_id, t.display_name, t.is_self, s.last_synced_at, s.last_match_id
               FROM tracked_accounts t LEFT JOIN sync_state s USING (account_id)
              ORDER BY t.account_id",
        )?
        .query_map([], |row| {
            Ok(AccountStatus {
                account_id: row.get(0)?,
                name: row.get(1)?,
                is_self: row.get::<_, Option<bool>>(2)?.unwrap_or(false),
                last_synced_at: row.get(3)?,
                last_match_id: row.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    if accounts.is_empty() {
        writeln!(out, "  (none - add one with: statlock ingest add-account <id>)")?;
    }
    for account in accounts {
        writeln!(
            out,
            "  {} {}{}: last synced {}, high-water {}",
            account.account_id,
            account.name.as_deref().unwrap_or(""),
            self_flag(account.is_self),
            account.last_synced_at.as_deref().unwrap_or("never"),
            account.last_match_id.map_or("none".to_string(), |id| id.to_string()),
        )?;
    }
    Ok(())
}

fn reprocess(out: &mut dyn Write, conn: &Connection, clock: &dyn Clock) -> CliResult {
    let result = reprocess_archive(conn, clock.now())?;
    writeln!(
        out,
        "Reprocessed archive: recovered {} match(es), rebuilt {} kill event(s), {} laning row(s).",
        result.matches_recovered, result.kill_events_rebuilt, result.laning_rows_rebuilt,
    )?;
    if result.matches_skipped > 0 {
        writeln!(out, "Skipped {} match(es) with an unusable body; the log names them.", result.matches_skipped)?;
    }
    Ok(())
}

fn prune(out: &mut dyn Write, conn: &Connection) -> CliResult {
    let removed = prune_metadata_archive(conn, BATCH_SIZE)?;
    writeln!(out, "Pruned {removed} duplicate metadata body(ies) from raw_api_responses.")?;
    if removed > 0 {
        writeln!(out, "{VACUUM_HINT}")?;
    }
    Ok(())
}

fn compress(out: &mut dyn Write, compressed: usize, what: &str) -> CliResult {
    writeln!(out, "Compressed {compressed} {what}.")?;
    if compressed > 0 {
        writeln!(out, "{VACUUM_HINT}")?;
    }
    Ok(())
}
