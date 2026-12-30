//! The drain loop: which match is next, and what each kind of answer does to its row.
//! Scenario numbers are those of docs/ingestion-spec.md.

use chrono::{DateTime, TimeDelta, Utc};
use ingest::Error;
use ingest::discovery::{discover_account, discover_all};
use ingest::drain::{
    DEFERRED_RETRY_S, DrainParts, DrainWorker, GAVE_UP_ERROR, MAX_DEFER_AGE_S, Outcome, RefreshAssets, STRIKE_PAUSE_S,
    TRANSIENT_RETRY_S,
};
use rusqlite::Connection;
use rusqlite::types::Value as Sql;
use serde_json::json;
use tracker::http::{BASE_URL, HttpGet, HttpResponse, NetworkError, archive_response};
use tracker::testing::{FakeClient, ManualClock, TestDb, fixture_text, load_fixture, network_error, ok, status};
use tracker::time::{Clock, to_iso};

use crate::discovery::{BROTHER, ME, import_history, track};
use crate::parse::{seed_assets, seed_heroes, stored_body};

type Response = Result<HttpResponse, NetworkError>;

const MATCH: i64 = 86714494;
const UNKNOWN_HERO: i64 = 9999;
const FAR_FUTURE: &str = "2999-01-01T00:00:00+00:00";

// ── Helpers ──────────────────────────────────────────────────────────────────

/// Reference data, one era that covers everything, and my tracked account.
fn populated_db() -> TestDb {
    let db = TestDb::new();
    seed_assets(&db);
    db.execute_batch(
        "DELETE FROM patch_eras; INSERT INTO patch_eras(label, started_at) VALUES ('all', '1970-01-01T00:00:00+00:00');",
    )
    .unwrap();
    track(&db, ME);
    db
}

fn worker_with<'a>(
    conn: &'a Connection,
    client: &'a dyn HttpGet,
    clock: &'a dyn Clock,
    refresh_assets: RefreshAssets,
) -> DrainWorker<'a> {
    DrainWorker::with_parts(conn, client, clock, DrainParts { jitter: Box::new(|| 0.0), refresh_assets })
}

/// No jitter, and a test that needs an asset refresh must say so.
fn worker<'a>(conn: &'a Connection, client: &'a dyn HttpGet, clock: &'a dyn Clock) -> DrainWorker<'a> {
    worker_with(conn, client, clock, |_, _, _| panic!("unexpected asset refresh"))
}

fn enqueue(conn: &Connection, match_id: i64, clock: &ManualClock, columns: &[(&str, Sql)]) {
    conn.execute("INSERT INTO fetch_queue(match_id, discovered_at) VALUES (?, ?)", (match_id, to_iso(clock.now())))
        .unwrap();
    for (column, value) in columns {
        set(conn, match_id, column, value.clone());
    }
}

fn set(conn: &Connection, match_id: i64, column: &str, value: Sql) {
    conn.execute(&format!("UPDATE fetch_queue SET {column} = ? WHERE match_id = ?"), (value, match_id)).unwrap();
}

fn text(value: &str) -> Sql {
    Sql::Text(value.to_string())
}

#[derive(Debug, PartialEq)]
struct Row {
    status: String,
    attempts: i64,
    last_attempt_at: Option<String>,
    next_retry_at: Option<String>,
    last_error: Option<String>,
    deferred_since: Option<String>,
}

fn queue_row(conn: &Connection, match_id: i64) -> Row {
    conn.query_row(
        "SELECT status, attempts, last_attempt_at, next_retry_at, last_error, deferred_since
         FROM fetch_queue WHERE match_id = ?",
        [match_id],
        |row| {
            Ok(Row {
                status: row.get(0)?,
                attempts: row.get(1)?,
                last_attempt_at: row.get(2)?,
                next_retry_at: row.get(3)?,
                last_error: row.get(4)?,
                deferred_since: row.get(5)?,
            })
        },
    )
    .unwrap()
}

/// The recorded metadata, re-keyed to `match_id`.
fn metadata_body(match_id: i64) -> String {
    let mut meta = load_fixture("match_metadata_86714494.json");
    meta["match_info"]["match_id"] = json!(match_id);
    meta.to_string()
}

fn metadata_client(response: Result<HttpResponse, NetworkError>) -> FakeClient {
    let client = FakeClient::new();
    client.add("/metadata", [response]);
    client
}

