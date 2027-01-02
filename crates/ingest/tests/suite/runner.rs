//! run-once and the daemon.

use std::cell::Cell;

use chrono::{DateTime, TimeDelta, Utc};
use ingest::accounts::{NewAccount, add_account};
use ingest::runner::{IDLE_SLEEP_S, UNEXPECTED_ERROR_SLEEP_S, maintenance_due, run_daemon, run_once};
use serde_json::{Value, json};
use tracker::http::{HttpGet, HttpResponse, NetworkError};
use tracker::paths::worker_heartbeat_path;
use tracker::testing::{FakeClient, ManualClock, TestDb, load_fixture, ok, status};
use tracker::time::{Clock, to_iso};

use crate::maintenance::{CALLS_PER_SPAN, add_baseline_routes, add_maintenance_routes, seed_two_eras, test_config};

const ME: i64 = 891231519;

fn track_me(db: &TestDb, now: DateTime<Utc>) {
    let me = NewAccount { display_name: Some("me"), is_self: true, ..NewAccount::default() };
    add_account(db, ME, me, now).unwrap();
}

/// One era since 1970, so that every ingested match belongs to it.
fn seed_epoch_era(db: &TestDb) {
    db.execute_batch(
        "DELETE FROM patch_eras;
         INSERT INTO patch_eras(label, started_at) VALUES ('all', '1970-01-01T00:00:00+00:00');",
    )
    .unwrap();
}

fn skip_maintenance(db: &TestDb, clock: &ManualClock) {
    db.execute("INSERT INTO worker_meta(key, value) VALUES('last_maintenance_at', ?)", [to_iso(clock.now())]).unwrap();
}

/// Mark every baseline span as fetched just now, so an idle daemon has nothing to do.
fn skip_baselines(db: &TestDb, clock: &ManualClock) {
    let now = to_iso(clock.now());
    db.execute("INSERT INTO baseline_snapshots(fetched_at) VALUES (?)", [&now]).unwrap();
    db.execute(
        "INSERT INTO baseline_refresh_state(era_id, last_refreshed_at)
         SELECT era_id, ?1 FROM patch_eras UNION ALL SELECT 0, ?1",
        [&now],
    )
    .unwrap();
}

/// The recorded match, answered for each of these ids.
fn add_match_routes(client: &FakeClient, match_ids: impl IntoIterator<Item = i64>) {
    let mut metadata = load_fixture("match_metadata_86714494.json");
    for match_id in match_ids {
        metadata["match_info"]["match_id"] = match_id.into();
        client.add(&format!("/v1/matches/{match_id}/metadata"), [ok(&metadata)]);
    }
}

/// Everything one account with three matches needs, one of them Ranked.
fn full_client() -> FakeClient {
    let client = FakeClient::new();
    let mut history = load_fixture(&format!("match_history_{ME}.json"));
    history[0]["match_mode"] = 4.into();
    history[0]["ranked_display_badge"] = 45.into();
    client.add(&format!("/v1/players/{ME}/match-history"), [ok(history)]);
    add_match_routes(&client, [86704689, 86707774, 86714494]);
    add_maintenance_routes(&client);
    client
}

#[test]
fn run_once_does_maintenance_discovery_and_drain() {
    let db = TestDb::new();
    let clock = ManualClock::default();
    seed_epoch_era(&db);
    track_me(&db, clock.now());
    let client = full_client();

    let summary = run_once(&db, &client, &test_config(&db), &clock).unwrap();

    assert_eq!((summary.discovered, summary.drained), (3, 3));
    assert_eq!(db.count("SELECT COUNT(*) FROM matches"), 3);
    assert_eq!(db.count("SELECT COUNT(*) FROM fetch_queue WHERE status = 'fetched'"), 3);
    assert_eq!(db.count("SELECT COUNT(*) FROM worker_meta WHERE key = 'last_maintenance_at'"), 1);
    // The rank series comes from match-history itself, not from a call of its own.
    assert_eq!(db.count("SELECT COUNT(*) FROM account_rank_history"), 1);
    assert!(client.calls_matching("mmr-history").is_empty());

    // Again within 24 h: no maintenance, and the same rank row instead of a second one.
    run_once(&db, &client, &test_config(&db), &clock).unwrap();
    assert_eq!(client.calls_matching("GetNewsForApp").len(), 1);
    assert_eq!(db.count("SELECT COUNT(*) FROM account_rank_history"), 1);
}

