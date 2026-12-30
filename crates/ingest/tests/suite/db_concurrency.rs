//! The worker and the API share one SQLite file. WAL lets readers go on while someone
//! writes, the busy timeout makes a second writer wait, and the worker never holds the
//! write lock across a request or a sleep.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use ingest::maintenance::baselines::refresh_baselines;
use ingest::runner::{UNEXPECTED_ERROR_SLEEP_S, run_daemon};
use rusqlite::Connection;
use tracker::db::connect;
use tracker::http::{HttpGet, HttpResponse, NetworkError};
use tracker::testing::{ManualClock, TestDb, ok};
use tracker::time::Clock;

use crate::maintenance::test_config;

#[test]
fn connections_use_wal_a_busy_timeout_and_foreign_keys() {
    let db = TestDb::new();
    let journal: String = db.query_row("PRAGMA journal_mode", [], |row| row.get(0)).unwrap();
    assert_eq!(journal, "wal");
    assert_eq!(db.count("PRAGMA busy_timeout"), 5000);
    assert_eq!(db.count("PRAGMA foreign_keys"), 1);
}

#[test]
fn a_reader_is_not_blocked_by_an_open_writer() {
    let db = TestDb::new();
    db.execute_batch("INSERT INTO worker_meta(key, value) VALUES ('committed', '1')").unwrap();
    let writer = connect(&db.path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE; INSERT INTO worker_meta(key, value) VALUES ('uncommitted', '2')").unwrap();

    // It sees the last committed state, at once.
    assert_eq!(db.count("SELECT COUNT(*) FROM worker_meta WHERE key = 'committed'"), 1);
    assert_eq!(db.count("SELECT COUNT(*) FROM worker_meta WHERE key = 'uncommitted'"), 0);
}

#[test]
fn a_second_writer_waits_for_the_first() {
    let hold = Duration::from_millis(300);
    let db = TestDb::new();
    db.execute_batch("BEGIN IMMEDIATE; INSERT INTO worker_meta(key, value) VALUES ('holder', '1')").unwrap();

    let path = db.path.clone();
    let waiter = std::thread::spawn(move || {
        let conn = connect(path).unwrap();
        let start = Instant::now();
        let written = conn.execute("INSERT INTO worker_meta(key, value) VALUES ('waiter', '2')", []);
        (written, start.elapsed())
    });
    std::thread::sleep(hold);
    db.execute_batch("COMMIT").unwrap();
    let (written, waited) = waiter.join().unwrap();

    assert_eq!(written, Ok(1));
    assert!(waited >= hold - Duration::from_millis(100), "it waited only {waited:?}");
    assert_eq!(db.count("SELECT COUNT(*) FROM worker_meta WHERE key = 'waiter'"), 1);
}

// No write transaction may stay open across a request. A request first waits its turn
// for 5 s or more, longer than the busy timeout, so every API write in the meantime
// would fail with "database is locked".

/// Answers every analytics URL with one row, after calling `on_get`.
struct BaselineClient<F>(F);

impl<F: Fn(&str) -> Result<(), NetworkError>> HttpGet for BaselineClient<F> {
    fn get(&self, url: &str) -> Result<HttpResponse, NetworkError> {
        (self.0)(url)?;
        if url.contains("/hero-stats") {
            ok(r#"[{"hero_id": 1, "bucket": 51, "wins": 5, "matches": 10}]"#)
        } else if url.contains("item-stats") {
            ok(r#"[{"bucket": 1, "item_id": 7, "wins": 5, "matches": 10, "avg_buy_time_s": 300}]"#)
        } else {
            ok(r#"[{"hero_id": 1, "enemy_hero_id": 2, "wins": 5, "matches_played": 10}]"#)
        }
    }
}

#[test]
fn no_transaction_is_open_during_a_baseline_request() {
    let db = TestDb::new();
    let requests = Cell::new(0);
    let client = BaselineClient(|url: &str| {
        requests.set(requests.get() + 1);
        assert!(db.is_autocommit(), "open transaction during {url}");
        Ok(())
    });

    refresh_baselines(&db, &client, &ManualClock::default(), Some(1)).unwrap();
    assert!(requests.get() > 0);
}

#[test]
fn the_api_can_write_during_a_baseline_request() {
    let db = TestDb::new();
    let client = BaselineClient(|url: &str| {
        let api = connect(&db.path).unwrap();
        api.busy_timeout(Duration::from_millis(100)).unwrap(); // to fail fast
        api.execute("INSERT OR REPLACE INTO worker_meta(key, value) VALUES ('api', ?)", [url]).unwrap();
        Ok(())
    });

    refresh_baselines(&db, &client, &ManualClock::default(), Some(1)).unwrap();
    assert_eq!(db.count("SELECT COUNT(*) FROM worker_meta WHERE key = 'api'"), 1);
}

/// A clock that notes whether a transaction is open at each sleep.
struct LockWatchingClock<'a> {
    time: ManualClock,
    conn: &'a Connection,
    sleeps: RefCell<Vec<(f64, bool)>>,
}

impl Clock for LockWatchingClock<'_> {
    fn now(&self) -> DateTime<Utc> {
        self.time.now()
    }

    fn sleep(&self, seconds: f64) {
        self.sleeps.borrow_mut().push((seconds, !self.conn.is_autocommit()));
    }
}

/// Whether the third request fails, or leaves a transaction open and panics, the daemon
/// must let go of the write lock before it sleeps.
#[test]
fn the_daemon_releases_the_write_lock_before_backing_off() {
    for panics in [false, true] {
        let db = TestDb::new();
        // Maintenance is not due and nothing is queued, so the pass refreshes baselines.
        db.execute_batch("INSERT INTO worker_meta(key, value) VALUES ('last_maintenance_at', '9999')").unwrap();
        let requests = Cell::new(0);
        let client = BaselineClient(|_: &str| {
            requests.set(requests.get() + 1);
            if requests.get() < 3 {
                return Ok(());
            }
            if panics {
                db.execute_batch("BEGIN IMMEDIATE").unwrap();
                panic!("a bug");
            }
            db.execute_batch("DROP TABLE raw_api_responses") // the answer cannot be archived
                .map_err(|e| NetworkError(e.to_string()))
        });
        let clock = LockWatchingClock { time: ManualClock::default(), conn: &db, sleeps: RefCell::default() };

        run_daemon(&db, &client, &test_config(&db), &clock, Some(1)).unwrap();

        assert_eq!(*clock.sleeps.borrow(), [(UNEXPECTED_ERROR_SLEEP_S, false)], "panics: {panics}");
    }
}