/// The real answer for a match that is not stored (spike 16).
fn not_stored() -> Result<HttpResponse, NetworkError> {
    status(404, r#"{"status":404,"error":"Match salts not found in Clickhouse and Steam fallback is disabled"}"#)
}

/// A match that is not stored, so that only a call that may ask Steam gets `answers`.
fn add_steam_route(client: &FakeClient, match_id: i64, answers: impl IntoIterator<Item = Response>) {
    client.add(&format!("/v1/matches/{match_id}/metadata?disable_steam=true"), [not_stored()]);
    client.add(&format!("/v1/matches/{match_id}/metadata"), answers);
}

fn steam_client(response: Response) -> FakeClient {
    let client = FakeClient::new();
    add_steam_route(&client, MATCH, [response]);
    client
}

/// The ids of the metadata calls that could reach Steam, in order.
fn asked_steam(client: &FakeClient) -> Vec<i64> {
    let calls = client.calls_matching("/metadata");
    calls.iter().filter_map(|url| url.strip_suffix("/metadata")?.rsplit('/').next()?.parse().ok()).collect()
}

fn in_seconds(clock: &ManualClock, seconds: i64) -> String {
    to_iso(clock.now() + TimeDelta::seconds(seconds))
}

fn has_player(db: &TestDb, match_id: i64, account_id: i64) -> bool {
    db.count(&format!("SELECT COUNT(*) FROM match_players WHERE match_id = {match_id} AND account_id = {account_id}"))
        == 1
}

// ── Scenario 2: a crash mid-transaction ──────────────────────────────────────

#[test]
fn a_crash_mid_write_leaves_nothing_behind_and_a_restart_is_clean() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue(&db, MATCH, &clock, &[]);
    let client = metadata_client(ok(metadata_body(MATCH)));
    // The queue update comes after all the inserts, so failing there is failing with the
    // whole match written but not committed.
    db.execute_batch(
        "CREATE TRIGGER crash BEFORE UPDATE OF status ON fetch_queue
         BEGIN INSERT INTO no_such_table VALUES (1); END;",
    )
    .unwrap();
    assert!(matches!(worker(&db, &client, &clock).step(), Err(Error::Db(_))));
    for table in ["matches", "match_players", "match_item_purchases", "laning_stats", "kill_events"] {
        assert_eq!(db.count(&format!("SELECT COUNT(*) FROM {table}")), 0, "{table}");
    }
    assert_eq!((queue_row(&db, MATCH).status.as_str(), queue_row(&db, MATCH).attempts), ("pending", 0));

    db.execute_batch("DROP TRIGGER crash").unwrap();
    let mut restarted = worker(&db, &client, &clock);
    assert_eq!(restarted.step().unwrap(), Some(Outcome::Fetched));
    assert_eq!(restarted.step().unwrap(), None);
    assert_eq!(db.count("SELECT COUNT(*) FROM matches"), 1);
    assert_eq!(db.count("SELECT COUNT(*) FROM match_players"), 12);
    assert_eq!(queue_row(&db, MATCH).status, "fetched");
}

// ── Scenario 3: 429 ──────────────────────────────────────────────────────────

/// The real bodies (archived 2026-12-05 and 2026-12-30). Rejected calls count against
/// the IP quota, so its own countdown is too short: only a full quiet window clears it.
const IP_QUOTA: &str = r#"{"status":429,"error":{"type":"IP","quota":{"limit":3,"period":3600},"requests":11,"remaining":0,"next_request_in":284}}"#;
const GLOBAL_QUOTA: &str = r#"{"status":429,"error":{"type":"Global","quota":{"limit":300,"period":3600},"requests":300,"remaining":0,"next_request_in":65}}"#;