#[test]
fn run_once_refreshes_every_due_span_after_discovery_and_drain() {
    let db = TestDb::new();
    let clock = ManualClock::default();
    track_me(&db, clock.now());
    seed_two_eras(&db);
    let client = full_client();

    run_once(&db, &client, &test_config(&db), &clock).unwrap();

    let calls = client.calls();
    let first_baseline = calls.iter().position(|url| url.contains("/analytics/")).unwrap();
    let last_user_facing =
        calls.iter().rposition(|url| url.contains("match-history") || url.contains("/metadata")).unwrap();
    assert!(last_user_facing < first_baseline);
    assert_eq!(client.calls_matching("/analytics/").len(), 3 * CALLS_PER_SPAN);
    assert_eq!(db.count("SELECT COUNT(*) FROM baseline_refresh_state"), 3);
}

#[test]
fn maintenance_is_due_once_a_day() {
    let db = TestDb::new();
    let clock = ManualClock::default();
    assert!(maintenance_due(&db, clock.now()).unwrap()); // never ran
    skip_maintenance(&db, &clock);
    assert!(!maintenance_due(&db, clock.now()).unwrap());
    clock.advance(25.0 * 3600.0);
    assert!(maintenance_due(&db, clock.now()).unwrap());
}

/// The first baseline request panics (the client has no route for it). The daemon must
/// log it, wait 30 s and go on: the second iteration does the span's work.
#[test]
fn the_daemon_survives_an_unexpected_failure() {
    let db = TestDb::new();
    let clock = ManualClock::default();
    skip_maintenance(&db, &clock);
    seed_two_eras(&db);
    let config = test_config(&db);

    let broken = FakeClient::new();
    run_daemon(&db, &broken, &config, &clock, Some(2)).unwrap();
    assert_eq!(broken.calls().len(), 2); // the second iteration ran too
    assert_eq!(clock.sleeps(), [UNEXPECTED_ERROR_SLEEP_S; 2]);

    let working = FakeClient::new();
    add_baseline_routes(&working);
    run_daemon(&db, &working, &config, &clock, Some(1)).unwrap();
    assert_eq!(db.count("SELECT COUNT(*) FROM baseline_refresh_state"), 1);
}

/// A clock whose first sleep adds an account, as a sign-up on the website would while
/// the daemon idles.
struct SignUpDuringSleep<'a> {
    time: ManualClock,
    db: &'a TestDb,
    added: Cell<bool>,
}

impl Clock for SignUpDuringSleep<'_> {
    fn now(&self) -> DateTime<Utc> {
        self.time.now()
    }

    fn sleep(&self, seconds: f64) {
        if !self.added.replace(true) {
            track_me(self.db, self.time.now());
        }
        self.time.sleep(seconds);
    }
}

#[test]
fn a_new_account_is_imported_on_the_next_iteration() {
    let db = TestDb::new();
    let time = ManualClock::default();
    skip_maintenance(&db, &time);
    skip_baselines(&db, &time);
    let clock = SignUpDuringSleep { time, db: &db, added: Cell::new(false) };
    let client = full_client();

    run_daemon(&db, &client, &test_config(&db), &clock, Some(2)).unwrap();

    // Only a minute has passed, far less than the 30 min between checks.
    assert_eq!(client.calls_matching("match-history").len(), 1);
    assert_eq!(db.count("SELECT COUNT(*) FROM account_match_summaries"), 3);
    assert_eq!(db.count("SELECT COUNT(*) FROM fetch_queue"), 3);
    assert!(db.count("SELECT COUNT(*) FROM account_rank_history") > 0);
}

