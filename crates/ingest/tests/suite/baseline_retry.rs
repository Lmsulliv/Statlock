//! Failed baseline calls: the old rows survive, the failure is recorded, and only the
//! failed call is made again. A 429 stops them all.

use chrono::{DateTime, TimeZone, Utc};
use ingest::maintenance::baselines::{
    BASELINE_RETRY_BASE_S, BASELINE_RETRY_CAP_S, DAY_S, DECADE_BRACKETS, refresh_baselines, retry_failed_baselines,
};
use ingest::runner::{run_daemon, run_once};
use rusqlite::Connection;
use serde_json::json;
use tracker::http::{HttpResponse, NetworkError, rate_limit_wait_s};
use tracker::migrate::{migrate, migrate_to};
use tracker::testing::{FakeClient, ManualClock, TestDb, network_error, ok, status};
use tracker::time::{Clock, parse_instant, to_iso};

use crate::maintenance::{CALLS_PER_SPAN, test_config};

type Response = Result<HttpResponse, NetworkError>;

/// The real body of an exhausted quota (archived 2026-12-23).
const QUOTA_BODY: &str = r#"{"status":429,"error":{"type":"IP","quota":{"limit":65000,"period":3600},"requests":66071,"remaining":0,"next_request_in":1539}}"#;

fn clock() -> ManualClock {
    ManualClock::at(Utc.with_ymd_and_hms(2026, 6, 11, 12, 0, 0).unwrap())
}

fn gateway_timeout() -> Response {
    status(504, "error code: 504")
}

fn matchup_rows(wins: i64) -> Response {
    ok(json!([{"hero_id": 1, "enemy_hero_id": 2, "wins": wins, "matches_played": 10}]))
}

fn item_rows(wins: i64) -> Response {
    ok(json!([{"bucket": 1, "item_id": 7, "wins": wins, "matches": 10, "avg_buy_time_s": 300}]))
}

/// Item calls for badge 50-59 get `item_response`; every other call succeeds.
fn client_with(item_response: Response) -> FakeClient {
    let client = FakeClient::new();
    client.add("hero-counter-stats", [matchup_rows(5)]);
    client.add("min_average_badge=50", [item_response]);
    client.add("item-stats", [item_rows(5)]);
    client.add("hero-stats", [ok("[]")]);
    client
}

/// A single open era, so the only spans are that era and the all-time one.
pub fn one_era(db: &TestDb) -> i64 {
    db.execute_batch(
        "DELETE FROM patch_eras;
         INSERT INTO patch_eras(label, started_at) VALUES ('jun', '2026-06-01T00:00:00+00:00');",
    )
    .unwrap();
    db.count("SELECT era_id FROM patch_eras")
}

#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub era_id: i64,
    pub endpoint: String,
    pub badge_min: i64,
    pub same_lane: i64,
    pub attempts: i64,
    pub next_retry_at: String,
}

impl Failure {
    pub fn key(&self) -> (i64, &str, i64, i64) {
        (self.era_id, &self.endpoint, self.badge_min, self.same_lane)
    }
}