#[test]
fn a_429_reschedules_its_match_without_an_attempt_or_a_sleep() {
    let with_header = Ok(HttpResponse {
        status: 429,
        headers: vec![("Retry-After".to_string(), "120".to_string())],
        body: String::new(),
    });
    let cases = [
        (with_header, 120),
        (status(429, GLOBAL_QUOTA), 65),
        (status(429, IP_QUOTA), 3600),
        (status(429, ""), 3600),
        (status(429, r#"{"error":{"next_request_in":1e300}}"#), 30 * 86400), // no date can hold it
    ];
    for (response, wait_s) in cases {
        let (db, clock) = (populated_db(), ManualClock::default());
        enqueue(&db, MATCH, &clock, &[]);
        let client = steam_client(response);
        assert_eq!(worker(&db, &client, &clock).drain(None).unwrap(), 2);
        let row = queue_row(&db, MATCH);
        assert_eq!((row.status.as_str(), row.attempts, row.deferred_since), ("deferred", 0, None));
        assert_eq!(row.next_retry_at, Some(in_seconds(&clock, wait_s)));
        assert!(clock.sleeps().is_empty(), "the other loops must go on");
    }
}

/// Only the matches that are not stored need the quota, so everything else goes on
/// without it, old matches too.
#[test]
fn stored_matches_are_fetched_while_the_steam_quota_is_used_up() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue(&db, 104, &clock, &[("priority", Sql::Integer(1))]);
    enqueue(&db, 103, &clock, &[("priority", Sql::Integer(1))]);
    enqueue(&db, 102, &clock, &[("status", text("backfill"))]);
    enqueue(&db, 101, &clock, &[("status", text("backfill"))]);
    let client = FakeClient::new();
    add_steam_route(&client, 104, [status(429, IP_QUOTA), ok(metadata_body(104))]);
    add_steam_route(&client, 101, [ok(metadata_body(101))]);
    for match_id in [102, 103] {
        client.add(&format!("/v1/matches/{match_id}/"), [ok(metadata_body(match_id))]);
    }
    worker(&db, &client, &clock).drain(None).unwrap();
    assert_eq!((queue_row(&db, 103).status, queue_row(&db, 102).status), ("fetched".into(), "fetched".into()));
    assert_eq!(asked_steam(&client), [104], "one refusal, and then nobody asks again");
    // A restarted worker still knows.
    assert_eq!(worker(&db, &client, &clock).step().unwrap(), None);

    clock.advance(3600.0);
    worker(&db, &client, &clock).drain(None).unwrap();
    assert_eq!(asked_steam(&client), [104, 104, 101]);
    assert_eq!(db.count("SELECT COUNT(*) FROM fetch_queue WHERE status = 'fetched'"), 4);
}

/// The quota is a few matches an hour, so the order decides who waits for days.
#[test]
fn steam_is_asked_for_matches_it_has_not_refused_yet_and_for_new_games_first() {
    let (db, clock) = (populated_db(), ManualClock::default());
    let due = text(&to_iso(clock.now()));
    let waiting =
        |priority| [("status", text("deferred")), ("next_retry_at", due.clone()), ("priority", Sql::Integer(priority))];
    enqueue_deferred(&db, 5, &clock, &in_seconds(&clock, -7200)); // refused before
    set(&db, 5, "priority", Sql::Integer(1));
    enqueue(&db, 1, &clock, &waiting(0));
    enqueue(&db, 2, &clock, &waiting(0));
    enqueue(&db, 3, &clock, &waiting(1));
    enqueue(&db, 4, &clock, &[("status", text("backfill"))]);
    let client = FakeClient::new();
    client.add("/metadata", [salts_400()]);
    worker(&db, &client, &clock).drain(Some(4)).unwrap();
    assert_eq!(asked_steam(&client), [3, 2, 1, 5]);
}

/// Uploads of a fresh game's data often arrive within hours, and looking costs no quota.
#[test]
fn a_recent_game_is_looked_up_every_hour_while_the_quota_is_used_up() {
    let (db, clock) = (populated_db(), ManualClock::default());
    let far = in_seconds(&clock, 5 * 86400);
    db.execute("INSERT INTO worker_meta(key, value) VALUES ('steam_quota_paused_until', ?)", [&far]).unwrap();
    enqueue(&db, 200, &clock, &[("priority", Sql::Integer(1))]);
    enqueue(&db, 100, &clock, &[("status", text("backfill"))]);
    let client = metadata_client(not_stored());
    let mut drain = worker(&db, &client, &clock);
    assert_eq!(drain.drain(None).unwrap(), 2);
    clock.advance(3600.0);
    assert_eq!((drain.next_match_id().unwrap(), drain.drain(None).unwrap()), (Some(200), 1)); // not the old one
    clock.advance(3.0 * 86400.0);
    assert_eq!(drain.step().unwrap(), None, "no longer recent");
    assert!(asked_steam(&client).is_empty());
    assert_eq!((queue_row(&db, 200).status.as_str(), queue_row(&db, 200).attempts), ("deferred", 0));
}

/// Trouble at Steam says nothing about the matches deadlock-api has stored.
#[test]
fn a_busy_steam_pauses_only_the_calls_that_need_it() {
    let headers = vec![("Retry-After".to_string(), "900".to_string())];
    let busy = Ok(HttpResponse { status: 503, headers, body: String::new() });
    for (answer, wait_s) in [(busy, 900.0), (network_error("timed out"), 300.0)] {
        let (db, clock) = (populated_db(), ManualClock::default());
        enqueue(&db, 101, &clock, &[("priority", Sql::Integer(1))]);
        enqueue(&db, 100, &clock, &[("priority", Sql::Integer(1))]);
        enqueue(&db, 99, &clock, &[("status", text("backfill"))]);
        let client = FakeClient::new();
        add_steam_route(&client, 101, [answer]);
        add_steam_route(&client, 100, [ok(metadata_body(100))]);
        client.add("/v1/matches/99/", [ok(metadata_body(99))]);
        let mut drain = worker(&db, &client, &clock);
        drain.drain(None).unwrap();
        assert_eq!((asked_steam(&client), queue_row(&db, 99).status), (vec![101], "fetched".to_string()));
        assert_eq!((queue_row(&db, 101).status.as_str(), queue_row(&db, 101).attempts), ("deferred", 0));
        assert_eq!(drain.transient_strikes(), 0);
        clock.advance(wait_s);
        drain.step().unwrap();
        assert_eq!(asked_steam(&client), [101, 100]);
    }
}

#[test]
fn a_deferred_match_stays_deferred_after_a_429() {
    let (db, clock) = (populated_db(), ManualClock::default());
    let since = in_seconds(&clock, -3600);
    enqueue_deferred(&db, MATCH, &clock, &since);
    worker(&db, &metadata_client(status(429, IP_QUOTA)), &clock).step().unwrap();
    let row = queue_row(&db, MATCH);
    assert_eq!((row.status.as_str(), row.deferred_since), ("deferred", Some(since)));
    assert_eq!(row.next_retry_at, Some(in_seconds(&clock, 3600)));
}

#[test]
fn five_429s_in_a_row_stop_every_metadata_call() {
    let (db, clock) = (populated_db(), ManualClock::default());
    for match_id in 100..110 {
        enqueue(&db, match_id, &clock, &[]);
    }
    let client = metadata_client(status(429, IP_QUOTA));
    assert_eq!(worker(&db, &client, &clock).drain(None).unwrap(), 5);
    assert_eq!(worker(&db, &client, &clock).step().unwrap(), None);
    clock.advance(3600.0);
    assert_eq!(worker(&db, &client, &clock).drain(None).unwrap(), 5);
}

// ── Scenario 4: 404s ─────────────────────────────────────────────────────────

/// The nightly revive itself belongs to maintenance; its effect is applied by hand here.
#[test]
fn five_404s_make_a_match_unavailable_until_it_is_revived() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue(&db, MATCH, &clock, &[]);
    let client = steam_client(status(404, "not found"));
    let mut drain = worker(&db, &client, &clock);
    // 10 minutes doubling from the first failure on: 20, 40, 80, 160.
    for (attempt, backoff_s) in [(1, 1200), (2, 2400), (3, 4800), (4, 9600)] {
        assert_eq!(drain.step().unwrap(), Some(Outcome::NotStored));
        assert_eq!(drain.step().unwrap(), Some(Outcome::Failed));
        let row = queue_row(&db, MATCH);
        assert_eq!((row.status.as_str(), row.attempts), ("failed", attempt));
        assert_eq!(row.next_retry_at, Some(in_seconds(&clock, backoff_s)));
        assert_eq!(row.last_error.as_deref(), Some("HTTP 404"));
        assert_eq!(drain.step().unwrap(), None, "not due yet");
        clock.advance(2.0 * 86400.0);
    }
    assert_eq!(drain.step().unwrap(), Some(Outcome::NotStored));
    assert_eq!(drain.step().unwrap(), Some(Outcome::Unavailable));
    assert_eq!((queue_row(&db, MATCH).status.as_str(), queue_row(&db, MATCH).attempts), ("unavailable", 5));
    assert_eq!(drain.step().unwrap(), None);

    set(&db, MATCH, "status", text("pending"));
    set(&db, MATCH, "attempts", Sql::Integer(0));
    let client = metadata_client(ok(metadata_body(MATCH)));
    assert_eq!(worker(&db, &client, &clock).step().unwrap(), Some(Outcome::Fetched));
}