#[test]
fn the_daemon_writes_its_heartbeat() {
    let db = TestDb::new();
    let clock = ManualClock::default();
    skip_maintenance(&db, &clock);
    skip_baselines(&db, &clock);
    let config = test_config(&db);
    let heartbeat = worker_heartbeat_path(&config);
    assert!(!heartbeat.exists());

    run_daemon(&db, &FakeClient::new(), &config, &clock, Some(1)).unwrap();
    assert_eq!(std::fs::read_to_string(&heartbeat).unwrap(), "2026-06-11T12:00:00+00:00");
    // The first iteration slept a minute, so the second one writes a later time.
    run_daemon(&db, &FakeClient::new(), &config, &clock, Some(1)).unwrap();
    assert_eq!(std::fs::read_to_string(&heartbeat).unwrap(), "2026-06-11T12:01:00+00:00");
}

/// A span is 37 requests, and each may take minutes. The heartbeat must keep up, or the
/// healthcheck calls a busy worker stuck.
#[test]
fn every_request_renews_the_heartbeat() {
    struct Slow<'a>(FakeClient, &'a ManualClock);
    impl HttpGet for Slow<'_> {
        fn get(&self, url: &str) -> Result<HttpResponse, NetworkError> {
            self.1.advance(100.0);
            self.0.get(url)
        }
    }
    let db = TestDb::new();
    let clock = ManualClock::default();
    skip_maintenance(&db, &clock);
    seed_two_eras(&db);
    let client = Slow(FakeClient::new(), &clock);
    add_baseline_routes(&client.0);
    let config = test_config(&db);

    run_daemon(&db, &client, &config, &clock, Some(1)).unwrap();

    let written = std::fs::read_to_string(worker_heartbeat_path(&config)).unwrap();
    assert_eq!(written, to_iso(clock.now() - TimeDelta::seconds(100))); // before the last request
}

/// A 429 on matches used to put the whole worker to sleep.
#[test]
fn baselines_and_discovery_go_on_while_metadata_is_rate_limited() {
    let db = TestDb::new();
    let clock = ManualClock::default();
    skip_maintenance(&db, &clock);
    seed_epoch_era(&db);
    track_me(&db, clock.now());
    let client = FakeClient::new();
    client.add("/metadata", [status(429, "")]);
    client.add("match-history", [ok(load_fixture(&format!("match_history_{ME}.json")))]);
    add_baseline_routes(&client);

    // Three matches, each refused once, then a span.
    run_daemon(&db, &client, &test_config(&db), &clock, Some(4)).unwrap();

    assert_eq!(client.calls_matching("/metadata").len(), 3);
    assert_eq!(client.calls_matching("/analytics/").len(), CALLS_PER_SPAN);
    assert!(clock.sleeps().is_empty());
}

/// A first import that fails is tried again soon, but not on every pass.
#[test]
fn a_failed_first_import_waits_five_minutes() {
    let db = TestDb::new();
    let clock = ManualClock::default();
    skip_maintenance(&db, &clock);
    skip_baselines(&db, &clock);
    track_me(&db, clock.now());
    let client = FakeClient::new();
    client.add("match-history", [status(500, "")]);
    run_daemon(&db, &client, &test_config(&db), &clock, Some(5)).unwrap(); // a minute each
    assert_eq!(client.calls().len(), 1);
    run_daemon(&db, &client, &test_config(&db), &clock, Some(1)).unwrap();
    assert_eq!(client.calls().len(), 2);
}

/// Match-history shares a quota with baselines, which used to take every bit that came
/// free: on 2026-12-31 accounts went unchecked for hours.
#[test]
fn a_refused_history_call_is_tried_again_before_baselines_go_on() {
    let db = TestDb::new();
    let clock = ManualClock::default();
    skip_maintenance(&db, &clock);
    seed_epoch_era(&db);
    track_me(&db, clock.now());
    db.execute("UPDATE sync_state SET last_synced_at = ?", ["2026-01-01T00:00:00+00:00"]).unwrap();
    let client = FakeClient::new();
    client.add("match-history", [status(429, ""), ok("[]")]);
    add_baseline_routes(&client);

    run_daemon(&db, &client, &test_config(&db), &clock, Some(12)).unwrap(); // idle passes last a minute

    let calls = client.calls();
    assert!(calls[..2].iter().all(|url| url.contains("match-history")), "{calls:?}");
    assert_eq!(client.calls_matching("match-history").len(), 2);
    assert!(calls[2].contains("/analytics/"));
}

