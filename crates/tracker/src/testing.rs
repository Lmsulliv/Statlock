//! Test doubles shared by every crate's tests (feature `testing`): a temporary
//! migrated database, a fake HTTP client, a clock that only moves when told to.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use rusqlite::Connection;

use crate::http::{HttpGet, HttpResponse, NetworkError};
use crate::time::Clock;

/// The repository root, whichever crate's tests are running.
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The text of a file in tests/fixtures/.
pub fn fixture_text(name: &str) -> String {
    let path = repo_root().join("tests/fixtures").join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("fixture {}: {e}", path.display()))
}

pub fn load_fixture(name: &str) -> serde_json::Value {
    serde_json::from_str(&fixture_text(name)).expect("fixture is valid JSON")
}

/// A database in a temporary folder, deleted on drop. Use it like a `&Connection`.
pub struct TestDb {
    pub conn: Connection,
    pub path: PathBuf,
    _dir: tempfile::TempDir,
}

impl TestDb {
    /// Migrated to the newest schema.
    pub fn new() -> Self {
        let db = Self::unmigrated();
        crate::migrate::migrate(&db.conn).expect("migrations apply");
        db
    }

    pub fn unmigrated() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("test.db");
        let conn = crate::db::connect(&path).expect("open test database");
        TestDb { conn, path, _dir: dir }
    }

    /// One integer, for asserting on counts.
    pub fn count(&self, sql: &str) -> i64 {
        self.conn.query_row(sql, [], |row| row.get(0)).unwrap_or_else(|e| panic!("{sql}: {e}"))
    }

    /// The text of every archived response, oldest first.
    pub fn archived_bodies(&self) -> Vec<String> {
        let mut statement = self.conn.prepare("SELECT body FROM raw_api_responses ORDER BY id").expect("a valid query");
        let bodies = statement.query_map([], |row| Ok(crate::rawstore::load(row.get_ref(0)?))).expect("a valid query");
        bodies.map(|body| body.expect("a row").expect("a readable body").expect("NOT NULL")).collect()
    }
}

impl Default for TestDb {
    fn default() -> Self {
        Self::new()
    }
}

impl Deref for TestDb {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        &self.conn
    }
}

/// A clock that moves only when advanced or slept on, and records every sleep.
/// Clones share the same time.
#[derive(Clone)]
pub struct ManualClock {
    at: Rc<Cell<DateTime<Utc>>>,
    sleeps: Rc<RefCell<Vec<f64>>>,
}

impl ManualClock {
    pub fn at(start: DateTime<Utc>) -> Self {
        ManualClock { at: Rc::new(Cell::new(start)), sleeps: Rc::default() }
    }

    pub fn advance(&self, seconds: f64) {
        self.at.set(self.at.get() + TimeDelta::microseconds((seconds * 1e6).round() as i64));
    }

    pub fn sleeps(&self) -> Vec<f64> {
        self.sleeps.borrow().clone()
    }
}

impl Default for ManualClock {
    /// 2026-06-11 12:00 UTC.
    fn default() -> Self {
        Self::at(Utc.with_ymd_and_hms(2026, 6, 11, 12, 0, 0).unwrap())
    }
}

impl Clock for ManualClock {
    fn now(&self) -> DateTime<Utc> {
        self.at.get()
    }

    fn sleep(&self, seconds: f64) {
        self.sleeps.borrow_mut().push(seconds);
        self.advance(seconds);
    }
}

type Canned = Result<HttpResponse, NetworkError>;

/// Stands in for `http::Client`. Each route is a substring of the URL and its
/// responses, given out in order; the last one repeats. An unrouted URL panics.
#[derive(Default)]
pub struct FakeClient {
    routes: RefCell<Vec<(String, VecDeque<Canned>)>>,
    calls: RefCell<Vec<String>>,
}

impl FakeClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&self, pattern: &str, responses: impl IntoIterator<Item = Canned>) {
        self.routes.borrow_mut().push((pattern.to_string(), responses.into_iter().collect()));
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.borrow().clone()
    }

    pub fn calls_matching(&self, pattern: &str) -> Vec<String> {
        self.calls.borrow().iter().filter(|url| url.contains(pattern)).cloned().collect()
    }
}

impl HttpGet for FakeClient {
    fn get(&self, url: &str) -> Canned {
        self.calls.borrow_mut().push(url.to_string());
        let mut routes = self.routes.borrow_mut();
        let (_, responses) = routes
            .iter_mut()
            .find(|(pattern, _)| url.contains(pattern.as_str()))
            .unwrap_or_else(|| panic!("FakeClient has no route for {url}"));
        if responses.len() > 1 { responses.pop_front().unwrap() } else { responses[0].clone() }
    }
}

/// A 200 with this body.
pub fn ok(body: impl ToString) -> Canned {
    status(200, body)
}

/// A response with this status and body and no headers.
pub fn status(status: u16, body: impl ToString) -> Canned {
    Ok(HttpResponse { status, headers: Vec::new(), body: body.to_string() })
}

/// A request that never got a response.
pub fn network_error(message: &str) -> Canned {
    Err(NetworkError(message.to_string()))
}