#[test]
fn jitter_is_added_to_the_backoff() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue(&db, MATCH, &clock, &[]);
    let client = metadata_client(status(404, ""));
    let parts = DrainParts { jitter: Box::new(|| 12.5), ..DrainParts::default() };
    DrainWorker::with_parts(&db, &client, &clock, parts).drain(None).unwrap();
    let expected = to_iso(clock.now() + TimeDelta::milliseconds(1_212_500));
    assert_eq!(queue_row(&db, MATCH).next_retry_at, Some(expected));
}

// ── Raw archive (hard rule 2) ────────────────────────────────────────────────

const ARCHIVED: &str = "SELECT COUNT(*) FROM raw_api_responses WHERE url LIKE '%/metadata%'";

#[test]
fn a_good_body_is_archived_only_as_the_matchs_raw_json() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue(&db, MATCH, &clock, &[]);
    let body = metadata_body(MATCH);
    let client = metadata_client(ok(&body));
    assert_eq!(worker(&db, &client, &clock).step().unwrap(), Some(Outcome::Fetched));
    assert_eq!(db.count(ARCHIVED), 0);
    assert_eq!(stored_body(&db, MATCH), body);
}

#[test]
fn an_unusable_body_and_a_failed_response_are_archived() {
    // The 404 is asked about twice: is it stored, and does Steam have it?
    for (response, calls) in [(ok("{not valid json"), 1), (status(404, "{not valid json"), 2)] {
        let (db, clock) = (populated_db(), ManualClock::default());
        enqueue(&db, MATCH, &clock, &[]);
        let client = metadata_client(response);
        assert_eq!(worker(&db, &client, &clock).drain(None).unwrap(), calls);
        assert_eq!(queue_row(&db, MATCH).status, "failed");
        assert_eq!(db.count(ARCHIVED), calls as i64);
        assert_eq!(db.count("SELECT COUNT(*) FROM raw_api_responses WHERE body = '{not valid json'"), calls as i64);
        assert_eq!(db.count("SELECT COUNT(*) FROM matches"), 0);
    }
}

// ── Scenario 5: two tracked accounts in one match ────────────────────────────

#[test]
fn a_match_two_accounts_share_is_fetched_once_and_counts_for_both() {
    let (db, clock) = (populated_db(), ManualClock::default());
    track(&db, BROTHER);
    let client = FakeClient::new();
    for account in [ME, BROTHER] {
        let history = fixture_text(&format!("match_history_{account}.json"));
        client.add(&format!("/v1/players/{account}/match-history"), [ok(history)]);
    }
    for match_id in [86704689, 86707774, MATCH] {
        client.add(&format!("/v1/matches/{match_id}/metadata"), [ok(metadata_body(match_id))]);
    }
    discover_all(&db, &client, &clock).unwrap();
    worker(&db, &client, &clock).drain(None).unwrap();
    assert_eq!(client.calls_matching(&format!("/v1/matches/{MATCH}/metadata")).len(), 1);
    assert!(has_player(&db, MATCH, ME) && has_player(&db, MATCH, BROTHER));
}

/// The archived URL differs from the one old versions of the worker used.
#[test]
fn an_archived_body_can_be_recovered_later() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue(&db, MATCH, &clock, &[]);
    // Unusable on the day, because of a constraint that is gone later.
    db.execute_batch("CREATE TRIGGER refuse BEFORE INSERT ON matches BEGIN SELECT RAISE(ABORT, 'no'); END;").unwrap();
    worker(&db, &metadata_client(ok(metadata_body(MATCH))), &clock).step().unwrap();
    assert_eq!((queue_row(&db, MATCH).status.as_str(), db.count(ARCHIVED)), ("failed", 1));
    db.execute_batch("DROP TRIGGER refuse").unwrap();
    assert_eq!(ingest::reprocess::reprocess_archive(&db, clock.now()).unwrap().matches_recovered, 1);
    assert_eq!(queue_row(&db, MATCH).status, "fetched");
}

// ── Transient failures ───────────────────────────────────────────────────────

