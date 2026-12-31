//! The real binary: `statlock ingest`, the database commands and the healthcheck.
//!
//! The environment is cleared, and the request rate is so low that a command which does
//! want to call an API waits for its turn for longer than anyone will ever run a test.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};

use tracker::migrate::STEPS;
use tracker::testing::TestDb;

struct Cli {
    dir: tempfile::TempDir,
}

impl Cli {
    fn new() -> Self {
        Cli { dir: tempfile::tempdir().unwrap() }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_statlock"));
        command
            .args(args)
            .current_dir(self.dir.path())
            .env_clear()
            .env("DEADLOCK_STATE_DIR", self.dir.path())
            .env("DEADLOCK_REQUESTS_PER_SECOND", "1e-10");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// Standard output of a command that must succeed.
    fn stdout(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {}", stderr(&output));
        String::from_utf8(output.stdout).unwrap()
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[test]
fn ingest_uses_the_same_database_variable_as_the_other_commands() {
    let cli = Cli::new();
    let run = |args: &[&str]| {
        assert!(cli.command(args).env("DEADLOCK_DB", cli.path("env.db")).output().unwrap().status.success());
    };
    run(&["ingest", "status"]);
    assert!(cli.path("env.db").exists() && !cli.path("data/tracker.db").exists());
    run(&["ingest", "--db", "flag.db", "status"]); // the flag wins
    assert!(cli.path("flag.db").exists());
}

#[test]
fn add_account_then_status() {
    let cli = Cli::new();
    // The default path, below a folder that doesn't exist yet.
    let added = cli.stdout(&["ingest", "add-account", "76561198851497247", "--name", "me", "--self"]);
    assert!(added.contains("Migrated to schema version 1 (schema.sql)."));
    assert!(added.ends_with("Tracking account 891231519 (me) [self].\n"));
    assert!(cli.path("data/tracker.db").exists());

    let status = cli.stdout(&["ingest", "--db", "data/tracker.db", "status"]);
    let (schema, status) = status.split_once('\n').unwrap();
    assert_eq!(schema, format!("Already at schema version {}, nothing to do.", STEPS.len()));
    assert_eq!(
        status,
        "Queue
  depth (pending + retryable failed): 0
  pending      0
  fetched      0
  failed       0
  backfill     0
  deferred     0
  unavailable  0
Tracked accounts
  891231519 me [self]: last synced never, high-water none
Pending era candidates: 0
Last maintenance: never
"
    );
}

#[test]
fn status_counts_only_fresh_work_as_depth() {
    let db = TestDb::new();
    db.execute_batch(
        "INSERT INTO fetch_queue(match_id, discovered_at, status) VALUES
           (1, '2026-06-11', 'pending'), (2, '2026-06-11', 'fetched'),
           (3, '2026-06-11', 'unavailable'), (4, '2026-06-11', 'backfill')",
    )
    .unwrap();

    let status = Cli::new().stdout(&["ingest", "--db", text(&db.path), "status"]);

    assert!(status.contains("depth (pending + retryable failed): 1\n"));
    for line in ["  pending      1\n", "  fetched      1\n", "  backfill     1\n", "  unavailable  1\n"] {
        assert!(status.contains(line), "{line:?} missing from {status}");
    }
    assert!(status.contains("(none - add one with: statlock ingest add-account <id>)"));
}

#[test]
fn an_unrecognizable_account_is_refused() {
    let output = Cli::new().run(&["ingest", "add-account", "not-an-id"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("Not a recognizable account ID"));
}

#[test]
fn archive_commands_report_their_work_and_mention_vacuum_only_when_useful() {
    let db = TestDb::new();
    db.execute_batch(
        r#"INSERT INTO matches(match_id, start_time, duration_s, winning_team, raw_json, ingested_at)
             VALUES (100, '2026-06-15T12:00:00+00:00', 1800, '0', '{"a": 1}', '2026-06-15T12:00:00+00:00');
           INSERT INTO raw_api_responses(url, status_code, body, fetched_at)
             VALUES ('https://api.deadlock-api.com/v1/matches/100/metadata', 200, '{"a": 1}', 't');"#,
    )
    .unwrap();
    let cli = Cli::new();
    let run = |command: &str| cli.stdout(&["ingest", "--db", text(&db.path), command]);
    let hint = "Disk is reclaimed only by an offline VACUUM -- see docs/deploy.md.\n";

    assert!(run("compress-raw-json").ends_with(&format!("Compressed 1 legacy raw_json row(s).\n{hint}")));
    assert!(run("compress-raw-json").ends_with("Compressed 0 legacy raw_json row(s).\n"));
    assert!(run("compress-archive").ends_with(&format!("Compressed 1 archived response(s).\n{hint}")));
    assert!(run("compress-archive").ends_with("Compressed 0 archived response(s).\n"));
    let pruned = "duplicate metadata body(ies) from raw_api_responses.\n";
    assert!(run("prune-archive").ends_with(&format!("Pruned 1 {pruned}{hint}")));
    assert!(run("prune-archive").ends_with(&format!("Pruned 0 {pruned}")));
}

#[test]
fn reprocess_archive_reports_what_it_rebuilt() {
    let out = Cli::new().stdout(&["ingest", "reprocess-archive"]);
    assert!(out.ends_with("Reprocessed archive: recovered 0 match(es), rebuilt 0 kill event(s), 0 laning row(s).\n"));
}

/// A typo in the rate must stop the worker, not fall back to a default unnoticed.
#[test]
fn an_invalid_request_rate_stops_the_commands_that_make_requests() {
    let cli = Cli::new();
    for args in [&["ingest", "run-daemon"][..], &["ingest", "run-once"], &["refresh-assets", "x.db"]] {
        for rate in ["fast", "0", "-1"] {
            let output = cli.command(args).env("DEADLOCK_REQUESTS_PER_SECOND", rate).output().unwrap();
            assert_eq!(output.status.code(), Some(1), "{args:?} at {rate}");
            assert!(stderr(&output).contains("DEADLOCK_REQUESTS_PER_SECOND must be a positive number"));
        }
    }
}

/// Ctrl-C, and the SIGTERM of `docker stop`, end the daemon cleanly and at once.
/// Unix only: Windows has neither signals nor a `kill` that sends them.
#[cfg(unix)]
#[test]
fn a_signal_stops_the_daemon() {
    use std::process::Stdio;
    use std::time::Instant;

    for signal in ["-INT", "-TERM"] {
        let cli = Cli::new();
        let mut daemon =
            cli.command(&["ingest", "run-daemon"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        // The heartbeat is written after the signal handler is in place.
        let started = Instant::now();
        while !cli.path(".worker_heartbeat").exists() {
            assert!(started.elapsed() < Duration::from_secs(30), "the daemon did not start");
            std::thread::sleep(Duration::from_millis(20));
        }

        assert!(Command::new("kill").args([signal, &daemon.id().to_string()]).status().unwrap().success());

        let signalled = Instant::now();
        let status = loop {
            if let Some(status) = daemon.try_wait().unwrap() {
                break status;
            }
            if signalled.elapsed() > Duration::from_secs(10) {
                daemon.kill().unwrap();
                panic!("the daemon ignored {signal}");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(status.code(), Some(0), "{signal}");
    }
}

#[test]
fn migrate_is_idempotent() {
    let cli = Cli::new();
    let first = cli.stdout(&["migrate", "new/folder/test.db"]);
    assert!(first.starts_with("Migrated to schema version 1 (schema.sql).\n"));
    assert_eq!(first.lines().count(), STEPS.len());
    let second = cli.stdout(&["migrate", "new/folder/test.db"]);
    assert_eq!(second, format!("Already at schema version {}, nothing to do.\n", STEPS.len()));
}

/// A wrong database must stop the server at the start, not on the first page that needs a
/// missing table.
#[test]
fn serve_refuses_a_database_of_another_version() {
    let cli = Cli::new();
    let refusal = |db: &str| {
        let output = cli.command(&["serve", "--port", "0"]).env("DEADLOCK_DB", cli.path(db)).output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{db}");
        stderr(&output)
    };
    assert!(refusal("missing.db").contains("no database at"));
    assert!(!cli.path("missing.db").exists());

    let version = |db: &str, version: usize| {
        let conn = tracker::db::connect(cli.path(db)).unwrap();
        conn.pragma_update(None, "user_version", version as i64).unwrap();
    };
    version("old.db", STEPS.len() - 1);
    assert!(refusal("old.db").contains("run `statlock migrate"));
    version("new.db", STEPS.len() + 1);
    assert!(refusal("new.db").contains("update the program"));
}

#[test]
fn check_db_accepts_a_sound_file_and_nothing_else() {
    let cli = Cli::new();
    cli.stdout(&["migrate", "good.db"]);
    assert_eq!(cli.stdout(&["check-db", "good.db"]), "ok\n");

    std::fs::write(cli.path("bad.db"), "this is not a database").unwrap();
    for path in ["bad.db", "missing.db"] {
        assert_eq!(cli.run(&["check-db", path]).status.code(), Some(1), "{path}");
    }
    assert!(!cli.path("missing.db").exists());
}

#[test]
fn vacuum_shrinks_the_file() {
    let db = TestDb::new();
    db.execute_batch(
        "INSERT INTO raw_api_responses(url, status_code, body, fetched_at) VALUES ('u', 200, zeroblob(5000000), 't');
         DELETE FROM raw_api_responses;
         PRAGMA wal_checkpoint(TRUNCATE);",
    )
    .unwrap();
    let path = db.path.clone();
    let size = || std::fs::metadata(&path).unwrap().len();
    assert!(size() > 5_000_000);

    assert!(Cli::new().stdout(&["vacuum", text(&path)]).starts_with("Vacuumed "));
    assert!(size() < 1_000_000);
}

#[test]
fn the_worker_is_healthy_while_its_heartbeat_is_recent() {
    let cli = Cli::new();
    let healthy = || cli.run(&["healthcheck", "worker"]).status.success();
    assert!(!healthy(), "no heartbeat yet");

    let heartbeat = std::fs::File::create(cli.path(".worker_heartbeat")).unwrap();
    assert!(healthy());

    heartbeat.set_modified(SystemTime::now() - Duration::from_secs(1000)).unwrap();
    assert!(!healthy(), "stale heartbeat");
}
