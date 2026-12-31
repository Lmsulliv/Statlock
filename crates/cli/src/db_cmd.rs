//! Commands that work on a database file: migrate, refresh-assets, vacuum, check-db.

use std::io::Write;
use std::path::Path;

use rusqlite::Connection;
use tracker::config::Config;
use tracker::db::connect;
use tracker::http::Client;
use tracker::migrate::{STEPS, schema_version};
use tracker::time::{Clock, SystemClock};

use crate::CliResult;

/// Open a database, creating it if needed, and migrate it, reporting what was done.
pub fn open_migrated(out: &mut dyn Write, path: &Path) -> Result<Connection, Box<dyn std::error::Error>> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let conn = connect(path)?;
    let applied = tracker::migrate::migrate(&conn)?;
    let first = STEPS.len() - applied.len() + 1;
    for (step, name) in (first..).zip(&applied) {
        writeln!(out, "Migrated to schema version {step} ({name}).")?;
    }
    if applied.is_empty() {
        writeln!(out, "Already at schema version {}, nothing to do.", schema_version(&conn)?)?;
    }
    Ok(conn)
}

pub fn migrate(out: &mut dyn Write, path: &Path) -> CliResult {
    open_migrated(out, path)?;
    Ok(())
}

pub fn refresh_assets(out: &mut dyn Write, path: &Path, config: &Config) -> CliResult {
    let client = Client::for_deadlock_api(config)?;
    let conn = open_migrated(out, path)?;
    let loaded = tracker::refresh_assets::refresh_assets(&conn, &client, SystemClock.now())?;
    writeln!(out, "  loaded {} heroes", loaded.heroes)?;
    writeln!(
        out,
        "  loaded {} shop items and {} abilities (out of {} total)",
        loaded.shop_items, loaded.abilities, loaded.item_entries
    )?;
    Ok(())
}

/// Open a file that must already exist: a mistyped path should not become an empty,
/// perfectly healthy database.
fn open_existing(path: &Path) -> Result<Connection, Box<dyn std::error::Error>> {
    if !path.is_file() {
        return Err(format!("no database at {}", path.display()).into());
    }
    Ok(connect(path)?)
}

/// Refuse a database this binary was not built for. Otherwise the server starts, looks
/// healthy, and fails on whichever page first needs a table that isn't there.
pub fn require_current_schema(path: &Path) -> CliResult {
    let found = schema_version(&open_existing(path)?)?;
    let (path, expected) = (path.display(), STEPS.len());
    if found < expected {
        return Err(format!(
            "{path} is at schema version {found}, but this program needs {expected}; run `statlock migrate {path}` first"
        )
        .into());
    }
    if found > expected {
        return Err(format!(
            "{path} is at schema version {found}, newer than the {expected} this program knows; update the program"
        )
        .into());
    }
    Ok(())
}

pub fn vacuum(out: &mut dyn Write, path: &Path) -> CliResult {
    let conn = open_existing(path)?;
    let size = || std::fs::metadata(path).map(|file| file.len() / 1_000_000);
    let before = size()?;
    // In WAL mode the smaller file only appears once the log is written back.
    conn.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")?;
    writeln!(out, "Vacuumed {}: {before} MB -> {} MB.", path.display(), size()?)?;
    Ok(())
}

pub fn check(out: &mut dyn Write, path: &Path) -> CliResult {
    let conn = open_existing(path)?;
    let verdict: String = conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    writeln!(out, "{verdict}")?;
    if verdict == "ok" { Ok(()) } else { Err(format!("{} is damaged", path.display()).into()) }
}