#[test]
fn five_500s_in_a_row_pause_the_drain_and_spend_no_attempts() {
    let (db, clock) = (populated_db(), ManualClock::default());
    let client = FakeClient::new();
    for match_id in 100..105 {
        enqueue(&db, match_id, &clock, &[]);
        client.add(&format!("/v1/matches/{match_id}/metadata"), [status(500, "server error")]);
        clock.advance(1.0); // the oldest discovery is drained first
    }
    enqueue(&db, MATCH, &clock, &[]);
    client.add("/metadata", [ok(metadata_body(MATCH))]);
    let mut drain = worker(&db, &client, &clock);

    for (match_id, strikes) in [(100, 1), (101, 2), (102, 3), (103, 4), (104, 0)] {
        assert_eq!(drain.step().unwrap(), Some(Outcome::Transient));
        let row = queue_row(&db, match_id);
        assert_eq!((row.status.as_str(), row.attempts), ("failed", 0));
        assert_eq!(row.next_retry_at, Some(in_seconds(&clock, TRANSIENT_RETRY_S)));
        assert_eq!(drain.transient_strikes(), strikes);
    }
    assert_eq!(drain.step().unwrap(), None);
    assert_eq!(worker(&db, &client, &clock).step().unwrap(), None, "a restart keeps the pause");
    assert!(clock.sleeps().is_empty());
    clock.advance(STRIKE_PAUSE_S);
    set(&db, 104, "next_retry_at", text(FAR_FUTURE));
    db.execute("UPDATE fetch_queue SET next_retry_at = ? WHERE status = 'failed'", [FAR_FUTURE]).unwrap();
    assert_eq!(drain.step().unwrap(), Some(Outcome::Fetched));
}

/// Any answer shows the service is up, not only a 200.
#[test]
fn a_404_resets_the_strikes() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue(&db, 101, &clock, &[]);
    enqueue(&db, 100, &clock, &[]);
    let client = FakeClient::new();
    client.add("/v1/matches/101/", [status(502, "")]);
    client.add("/v1/matches/100/", [status(404, "not found")]);
    let mut drain = worker(&db, &client, &clock);
    drain.step().unwrap();
    assert_eq!(drain.transient_strikes(), 1);
    drain.step().unwrap();
    assert_eq!(drain.transient_strikes(), 0);
}

/// A match the server can never answer for must not cost a request every five minutes.
#[test]
fn repeated_transient_failures_of_one_match_back_off_to_an_hour() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue(&db, MATCH, &clock, &[]);
    let client = metadata_client(status(504, ""));
    for wait_s in [300, 600, 1200, 2400, 3600, 3600] {
        // A new worker each time, so that the strikes never add up to a pause.
        assert_eq!(worker(&db, &client, &clock).step().unwrap(), Some(Outcome::Transient));
        assert_eq!(queue_row(&db, MATCH).next_retry_at, Some(in_seconds(&clock, wait_s)));
        clock.advance(wait_s as f64);
    }
    assert_eq!(queue_row(&db, MATCH).attempts, 0);
}

/// "Steam is busy. Retry after the delay in the Retry-After header."
#[test]
fn a_503_waits_at_least_as_long_as_it_asks() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue(&db, MATCH, &clock, &[]);
    let headers = vec![("Retry-After".to_string(), "900".to_string())];
    let client = metadata_client(Ok(HttpResponse { status: 503, headers, body: String::new() }));
    worker(&db, &client, &clock).step().unwrap();
    assert_eq!(queue_row(&db, MATCH).next_retry_at, Some(in_seconds(&clock, 900)));
}

#[test]
fn a_success_resets_the_strikes() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue(&db, 100, &clock, &[]);
    clock.advance(1.0);
    enqueue(&db, MATCH, &clock, &[]);
    let client = FakeClient::new();
    client.add("/v1/matches/100/metadata", [status(502, "")]);
    client.add("/metadata", [ok(metadata_body(MATCH))]);
    let mut drain = worker(&db, &client, &clock);
    drain.step().unwrap();
    assert_eq!(drain.transient_strikes(), 1);
    drain.step().unwrap();
    assert_eq!(drain.transient_strikes(), 0);
}

#[test]
fn a_5xx_or_network_error_retries_in_five_minutes_without_an_attempt() {
    for response in [status(503, ""), network_error("timed out")] {
        let (db, clock) = (populated_db(), ManualClock::default());
        enqueue(&db, MATCH, &clock, &[]);
        let client = metadata_client(response);
        assert_eq!(worker(&db, &client, &clock).step().unwrap(), Some(Outcome::Transient));
        let row = queue_row(&db, MATCH);
        assert_eq!(row.next_retry_at, Some(in_seconds(&clock, TRANSIENT_RETRY_S)));
        assert_eq!((row.attempts, row.last_error.as_deref()), (0, Some("transient")));
    }
}

// ── Deferral: a 400 about replay salts means "not parsed yet" ────────────────

fn salts_400() -> Result<HttpResponse, NetworkError> {
    status(400, r#"{"error":"Match salts for match 86714494 cannot be fetched","status":400}"#)
}

#[test]
fn a_match_not_parsed_yet_is_deferred_without_an_attempt() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue(&db, MATCH, &clock, &[]);
    // The API has said the same thing in two ways.
    let as_404 = status(404, r#"{"status":404,"error":"Failed to fetch match salts for match 86714494"}"#);
    let client = FakeClient::new();
    add_steam_route(&client, MATCH, [salts_400(), as_404]);
    let mut drain = worker(&db, &client, &clock);
    assert_eq!(drain.step().unwrap(), Some(Outcome::NotStored));
    assert_eq!(queue_row(&db, MATCH).deferred_since, None, "the 14 days start when Steam has said no");
    assert_eq!(drain.step().unwrap(), Some(Outcome::Deferred));
    let row = queue_row(&db, MATCH);
    assert_eq!((row.status.as_str(), row.attempts), ("deferred", 0));
    assert_eq!(drain.transient_strikes(), 0);
    let first_deferral = to_iso(clock.now());
    assert_eq!(row.deferred_since.as_ref(), Some(&first_deferral));
    assert_eq!(row.next_retry_at, Some(in_seconds(&clock, DEFERRED_RETRY_S)));

    // Deferring again keeps the date of the first time.
    clock.advance(DEFERRED_RETRY_S as f64);
    assert_eq!(drain.step().unwrap(), Some(Outcome::Deferred));
    assert_eq!(queue_row(&db, MATCH).deferred_since, Some(first_deferral));
}

fn enqueue_deferred(db: &TestDb, match_id: i64, clock: &ManualClock, since: &str) {
    let now = text(&to_iso(clock.now()));
    enqueue(
        db,
        match_id,
        clock,
        &[("status", text("deferred")), ("next_retry_at", now), ("deferred_since", text(since))],
    );
}

#[test]
fn a_deferred_match_that_parses_later_is_ingested() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue_deferred(&db, MATCH, &clock, &to_iso(clock.now()));
    let client = metadata_client(ok(metadata_body(MATCH)));
    assert_eq!(worker(&db, &client, &clock).step().unwrap(), Some(Outcome::Fetched));
    assert_eq!(queue_row(&db, MATCH).status, "fetched");
    assert!(has_player(&db, MATCH, ME));
}