pub fn failures(conn: &Connection) -> Vec<Failure> {
    conn.prepare("SELECT * FROM baseline_fetch_failures ORDER BY era_id, badge_min")
        .unwrap()
        .query_map([], |row| {
            Ok(Failure {
                era_id: row.get("era_id")?,
                endpoint: row.get("endpoint")?,
                badge_min: row.get("badge_min")?,
                same_lane: row.get("same_lane")?,
                attempts: row.get("attempts")?,
                next_retry_at: row.get("next_retry_at")?,
            })
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// The wins stored for items at badge 50-59 in one era.
fn item_wins(conn: &Connection, era_id: i64) -> Vec<i64> {
    conn.prepare("SELECT wins FROM baseline_hero_item_stats WHERE era_id = ? AND badge_min = 50")
        .unwrap()
        .query_map([era_id], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn a_failed_call_keeps_old_rows_and_is_recorded() {
    for bad in [gateway_timeout(), ok(""), ok("not json"), ok(r#"{"error": "x"}"#)] {
        let case = format!("{bad:?}");
        let db = TestDb::new();
        let era = one_era(&db);
        let clock = clock();
        refresh_baselines(&db, &client_with(item_rows(5)), &clock, None).unwrap();
        clock.advance(DAY_S as f64);

        refresh_baselines(&db, &client_with(bad), &clock, None).unwrap(); // only the open era is due

        assert_eq!(item_wins(&db, era), [5], "{case}");
        let [failure] = failures(&db).try_into().unwrap();
        assert_eq!(failure.key(), (era, "item-stats", 50, 0), "{case}");
        assert_eq!(failure.attempts, 1, "{case}");
    }
}

#[test]
fn success_replaces_old_rows_and_a_valid_empty_list_clears_them() {
    let db = TestDb::new();
    let era = one_era(&db);
    let clock = clock();
    refresh_baselines(&db, &client_with(item_rows(5)), &clock, None).unwrap();
    clock.advance(DAY_S as f64);
    refresh_baselines(&db, &client_with(item_rows(9)), &clock, None).unwrap();
    assert_eq!(item_wins(&db, era), [9]);

    clock.advance(DAY_S as f64);
    refresh_baselines(&db, &client_with(ok("[]")), &clock, None).unwrap();
    assert!(item_wins(&db, era).is_empty()); // "no data" is an answer, not a failure
    assert!(failures(&db).is_empty());
}

#[test]
fn retry_makes_only_the_failed_calls_once_due() {
    let db = TestDb::new();
    let era = one_era(&db);
    let clock = clock();
    refresh_baselines(&db, &client_with(gateway_timeout()), &clock, None).unwrap();
    assert_eq!(failures(&db).len(), 2); // the era and the all-time span
    let client = client_with(item_rows(8));

    assert_eq!(retry_failed_baselines(&db, &client, &clock, None).unwrap(), 0);
    assert!(client.calls().is_empty()); // still backing off

    clock.advance(BASELINE_RETRY_BASE_S);
    assert_eq!(retry_failed_baselines(&db, &client, &clock, None).unwrap(), 2);
    let calls = client.calls();
    assert_eq!(calls.len(), 2);
    assert!(calls.iter().all(|u| u.contains("item-stats") && u.contains("min_average_badge=50&max_average_badge=59")));
    assert_eq!(item_wins(&db, era), [8]);
    assert!(failures(&db).is_empty());
}

#[test]
fn repeated_failures_back_off_up_to_the_cap() {
    let db = TestDb::new();
    one_era(&db);
    let clock = clock();
    let client = client_with(gateway_timeout());
    refresh_baselines(&db, &client, &clock, None).unwrap();

    let mut delays = Vec::new();
    for _ in 0..7 {
        let next_retry: DateTime<Utc> = parse_instant(&failures(&db)[0].next_retry_at).unwrap();
        let delay = (next_retry - clock.now()).num_seconds() as f64;
        delays.push(delay);
        clock.advance(delay);
        retry_failed_baselines(&db, &client, &clock, None).unwrap();
    }

    assert_eq!(delays[..3], [1.0, 2.0, 4.0].map(|n| BASELINE_RETRY_BASE_S * n));
    assert_eq!(delays[6], BASELINE_RETRY_CAP_S);
}

#[test]
fn retry_respects_max_calls() {
    let db = TestDb::new();
    one_era(&db);
    let clock = clock();
    refresh_baselines(&db, &client_with(gateway_timeout()), &clock, None).unwrap();
    clock.advance(BASELINE_RETRY_BASE_S);

    assert_eq!(retry_failed_baselines(&db, &client_with(item_rows(5)), &clock, Some(1)).unwrap(), 1);
    assert_eq!(failures(&db).len(), 1);
}

/// No response, and a row the table refuses, are failures of that call alone.
#[test]
fn a_network_error_or_an_impossible_row_fails_only_its_own_call() {
    let twice = json!([{"bucket": 1, "item_id": 7, "wins": 1, "matches": 2}, {"bucket": 1, "item_id": 7, "wins": 1, "matches": 2}]);
    for answer in [network_error("timed out"), ok(twice)] {
        let db = TestDb::new();
        let era = one_era(&db);
        assert_eq!(refresh_baselines(&db, &client_with(answer), &clock(), None).unwrap(), 2);
        let failed: Vec<_> = failures(&db).iter().map(|f| (f.era_id, f.endpoint.clone(), f.badge_min)).collect();
        assert_eq!(failed, [(0, "item-stats".to_string(), 50), (era, "item-stats".to_string(), 50)]);
        assert!(db.count("SELECT COUNT(*) FROM baseline_hero_item_stats") > 0);
    }
}

/// With no network at all, 37 timeouts in a row would only block the other loops.
#[test]
fn three_network_errors_in_a_row_leave_the_span_due() {
    let db = TestDb::new();
    one_era(&db);
    let client = FakeClient::new();
    client.add("/analytics/", [network_error("no route")]);
    for _ in 0..2 {
        assert_eq!(refresh_baselines(&db, &client, &clock(), None).unwrap(), 0);
    }
    assert_eq!(client.calls().len(), 6);
    assert_eq!(db.count("SELECT COUNT(*) FROM baseline_refresh_state"), 0);
    assert_eq!(db.count("SELECT COUNT(*) FROM baseline_snapshots"), 1, "the empty snapshot is used again");
}

#[test]
fn a_429_stops_the_refresh_until_the_server_says_so() {
    let db = TestDb::new();
    let era = one_era(&db);
    let clock = clock();
    refresh_baselines(&db, &client_with(item_rows(5)), &clock, None).unwrap();
    clock.advance(DAY_S as f64);
    let limited = client_with(status(429, QUOTA_BODY));

    assert_eq!(refresh_baselines(&db, &limited, &clock, None).unwrap(), 0);
    assert!(limited.calls().last().unwrap().contains("min_average_badge=50")); // nothing after the 429
    assert_eq!(item_wins(&db, era), [5]);
    assert!(failures(&db).is_empty()); // not that call's fault

    let healthy = client_with(item_rows(9));
    clock.advance(1538.0);
    assert_eq!(refresh_baselines(&db, &healthy, &clock, None).unwrap(), 0);
    assert!(healthy.calls().is_empty());
    clock.advance(1.0);
    assert_eq!(refresh_baselines(&db, &healthy, &clock, None).unwrap(), 1); // the era stayed due
    assert_eq!(item_wins(&db, era), [9]);
}

/// Starting over after every 429 kept the all-time span from ever finishing (2026-12-31).
#[test]
fn a_refresh_cut_short_by_a_429_carries_on_with_its_next_call() {
    let db = TestDb::new();
    one_era(&db);
    let clock = clock();
    let begun = to_iso(clock.now());
    let limited = client_with(status(429, QUOTA_BODY));
    assert_eq!(refresh_baselines(&db, &limited, &clock, Some(1)).unwrap(), 0);
    clock.advance(1539.0);

    let healthy = client_with(item_rows(9));
    assert_eq!(refresh_baselines(&db, &healthy, &clock, Some(1)).unwrap(), 1);

    let (before, after) = (limited.calls(), healthy.calls());
    assert_eq!(after[0], before[before.len() - 1].replace("1781179200", "1781180739"), "the refused call is first");
    assert_eq!(before.len() - 1 + after.len(), CALLS_PER_SPAN, "and none is made twice");
    assert_eq!(db.count("SELECT COUNT(*) FROM baseline_snapshots"), 1, "both halves are in one snapshot");
    let (refreshed, stamp): (String, String) = db
        .query_row(
            "SELECT last_refreshed_at, (SELECT value FROM worker_meta WHERE key = 'last_baseline_retry_at')
               FROM baseline_refresh_state",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(refreshed, begun, "as old as its oldest rows");
    assert_eq!(stamp, to_iso(clock.now()), "the API's cache still notices");
    assert_eq!(db.count("SELECT COUNT(*) FROM worker_meta WHERE key GLOB 'baseline_pass_*'"), 0);
}

/// However often a 429 comes, each run gets further as long as one call succeeds.
#[test]
fn a_refresh_finishes_even_if_every_other_call_is_refused() {
    let db = TestDb::new();
    one_era(&db);
    let clock = clock();
    let client = FakeClient::new();
    client.add(
        "/analytics/",
        (0..2 * CALLS_PER_SPAN).map(|i| if i % 2 == 0 { ok("[]") } else { status(429, QUOTA_BODY) }),
    );

    let mut runs = 1;
    while refresh_baselines(&db, &client, &clock, Some(1)).unwrap() == 0 {
        clock.advance(1539.0);
        runs += 1;
        assert!(runs <= CALLS_PER_SPAN, "never finishes");
    }
    assert!(failures(&db).iter().all(|f| f.endpoint == "hero-stats"), "{:?}", failures(&db));
}

/// A call that keeps timing out costs quota each time, so only its own retry makes it.
#[test]
fn a_refresh_leaves_calls_waiting_for_a_retry_alone() {
    let db = TestDb::new();
    one_era(&db);
    let clock = clock();
    refresh_baselines(&db, &client_with(gateway_timeout()), &clock, None).unwrap();
    clock.advance(DAY_S as f64);

    let client = client_with(item_rows(5));
    refresh_baselines(&db, &client, &clock, None).unwrap(); // only the open era is due
    assert_eq!(client.calls().len(), CALLS_PER_SPAN - 1);
    assert_eq!(failures(&db).len(), 2);
}

#[test]
fn a_429_stops_retries_without_counting_an_attempt() {
    let db = TestDb::new();
    one_era(&db);
    let clock = clock();
    refresh_baselines(&db, &client_with(gateway_timeout()), &clock, None).unwrap();
    clock.advance(BASELINE_RETRY_BASE_S);
    let limited = client_with(status(429, QUOTA_BODY));

    assert_eq!(retry_failed_baselines(&db, &limited, &clock, None).unwrap(), 0);
    assert_eq!(limited.calls().len(), 1);
    assert_eq!(failures(&db).iter().map(|f| f.attempts).collect::<Vec<_>>(), [1, 1]);
    assert_eq!(retry_failed_baselines(&db, &limited, &clock, None).unwrap(), 0);
    assert_eq!(limited.calls().len(), 1); // paused
}

/// A wait that no date can hold must still pause the calls, not crash the worker.
#[test]
fn an_absurd_retry_after_still_pauses() {
    let db = TestDb::new();
    one_era(&db);
    let clock = clock();
    let headers = vec![("Retry-After".to_string(), "1e300".to_string())];
    let limited = client_with(Ok(HttpResponse { status: 429, headers, body: String::new() }));

    refresh_baselines(&db, &limited, &clock, None).unwrap();
    let calls = limited.calls().len();
    refresh_baselines(&db, &limited, &clock, None).unwrap();
    assert_eq!(limited.calls().len(), calls);
}

#[test]
fn rate_limit_wait_prefers_the_header_then_the_body() {
    for (header, body, expected) in [
        (Some("120"), QUOTA_BODY, 120.0),
        (None, QUOTA_BODY, 1539.0),
        (None, "", 7.0),
        (None, "[]", 7.0),
        (Some("soon"), "{}", 7.0),
    ] {
        let headers = header.iter().map(|value| ("Retry-After".to_string(), value.to_string())).collect();
        let response = HttpResponse { status: 429, headers, body: body.to_string() };
        assert_eq!(rate_limit_wait_s(&response, 7.0), expected, "{header:?} {body}");
    }
}

#[test]
fn a_same_lane_failure_is_tracked_separately() {
    let db = TestDb::new();
    let era = one_era(&db);
    let clock = clock();
    let client = FakeClient::new();
    client.add("same_lane_filter=true", [gateway_timeout()]);
    client.add("hero-counter-stats", [matchup_rows(5)]);
    client.add("item-stats", [item_rows(5)]);
    client.add("hero-stats", [ok("[]")]);
    refresh_baselines(&db, &client, &clock, None).unwrap();
    assert!(!failures(&db).is_empty());
    assert!(failures(&db).iter().all(|f| (f.endpoint.as_str(), f.same_lane) == ("hero-counter-stats", 1)));

    clock.advance(BASELINE_RETRY_BASE_S);
    let good = client_with(item_rows(5));
    retry_failed_baselines(&db, &good, &clock, None).unwrap();
    assert!(good.calls().iter().all(|url| url.contains("same_lane_filter=true")));
    assert_eq!(
        db.count(&format!("SELECT COUNT(DISTINCT same_lane) FROM baseline_hero_matchups WHERE era_id = {era}")),
        2
    );
}

#[test]
fn failures_for_deleted_eras_are_dropped() {
    let db = TestDb::new();
    one_era(&db);
    db.execute_batch(
        "INSERT INTO baseline_snapshots(fetched_at) VALUES ('t');
         INSERT INTO baseline_fetch_failures VALUES (999, 'item-stats', 50, 0, 1, '2026-01-01T00:00:00+00:00');",
    )
    .unwrap();

    // The client has no routes, so any request would panic.
    assert_eq!(retry_failed_baselines(&db, &FakeClient::new(), &clock(), None).unwrap(), 0);
    assert!(failures(&db).is_empty());
}

/// The API's baseline cache is keyed on this stamp, and must not wait for the era's next
/// full refresh to show the recovered rows.
#[test]
fn a_successful_retry_stamps_the_baselines_as_changed() {
    let db = TestDb::new();
    let era = one_era(&db);
    let clock = clock();
    let stamp = || db.count("SELECT COUNT(*) FROM worker_meta WHERE key = 'last_baseline_retry_at'");
    let refreshed_at = || -> String {
        let sql = "SELECT last_refreshed_at FROM baseline_refresh_state WHERE era_id = ?";
        db.query_row(sql, [era], |row| row.get(0)).unwrap()
    };
    refresh_baselines(&db, &client_with(gateway_timeout()), &clock, None).unwrap();
    let before = refreshed_at();
    assert_eq!(stamp(), 0);

    clock.advance(BASELINE_RETRY_BASE_S);
    retry_failed_baselines(&db, &client_with(item_rows(5)), &clock, None).unwrap();

    let stored: String = db
        .query_row("SELECT value FROM worker_meta WHERE key = 'last_baseline_retry_at'", [], |row| row.get(0))
        .unwrap();
    assert_eq!(stored, to_iso(clock.now()));
    assert_eq!(refreshed_at(), before); // the era's own cadence is unaffected
}

fn mark_maintenance_done(db: &TestDb, clock: &ManualClock) {
    db.execute("INSERT INTO worker_meta(key, value) VALUES ('last_maintenance_at', ?)", [to_iso(clock.now())]).unwrap();
}

#[test]
fn run_once_retries_even_when_maintenance_is_not_due() {
    let db = TestDb::new();
    one_era(&db);
    let clock = clock();
    refresh_baselines(&db, &client_with(gateway_timeout()), &clock, None).unwrap();
    clock.advance(BASELINE_RETRY_BASE_S);
    mark_maintenance_done(&db, &clock);

    run_once(&db, &client_with(item_rows(5)), &test_config(&db), &clock).unwrap();
    assert!(failures(&db).is_empty());
}

#[test]
fn an_idle_daemon_retries_instead_of_sleeping() {
    let db = TestDb::new();
    one_era(&db);
    let clock = clock();
    refresh_baselines(&db, &client_with(gateway_timeout()), &clock, None).unwrap();
    clock.advance(BASELINE_RETRY_BASE_S);
    mark_maintenance_done(&db, &clock);

    run_daemon(&db, &client_with(item_rows(5)), &test_config(&db), &clock, Some(1)).unwrap();
    assert!(failures(&db).is_empty());
    assert!(clock.sleeps().is_empty());
}

// Migrations that queue calls for a retry

/// v25 turns the holes left by the old delete-then-fetch code into due retries. Badge
/// 0-9 (always empty upstream) and never-refreshed eras are not queued.
#[test]
fn v25_queues_brackets_missing_from_already_refreshed_eras() {
    let db = TestDb::unmigrated();
    migrate_to(&db, 24).unwrap();
    let era = db.count("SELECT MIN(era_id) FROM patch_eras");
    db.execute("INSERT INTO baseline_snapshots(snapshot_id, fetched_at) VALUES (1, 't')", []).unwrap();
    db.execute("INSERT INTO baseline_refresh_state VALUES (?, 't')", [era]).unwrap();
    for (badge_min, badge_max) in &DECADE_BRACKETS[1..] {
        for lane in [0, 1] {
            db.execute(
                "INSERT INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id, era_id,
                   badge_min, badge_max, same_lane, wins, matches, fetched_at)
                 VALUES (1, 1, 2, ?, ?, ?, ?, 5, 10, 't')",
                (era, badge_min, badge_max, lane),
            )
            .unwrap();
        }
        if ![30, 110].contains(badge_min) {
            db.execute(
                "INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id,
                   badge_min, badge_max, wins, matches, fetched_at)
                 VALUES (1, 1, 7, ?, ?, ?, 5, 10, 't')",
                (era, badge_min, badge_max),
            )
            .unwrap();
        }
    }

    migrate_to(&db, 25).unwrap();

    let queued = failures(&db);
    assert_eq!(
        queued.iter().map(Failure::key).collect::<Vec<_>>(),
        [(era, "item-stats", 30, 0), (era, "item-stats", 110, 0)]
    );
    let client = client_with(item_rows(5));
    assert_eq!(retry_failed_baselines(&db, &client, &clock(), None).unwrap(), 2);
    assert_eq!(client.calls().len(), 2);
}

/// Before v27 the overall call left same_lane_filter out and got lane matchups. Every
/// stored overall bracket is fetched again; lane and item rows are left alone.
#[test]
fn v27_requeues_overall_matchups_fetched_with_the_wrong_filter() {
    let db = TestDb::unmigrated();
    migrate_to(&db, 26).unwrap();
    let era = db.count("SELECT MIN(era_id) FROM patch_eras");
    db.execute_batch("INSERT INTO baseline_snapshots(snapshot_id, fetched_at) VALUES (1, 't'), (2, 't')").unwrap();
    // The last row belongs to an old snapshot nobody reads.
    for (snapshot, era_id, badge_min, badge_max, lane) in
        [(2, era, 50, 59, 0), (2, era, 50, 59, 1), (2, 0, 60, 69, 0), (1, era, 70, 79, 0)]
    {
        db.execute(
            "INSERT INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id, era_id,
               badge_min, badge_max, same_lane, wins, matches, fetched_at)
             VALUES (?, 1, 2, ?, ?, ?, ?, 1, 2, 't')",
            (snapshot, era_id, badge_min, badge_max, lane),
        )
        .unwrap();
    }
    // One of them had already failed and was backing off.
    db.execute_batch(
        "INSERT INTO baseline_fetch_failures VALUES
           (0, 'hero-counter-stats', 60, 0, 3, '2999-01-01T00:00:00+00:00')",
    )
    .unwrap();

    migrate(&db).unwrap();

    let client = FakeClient::new();
    client.add("hero-counter-stats", [matchup_rows(9)]);
    assert_eq!(retry_failed_baselines(&db, &client, &clock(), None).unwrap(), 2);
    assert!(client.calls().iter().all(|url| url.contains("same_lane_filter=false")));
    let mut wins: Vec<(i64, i64, i64)> = db
        .prepare("SELECT era_id, same_lane, wins FROM baseline_hero_matchups WHERE snapshot_id = 2")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    wins.sort();
    assert_eq!(wins, [(0, 0, 9), (era, 0, 9), (era, 1, 1)]);
    assert!(failures(&db).is_empty());
}