// Baselines stay out of the way of matches somebody waits for

#[test]
fn baselines_wait_for_an_empty_queue_and_run_one_span_per_pass() {
    let db = TestDb::new();
    let clock = ManualClock::default();
    skip_maintenance(&db, &clock);
    seed_epoch_era(&db); // two spans: this era and all-time
    db.execute("INSERT INTO fetch_queue(match_id, discovered_at) VALUES (1, ?1), (2, ?1)", [to_iso(clock.now())])
        .unwrap();
    let client = FakeClient::new();
    client.add("/metadata", [status(404, "not found")]); // one attempt each, then not due
    add_baseline_routes(&client);

    run_daemon(&db, &client, &test_config(&db), &clock, Some(7)).unwrap();

    // Four passes drain (each match is looked up, then Steam is asked), two refresh a span
    // each without sleeping, and the last idles.
    let calls = client.calls();
    assert_eq!(calls.len(), 4 + 2 * CALLS_PER_SPAN);
    assert!(calls[..4].iter().all(|url| url.contains("/metadata")));
    assert_eq!(clock.sleeps(), [IDLE_SLEEP_S]);
}

#[test]
fn an_idle_daemon_refreshes_one_span_per_pass() {
    let db = TestDb::new();
    let clock = ManualClock::default();
    skip_maintenance(&db, &clock);
    seed_two_eras(&db); // three spans due
    let client = FakeClient::new();
    add_baseline_routes(&client);

    run_daemon(&db, &client, &test_config(&db), &clock, Some(2)).unwrap();

    assert_eq!(client.calls().len(), 2 * CALLS_PER_SPAN);
    assert!(clock.sleeps().is_empty());
    assert_eq!(db.count("SELECT COUNT(*) FROM baseline_refresh_state"), 2);
}

#[test]
fn the_daemon_sleeps_when_nothing_is_due() {
    let db = TestDb::new();
    let clock = ManualClock::default();
    skip_maintenance(&db, &clock);
    seed_two_eras(&db);
    skip_baselines(&db, &clock);
    let client = FakeClient::new();

    run_daemon(&db, &client, &test_config(&db), &clock, Some(1)).unwrap();

    assert!(client.calls().is_empty());
    assert_eq!(clock.sleeps(), [IDLE_SLEEP_S]);
}

/// On a fresh database the first user's matches all come before the first baseline.
#[test]
fn a_fresh_import_drains_before_any_baseline_span() {
    let db = TestDb::new();
    let clock = ManualClock::default();
    seed_epoch_era(&db);
    track_me(&db, clock.now());
    let client = FakeClient::new();
    let history: Vec<Value> = (0..55).map(|i| json!({"match_id": 1000 + i, "start_time": 1780538995 + i})).collect();
    client.add(&format!("/v1/players/{ME}/match-history"), [ok(json!(history))]);
    add_match_routes(&client, 1000..1055);
    add_maintenance_routes(&client);

    run_daemon(&db, &client, &test_config(&db), &clock, Some(60)).unwrap();

    let calls = client.calls();
    let last_match = calls.iter().rposition(|url| url.contains("/metadata")).unwrap();
    let first_baseline = calls.iter().position(|url| url.contains("/analytics/")).unwrap();
    assert!(last_match < first_baseline);
    // 50 fresh matches and 5 of backfill, each fetched once.
    assert_eq!(client.calls_matching("/metadata").len(), 55);
    assert_eq!(db.count("SELECT COUNT(*) FROM fetch_queue WHERE status = 'fetched'"), 55);
}