#[test]
fn a_match_deferred_too_long_is_given_up_without_spending_attempts() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue_deferred(&db, MATCH, &clock, &in_seconds(&clock, -MAX_DEFER_AGE_S - 3600));
    let client = metadata_client(salts_400());
    assert_eq!(worker(&db, &client, &clock).step().unwrap(), Some(Outcome::Unavailable));
    let row = queue_row(&db, MATCH);
    assert_eq!((row.status.as_str(), row.attempts), ("unavailable", 0));
    assert_eq!(row.last_error.as_deref(), Some(GAVE_UP_ERROR));
}

#[test]
fn a_400_about_anything_else_is_the_matchs_fault() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue(&db, MATCH, &clock, &[]);
    let client = metadata_client(status(400, r#"{"error":"bad request","status":400}"#));
    assert_eq!(worker(&db, &client, &clock).drain(None).unwrap(), 2);
    assert_eq!(queue_row(&db, MATCH).status, "failed");
    assert_eq!(queue_row(&db, MATCH).attempts, 1);
}

// ── Scenario 6: a 200 that is not a match ────────────────────────────────────

#[test]
fn a_bad_payload_fails_its_match_and_the_next_one_is_drained() {
    let mut wrong_type = load_fixture("match_metadata_86714494.json");
    wrong_type["match_info"]["players"][3] = json!("not a player");
    // Two players in one slot parse, but break the primary key mid-insert.
    let mut same_slot = load_fixture("match_metadata_86714494.json");
    same_slot["match_info"]["players"][1]["player_slot"] = same_slot["match_info"]["players"][0]["player_slot"].clone();

    for body in ["", "not json", "{}", "[]", &wrong_type.to_string(), &same_slot.to_string()] {
        let (db, clock) = (populated_db(), ManualClock::default());
        enqueue(&db, 55555, &clock, &[]);
        clock.advance(1.0);
        enqueue(&db, MATCH, &clock, &[]);
        let client = FakeClient::new();
        client.add("/v1/matches/55555/metadata", [ok(body)]);
        client.add("/metadata", [ok(metadata_body(MATCH))]);
        assert_eq!(worker(&db, &client, &clock).drain(None).unwrap(), 2);
        let poison = queue_row(&db, 55555);
        assert_eq!((poison.status.as_str(), poison.attempts), ("failed", 1));
        assert!(poison.last_error.unwrap().starts_with("bad payload: "));
        assert_eq!(queue_row(&db, MATCH).status, "fetched");
        assert!(has_player(&db, MATCH, ME));
        assert_eq!(db.count("SELECT COUNT(*) FROM match_players"), 12);
    }
}

#[test]
fn five_bad_payloads_make_a_match_unavailable() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue(&db, MATCH, &clock, &[]);
    let client = metadata_client(ok("not json"));
    let mut drain = worker(&db, &client, &clock);
    for attempt in 1..=5 {
        drain.step().unwrap();
        let expected = if attempt < 5 { "failed" } else { "unavailable" };
        let row = queue_row(&db, MATCH);
        assert_eq!((row.status.as_str(), row.attempts), (expected, attempt));
        clock.advance(2.0 * 86400.0);
    }
    assert_eq!(drain.step().unwrap(), None);
}

// ── Scenario 7: a hero newer than the last asset refresh ─────────────────────

fn body_with_unknown_hero(match_id: i64) -> String {
    let mut meta = load_fixture("match_metadata_86714494.json");
    meta["match_info"]["match_id"] = json!(match_id);
    meta["match_info"]["players"][0]["hero_id"] = json!(UNKNOWN_HERO);
    meta.to_string()
}

fn unknown_hero_name(db: &TestDb) -> String {
    db.query_row("SELECT name FROM heroes WHERE hero_id = 9999", [], |row| row.get(0)).unwrap()
}

/// Requests the heroes so that refreshes can be counted, and learns nothing.
fn refresh_learning_nothing(conn: &Connection, client: &dyn HttpGet, now: DateTime<Utc>) -> ingest::Result<()> {
    let response = client.get("/v1/assets/heroes")?;
    archive_response(conn, "/v1/assets/heroes", response.status, &response.body, &to_iso(now))?;
    Ok(())
}

fn refresh_learning_the_hero(conn: &Connection, client: &dyn HttpGet, now: DateTime<Utc>) -> ingest::Result<()> {
    refresh_learning_nothing(conn, client, now)?;
    seed_heroes(conn, [UNKNOWN_HERO]);
    Ok(())
}

#[test]
fn an_unknown_hero_is_learned_from_a_refresh_or_gets_a_placeholder() {
    let cases: [(RefreshAssets, _, &str); 4] = [
        (refresh_learning_the_hero, ok("[]"), "Hero9999"),
        (refresh_learning_nothing, ok("[]"), "Unknown hero 9999"),
        (refresh_learning_nothing, network_error("timed out"), "Unknown hero 9999"),
        (
            |_, client, _| {
                client.get("/v1/assets/heroes")?;
                Err(Error::Shape("bad assets".into()))
            },
            ok(""),
            "Unknown hero 9999",
        ),
    ];
    for (refresh, assets_response, expected_name) in cases {
        let (db, clock) = (populated_db(), ManualClock::default());
        enqueue(&db, MATCH, &clock, &[]);
        let client = metadata_client(ok(body_with_unknown_hero(MATCH)));
        client.add("/v1/assets/heroes", [assets_response]);
        assert_eq!(worker_with(&db, &client, &clock, refresh).step().unwrap(), Some(Outcome::Fetched));
        assert_eq!(client.calls_matching("assets/heroes").len(), 1);
        assert_eq!(unknown_hero_name(&db), expected_name);
        assert_eq!(db.count("SELECT COUNT(*) FROM match_players WHERE hero_id = 9999"), 1);
    }
}

#[test]
fn assets_are_refreshed_at_most_once_per_run() {
    let (db, clock) = (populated_db(), ManualClock::default());
    let client = FakeClient::new();
    client.add("/v1/assets/heroes", [network_error("timed out")]);
    for match_id in [61000, 61001] {
        enqueue(&db, match_id, &clock, &[]);
        client.add(&format!("/v1/matches/{match_id}/metadata"), [ok(body_with_unknown_hero(match_id))]);
    }
    // Forget the placeholder, so the second match finds its hero unknown again.
    let mut drain = worker_with(&db, &client, &clock, refresh_learning_nothing);
    drain.step().unwrap();
    db.execute_batch("UPDATE match_players SET hero_id = 7; DELETE FROM heroes WHERE hero_id = 9999;").unwrap();
    assert_eq!(drain.step().unwrap(), Some(Outcome::Fetched));
    assert_eq!(client.calls_matching("assets/heroes").len(), 1);
    assert_eq!(db.count("SELECT COUNT(*) FROM matches"), 2);
}

/// The whole path with the real refresh, as `DrainWorker::new` sets it up.
#[test]
fn the_default_worker_learns_a_new_hero_from_the_assets_api() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue(&db, MATCH, &clock, &[]);
    let client = metadata_client(ok(body_with_unknown_hero(MATCH)));
    let mut heroes = load_fixture("assets_heroes_match.json");
    heroes.as_array_mut().unwrap().push(json!({
        "id": UNKNOWN_HERO, "name": "Freshly Released", "class_name": "hero_new", "images": {},
        "disabled": false, "player_selectable": true,
    }));
    client.add("/v1/assets/heroes", [ok(heroes)]);
    client.add("/v1/assets/items", [ok(fixture_text("assets_items_match.json"))]);
    client.add("/v1/assets/ranks", [ok(fixture_text("assets_ranks.json"))]);
    assert_eq!(DrainWorker::new(&db, &client, &clock).step().unwrap(), Some(Outcome::Fetched));
    assert_eq!(client.calls_matching("assets/heroes").len(), 1);
    assert_eq!(unknown_hero_name(&db), "Freshly Released");
}

// ── Which match is next ──────────────────────────────────────────────────────

/// The match a step would fetch now. The client has no routes, so nothing is fetched.
fn next(db: &TestDb, clock: &ManualClock) -> Option<i64> {
    worker(db, &FakeClient::new(), clock).next_match_id().unwrap()
}

fn mark_fetched(db: &TestDb, match_id: i64) {
    set(db, match_id, "status", text("fetched"));
}

fn backfill_for(account_id: i64) -> [(&'static str, Sql); 2] {
    [("status", text("backfill")), ("discovered_for_account", Sql::Integer(account_id))]
}

fn prioritized_for(account_id: i64) -> [(&'static str, Sql); 2] {
    [("priority", Sql::Integer(1)), ("discovered_for_account", Sql::Integer(account_id))]
}

#[test]
fn deferred_work_waits_for_fresh_work_and_for_its_retry_time() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue_deferred(&db, 111, &clock, &to_iso(clock.now()));
    enqueue(&db, 222, &clock, &[]);
    assert_eq!(next(&db, &clock), Some(222));
    mark_fetched(&db, 222);
    assert_eq!(next(&db, &clock), Some(111));
    set(&db, 111, "next_retry_at", text(FAR_FUTURE));
    assert_eq!(next(&db, &clock), None);
}

/// Scenario 13.
#[test]
fn backfill_waits_for_all_fresh_work() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue(&db, 100, &clock, &backfill_for(ME));
    enqueue(&db, 50, &clock, &[]);
    assert_eq!(next(&db, &clock), Some(50));
    mark_fetched(&db, 50);
    enqueue(&db, 60, &clock, &[("status", text("failed")), ("next_retry_at", text(&to_iso(clock.now())))]);
    assert_eq!(next(&db, &clock), Some(60));
    set(&db, 60, "next_retry_at", text(FAR_FUTURE));
    assert_eq!(next(&db, &clock), Some(100));
}

/// While Steam can be asked, that goes first: the quota is wasted if nobody uses it, and
/// after a few matches it is used up and backfill has its turn.
#[test]
fn deferred_beats_backfill_only_while_steam_can_be_asked() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue_deferred(&db, 111, &clock, &to_iso(clock.now()));
    enqueue(&db, 222, &clock, &backfill_for(ME));
    assert_eq!(next(&db, &clock), Some(111));
    let until = in_seconds(&clock, 60);
    db.execute("INSERT INTO worker_meta(key, value) VALUES ('steam_quota_paused_until', ?)", [&until]).unwrap();
    assert_eq!(next(&db, &clock), Some(222));
}

#[test]
fn backfill_is_fair_across_accounts_and_newest_first() {
    let (db, clock) = (populated_db(), ManualClock::default());
    track(&db, BROTHER);
    for (match_id, owner) in [(200, ME), (210, ME), (205, BROTHER)] {
        enqueue(&db, match_id, &clock, &backfill_for(owner));
    }
    let served_now = |account: i64| {
        db.execute("UPDATE sync_state SET last_drained_at = ? WHERE account_id = ?", (to_iso(clock.now()), account))
            .unwrap()
    };
    served_now(BROTHER);
    assert_eq!(next(&db, &clock), Some(210)); // I was never served
    clock.advance(10.0);
    mark_fetched(&db, 210);
    served_now(ME);
    assert_eq!(next(&db, &clock), Some(205));
}

#[test]
fn prioritized_work_without_an_owner_is_still_drained() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue(&db, 700, &clock, &[("priority", Sql::Integer(1))]);
    assert_eq!(next(&db, &clock), Some(700));
}

#[test]
fn unprioritized_work_goes_by_discovery_then_newest() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue(&db, 300, &clock, &[]);
    enqueue(&db, 400, &clock, &[]);
    clock.advance(60.0);
    enqueue(&db, 500, &clock, &[]);
    assert_eq!(next(&db, &clock), Some(400));
}

#[test]
fn prioritized_work_beats_older_unprioritized_work() {
    let (db, clock) = (populated_db(), ManualClock::default());
    enqueue(&db, 900, &clock, &[]);
    clock.advance(60.0);
    enqueue(&db, 800, &clock, &prioritized_for(ME));
    assert_eq!(next(&db, &clock), Some(800));
}

/// Scenario 11.
#[test]
fn the_first_fetch_after_an_import_is_the_newest_match() {
    let (db, clock) = (populated_db(), ManualClock::default());
    let client = metadata_client(ok(metadata_body(1059)));
    client.add("match-history", [ok(import_history(60, 1000))]);
    discover_account(&db, &client, ME, clock.now()).unwrap();
    assert_eq!(worker(&db, &client, &clock).step().unwrap(), Some(Outcome::Fetched));
    assert_eq!(client.calls_matching("/metadata"), [format!("{BASE_URL}/v1/matches/1059/metadata?disable_steam=true")]);
}

/// A clock that moves a second per reading: the round-robin cursor is a time, so time
/// has to pass between fetches, as it does under the rate limit.
struct TickingClock(ManualClock);

impl Clock for TickingClock {
    fn now(&self) -> DateTime<Utc> {
        self.0.advance(1.0);
        self.0.now()
    }
    fn sleep(&self, seconds: f64) {
        self.0.sleep(seconds);
    }
}

/// Scenario 12.
#[test]
fn two_simultaneous_imports_take_turns() {
    let (db, clock) = (populated_db(), TickingClock(ManualClock::default()));
    track(&db, BROTHER);
    let client = FakeClient::new();
    client.add("/v1/players/891231519/match-history", [ok(import_history(300, 1000))]);
    client.add("/v1/players/890069947/match-history", [ok(import_history(300, 5000))]);
    for match_id in [1299, 1298, 1297, 5299, 5298, 5297] {
        client.add(&format!("/v1/matches/{match_id}/metadata"), [ok(metadata_body(match_id))]);
    }
    for account in [ME, BROTHER] {
        discover_account(&db, &client, account, clock.now()).unwrap();
    }
    assert_eq!(worker(&db, &client, &clock).drain(Some(6)).unwrap(), 6);
    let fetched: Vec<String> = client
        .calls_matching("/metadata")
        .iter()
        .map(|url| url.trim_end_matches("/metadata?disable_steam=true").rsplit('/').next().unwrap().to_string())
        .collect();
    // Neither was served before, so the lower account id starts.
    assert_eq!(fetched, ["5299", "1299", "5298", "1298", "5297", "1297"]);
    assert_eq!(db.count("SELECT COUNT(*) FROM sync_state WHERE last_drained_at IS NOT NULL"), 2);
}

#[test]
fn a_failed_fetch_uses_up_the_accounts_turn_too() {
    for (response, outcome) in [(status(404, ""), Outcome::NotStored), (status(429, ""), Outcome::RateLimited)] {
        let (db, clock) = (populated_db(), ManualClock::default());
        enqueue(&db, 700, &clock, &prioritized_for(ME));
        let client = metadata_client(response);
        assert_eq!(worker(&db, &client, &clock).step().unwrap(), Some(outcome));
        let stamp: Option<String> = db
            .query_row("SELECT last_drained_at FROM sync_state WHERE account_id = ?", [ME], |row| row.get(0))
            .unwrap();
        assert_eq!(stamp, Some(to_iso(clock.now())));
    }
}

#[test]
fn an_empty_queue_has_nothing_to_do() {
    let (db, clock) = (populated_db(), ManualClock::default());
    assert_eq!(worker(&db, &FakeClient::new(), &clock).step().unwrap(), None);
}
