//! Nightly maintenance and the baseline refresh.

use std::collections::BTreeSet;

use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use ingest::drain::{DrainWorker, GAVE_UP_ERROR, Outcome};
use ingest::maintenance::baselines::{
    ALL_TIME_ERA_ID, DAY_S, DECADE_BRACKETS, EraSpan, MONTHLY_S, WEEKLY_S, refresh_baselines, refresh_due,
};
use ingest::maintenance::{
    MONTHLY_REVIVE_S, delete_expired_sessions, refresh_assets, revive_gave_up, revive_unavailable, run_fast_maintenance,
};
use tracker::config::Config;
use tracker::testing::{FakeClient, ManualClock, TestDb, fixture_text, load_fixture, network_error, ok, status};
use tracker::time::{Clock, to_iso};

const N_BRACKETS: usize = DECADE_BRACKETS.len();
/// The two seeded eras and the all-time span.
const N_SPANS: usize = 3;
/// Per bracket: all matchups, lane matchups, items. Then one call for hero totals.
pub const CALLS_PER_SPAN: usize = 3 * N_BRACKETS + 1;
const COUNT_MATCHUPS: &str = "SELECT COUNT(*) FROM baseline_hero_matchups";
const COUNT_ITEMS: &str = "SELECT COUNT(*) FROM baseline_hero_item_stats";

fn noon() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 6, 11, 12, 0, 0).unwrap()
}

fn unix(year: i32, month: u32, day: u32) -> i64 {
    Utc.with_ymd_and_hms(year, month, day, 0, 0, 0).unwrap().timestamp()
}

/// Replace the curated eras with two, so that span counts are small. Returns their ids.
pub fn seed_two_eras(db: &TestDb) -> (i64, i64) {
    db.execute_batch(
        "DELETE FROM patch_eras;
         INSERT INTO patch_eras(label, started_at) VALUES
           ('jan', '2026-01-01T00:00:00+00:00'), ('jun', '2026-06-01T00:00:00+00:00');",
    )
    .unwrap();
    let id = |label: &str| db.count(&format!("SELECT era_id FROM patch_eras WHERE label = '{label}'"));
    (id("jan"), id("jun"))
}

/// Settings whose state files land in the test's own temporary folder.
pub fn test_config(db: &TestDb) -> Config {
    Config { state_dir: db.path.parent().unwrap().to_path_buf(), ..Config::default() }
}

fn fixture_len(name: &str) -> usize {
    load_fixture(name).as_array().unwrap().len()
}

fn ints(db: &TestDb, sql: &str) -> BTreeSet<i64> {
    db.prepare(sql).unwrap().query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect()
}

fn queue_status(db: &TestDb, match_id: i64) -> (String, i64) {
    db.query_row("SELECT status, attempts FROM fetch_queue WHERE match_id = ?", [match_id], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })
    .unwrap()
}

fn queue_unavailable(db: &TestDb, match_id: i64, last_attempt_at: &str) {
    db.execute(
        "INSERT INTO fetch_queue(match_id, discovered_at, status, attempts, last_attempt_at)
         VALUES (?1, ?2, 'unavailable', 5, ?2)",
        (match_id, last_attempt_at),
    )
    .unwrap();
}

fn queue_gave_up(db: &TestDb, match_id: i64, at: &str) {
    db.execute(
        "INSERT INTO fetch_queue(match_id, discovered_at, status, attempts, last_attempt_at,
                                 deferred_since, last_error)
         VALUES (?1, ?2, 'unavailable', 0, ?2, ?2, ?3)",
        (match_id, at, GAVE_UP_ERROR),
    )
    .unwrap();
}

fn set_last_gave_up_revive(db: &TestDb, at: DateTime<Utc>) {
    db.execute("INSERT INTO worker_meta(key, value) VALUES('last_gave_up_revive_at', ?)", [to_iso(at)]).unwrap();
}

// Second chances for unavailable matches

#[test]
fn revive_only_touches_rows_older_than_24h() {
    let db = TestDb::new();
    queue_unavailable(&db, 1, "2026-06-10T11:00:00+00:00"); // 25 h old
    queue_unavailable(&db, 2, "2026-06-11T06:00:00+00:00"); // 6 h old

    assert_eq!(revive_unavailable(&db, noon()).unwrap(), 1);

    assert_eq!(queue_status(&db, 1), ("pending".into(), 0));
    assert_eq!(queue_status(&db, 2), ("unavailable".into(), 5));
}

#[test]
fn nightly_revive_skips_gave_up_rows() {
    let db = TestDb::new();
    queue_unavailable(&db, 1, "2026-06-10T11:00:00+00:00");
    queue_gave_up(&db, 2, "2026-05-01T00:00:00+00:00");

    assert_eq!(revive_unavailable(&db, noon()).unwrap(), 1);

    assert_eq!(queue_status(&db, 1).0, "pending");
    assert_eq!(queue_status(&db, 2).0, "unavailable");
}

#[test]
fn monthly_revive_resets_gave_up_rows_when_due() {
    let db = TestDb::new();
    queue_gave_up(&db, 2, "2026-05-01T00:00:00+00:00");

    assert_eq!(revive_gave_up(&db, noon()).unwrap(), 1); // no earlier run recorded

    assert_eq!(queue_status(&db, 2), ("pending".into(), 0));
    assert_eq!(db.count("SELECT COUNT(*) FROM fetch_queue WHERE deferred_since IS NULL AND last_error IS NULL"), 1);
    let stamp: String = db
        .query_row("SELECT value FROM worker_meta WHERE key = 'last_gave_up_revive_at'", [], |row| row.get(0))
        .unwrap();
    assert_eq!(stamp, to_iso(noon()));
}

#[test]
fn monthly_revive_is_a_no_op_when_run_recently() {
    let db = TestDb::new();
    queue_gave_up(&db, 2, "2026-05-01T00:00:00+00:00");
    set_last_gave_up_revive(&db, noon() - TimeDelta::days(1));

    assert_eq!(revive_gave_up(&db, noon()).unwrap(), 0);
    assert_eq!(queue_status(&db, 2).0, "unavailable");
}

#[test]
fn monthly_revive_is_due_after_a_month() {
    let db = TestDb::new();
    queue_gave_up(&db, 2, "2026-01-01T00:00:00+00:00");
    set_last_gave_up_revive(&db, noon() - TimeDelta::seconds(MONTHLY_REVIVE_S + 1));

    assert_eq!(revive_gave_up(&db, noon()).unwrap(), 1);
}

/// Ingestion-spec scenario 4: five 404s make a match unavailable, and maintenance gives
/// it another chance.
#[test]
fn five_404s_then_unavailable_then_revived() {
    const MATCH: i64 = 86714494;
    let db = TestDb::new();
    let clock = ManualClock::default();
    let heroes = load_fixture("assets_heroes_match.json");
    let items = load_fixture("assets_items_match.json");
    tracker::reference::load_heroes(&db, heroes.as_array().unwrap(), "2026-06-11T00:00:00+00:00").unwrap();
    tracker::reference::load_items(&db, items.as_array().unwrap(), "2026-06-11T00:00:00+00:00").unwrap();
    db.execute("INSERT INTO fetch_queue(match_id, discovered_at) VALUES (?, ?)", (MATCH, to_iso(clock.now()))).unwrap();
    let missing = FakeClient::new();
    missing.add("/metadata", [status(404, "not found")]);
    let mut worker = DrainWorker::new(&db, &missing, &clock);

    for attempt in 1..=5 {
        let (outcome, expected) =
            if attempt < 5 { (Outcome::Failed, "failed") } else { (Outcome::Unavailable, "unavailable") };
        assert_eq!(worker.step().unwrap(), Some(Outcome::NotStored));
        assert_eq!(worker.step().unwrap(), Some(outcome));
        assert_eq!(queue_status(&db, MATCH), (expected.into(), attempt));
        if attempt < 5 {
            let retry_at: String = db.query_row("SELECT next_retry_at FROM fetch_queue", [], |row| row.get(0)).unwrap();
            assert!(retry_at > to_iso(clock.now()));
            clock.advance(2.0 * 86_400.0); // past any backoff
        }
    }
    assert_eq!(worker.step().unwrap(), None); // unavailable rows are left alone

    clock.advance(25.0 * 3600.0);
    assert_eq!(revive_unavailable(&db, clock.now()).unwrap(), 1);
    assert_eq!(queue_status(&db, MATCH), ("pending".into(), 0));

    let found = FakeClient::new();
    found.add("/metadata", [ok(fixture_text("match_metadata_86714494.json"))]);
    assert_eq!(DrainWorker::new(&db, &found, &clock).step().unwrap(), Some(Outcome::Fetched));
    assert_eq!(queue_status(&db, MATCH).0, "fetched");
}

// Baseline refresh: every era span, in decade brackets

/// Routes for the three analytics endpoints, with real rows for matchups and items.
pub fn add_baseline_routes(client: &FakeClient) {
    client.add("hero-counter-stats", [ok(fixture_text("counter_stats.json"))]);
    client.add("item-stats", [ok(fixture_text("item_stats_bucket_hero.json"))]);
    client.add("hero-stats", [ok("[]")]);
}

fn baseline_client() -> FakeClient {
    let client = FakeClient::new();
    add_baseline_routes(&client);
    client
}

#[test]
fn refresh_writes_decade_brackets_for_every_era() {
    let db = TestDb::new();
    let (jan, jun) = seed_two_eras(&db);
    let clock = ManualClock::at(noon());
    let client = baseline_client();

    assert_eq!(refresh_baselines(&db, &client, &clock, None).unwrap(), N_SPANS);

    let calls = client.calls_matching("hero-counter-stats");
    assert_eq!(calls.len(), 2 * N_BRACKETS * N_SPANS);
    let containing = |parts: &[&str]| calls.iter().filter(|url| parts.iter().all(|p| url.contains(p))).count();
    // The filter is on every call: the API's default is true, so leaving it out would
    // return lane matchups under the overall label.
    assert_eq!(containing(&["same_lane_filter=true"]), N_BRACKETS * N_SPANS);
    assert_eq!(containing(&["same_lane_filter=false"]), N_BRACKETS * N_SPANS);
    let always =
        ["min_unix_timestamp=", "max_unix_timestamp=", "min_average_badge=", "max_average_badge=", "game_mode=normal"];
    assert_eq!(containing(&always), calls.len());
    // Each era ends where the next begins, the open one and the all-time span now.
    let now = noon().timestamp();
    for (start, end) in [(unix(2026, 1, 1), unix(2026, 6, 1)), (unix(2026, 6, 1), now), (0, now)] {
        let window = format!("min_unix_timestamp={start}&max_unix_timestamp={end}&");
        assert_eq!(containing(&[&window]), 2 * N_BRACKETS, "{window}");
    }

    let brackets: BTreeSet<(i64, i64)> = db
        .prepare("SELECT DISTINCT badge_min, badge_max FROM baseline_hero_matchups")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(brackets, BTreeSet::from(DECADE_BRACKETS));
    assert_eq!(ints(&db, "SELECT DISTINCT same_lane FROM baseline_hero_matchups"), BTreeSet::from([0, 1]));
    assert_eq!(
        ints(&db, "SELECT DISTINCT era_id FROM baseline_hero_matchups"),
        BTreeSet::from([jan, jun, ALL_TIME_ERA_ID])
    );
    let expected_rows = 2 * N_BRACKETS * N_SPANS * fixture_len("counter_stats.json");
    assert_eq!(db.count(COUNT_MATCHUPS), expected_rows as i64);
    // One snapshot, which every row belongs to.
    let snapshots = ints(&db, "SELECT snapshot_id FROM baseline_snapshots");
    assert_eq!(snapshots.len(), 1);
    assert_eq!(ints(&db, "SELECT DISTINCT snapshot_id FROM baseline_hero_matchups"), snapshots);
    // Archived before parsing (hard rule 2).
    assert_eq!(
        db.count("SELECT COUNT(*) FROM raw_api_responses WHERE url LIKE '%hero-counter-stats%'"),
        calls.len() as i64
    );
}

#[test]
fn item_baselines_use_one_call_per_bracket_and_span() {
    let db = TestDb::new();
    seed_two_eras(&db);
    let client = baseline_client();

    refresh_baselines(&db, &client, &ManualClock::at(noon()), None).unwrap();

    let calls = client.calls_matching("item-stats");
    assert_eq!(calls.len(), N_BRACKETS * N_SPANS);
    for url in &calls {
        for part in [
            "bucket=hero",
            "min_unix_timestamp=",
            "max_unix_timestamp=",
            "min_average_badge=",
            "max_average_badge=",
            "game_mode=normal",
        ] {
            assert!(url.contains(part), "{part} missing from {url}");
        }
    }
    assert_eq!(db.count(COUNT_ITEMS), (N_BRACKETS * N_SPANS * fixture_len("item_stats_bucket_hero.json")) as i64);
    assert_eq!(
        ints(&db, "SELECT DISTINCT badge_min FROM baseline_hero_item_stats"),
        DECADE_BRACKETS.iter().map(|bracket| bracket.0).collect()
    );
    // The `bucket` field is the hero, and avg_buy_time_s becomes avg_purchase_s.
    let fixture = load_fixture("item_stats_bucket_hero.json");
    let heroes = fixture.as_array().unwrap().iter().map(|row| row["bucket"].as_i64().unwrap()).collect();
    assert_eq!(ints(&db, "SELECT DISTINCT hero_id FROM baseline_hero_item_stats"), heroes);
    assert_eq!(db.count("SELECT COUNT(*) FROM baseline_hero_item_stats WHERE avg_purchase_s IS NULL"), 0);
}

/// A 200 may carry an empty or truncated body. The first matchup or item call gets one
/// here: only that call's rows may be missing, and the call is recorded for a retry.
#[test]
fn an_unusable_200_body_costs_one_call() {
    let matchups = fixture_text("counter_stats.json");
    let items = fixture_text("item_stats_bucket_hero.json");
    let all_matchups = 2 * N_BRACKETS * N_SPANS;
    let all_items = N_BRACKETS * N_SPANS;
    let cases = [
        ("hero-counter-stats", "", all_matchups - 1, all_items),
        ("hero-counter-stats", "not json", all_matchups - 1, all_items),
        ("item-stats", "", all_matchups, all_items - 1),
    ];
    for (endpoint, body, matchup_calls, item_calls) in cases {
        let db = TestDb::new();
        seed_two_eras(&db);
        let client = FakeClient::new();
        let bad_first = |route: &str, good: &str| {
            if route == endpoint { vec![ok(body), ok(good)] } else { vec![ok(good)] }
        };
        client.add("hero-counter-stats", bad_first("hero-counter-stats", &matchups));
        client.add("item-stats", bad_first("item-stats", &items));
        client.add("hero-stats", [ok("[]")]);

        refresh_baselines(&db, &client, &ManualClock::at(noon()), None).unwrap();

        let case = format!("{endpoint} answering {body:?}");
        assert_eq!(db.count(COUNT_MATCHUPS), (matchup_calls * fixture_len("counter_stats.json")) as i64, "{case}");
        assert_eq!(db.count(COUNT_ITEMS), (item_calls * fixture_len("item_stats_bucket_hero.json")) as i64, "{case}");
        // The work after the bad call went on.
        assert!(db.count("SELECT COUNT(*) FROM baseline_hero_matchups WHERE badge_min = 10") > 0, "{case}");
        let failed: Vec<String> = db
            .prepare("SELECT endpoint FROM baseline_fetch_failures")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(failed, [endpoint], "{case}");
    }
}

/// Rows without the fields we store are as unusable as no JSON at all: the old rows
/// stay and the call is repeated later.
#[test]
fn rows_of_an_unknown_shape_are_a_failed_call() {
    let db = TestDb::new();
    seed_two_eras(&db);
    let client = FakeClient::new();
    client.add("hero-counter-stats", [ok(r#"[{"hero_id": 1}]"#)]);
    client.add("item-stats", [ok("[]")]);
    client.add("hero-stats", [ok(r#"[{"hero_id": 1, "bucket": 900, "wins": 1, "matches": 2}]"#)]);

    assert_eq!(refresh_baselines(&db, &client, &ManualClock::at(noon()), Some(1)).unwrap(), 1);

    assert_eq!(db.count("SELECT COUNT(*) FROM baseline_fetch_failures"), 2 * N_BRACKETS as i64 + 1);
    assert_eq!(db.count("SELECT COUNT(*) FROM baseline_hero_totals"), 0);
}

// Staggered refresh into one snapshot

#[test]
fn second_run_refreshes_the_open_era_only_and_keeps_the_snapshot_complete() {
    let db = TestDb::new();
    let (jan, jun) = seed_two_eras(&db);
    let clock = ManualClock::at(noon());
    let client = baseline_client();
    assert_eq!(refresh_baselines(&db, &client, &clock, None).unwrap(), 3);
    let first_run = client.calls().len();

    clock.advance(DAY_S as f64);
    assert_eq!(refresh_baselines(&db, &client, &clock, None).unwrap(), 1);

    // A closed era is due weekly at the earliest and the all-time span monthly.
    let second_run = &client.calls()[first_run..];
    assert_eq!(second_run.len(), CALLS_PER_SPAN);
    let open_window =
        format!("min_unix_timestamp={}&max_unix_timestamp={}&", unix(2026, 6, 1), clock.now().timestamp());
    assert!(second_run.iter().all(|url| url.contains(&open_window)));

    assert_eq!(db.count("SELECT COUNT(*) FROM baseline_snapshots"), 1);
    let refreshed_at = |era_id: i64| -> String {
        db.query_row("SELECT last_refreshed_at FROM baseline_refresh_state WHERE era_id = ?", [era_id], |row| {
            row.get(0)
        })
        .unwrap()
    };
    assert_eq!(refreshed_at(jun), to_iso(clock.now()));
    assert_eq!(refreshed_at(jan), to_iso(noon()));
    assert_eq!(refreshed_at(ALL_TIME_ERA_ID), to_iso(noon()));
    let jan_rows = format!(
        "{COUNT_MATCHUPS} WHERE era_id = {jan} AND snapshot_id = (SELECT MAX(snapshot_id) FROM baseline_snapshots)"
    );
    assert!(db.count(&jan_rows) > 0);
}

#[test]
fn max_spans_refreshes_one_span_per_call_until_none_is_due() {
    let db = TestDb::new();
    let (jan, jun) = seed_two_eras(&db);
    let clock = ManualClock::at(noon());
    let client = baseline_client();

    for done in 1..=N_SPANS {
        assert_eq!(refresh_baselines(&db, &client, &clock, Some(1)).unwrap(), 1);
        assert_eq!(client.calls().len(), done * CALLS_PER_SPAN);
        assert_eq!(db.count("SELECT COUNT(*) FROM baseline_refresh_state"), done as i64);
    }
    assert_eq!(refresh_baselines(&db, &client, &clock, Some(1)).unwrap(), 0);
    assert_eq!(client.calls().len(), N_SPANS * CALLS_PER_SPAN);

    // The same end state as one run over everything.
    assert_eq!(db.count("SELECT COUNT(*) FROM baseline_snapshots"), 1);
    let every_era = BTreeSet::from([jan, jun, ALL_TIME_ERA_ID]);
    assert_eq!(ints(&db, "SELECT DISTINCT era_id FROM baseline_hero_matchups"), every_era);
    assert_eq!(ints(&db, "SELECT era_id FROM baseline_refresh_state"), every_era);
}

#[test]
fn refresh_cadence_follows_how_much_an_era_can_still_change() {
    let now = unix(2026, 6, 15);
    let span = |era_id, closed_days_ago: Option<i64>, is_open| EraSpan {
        era_id,
        min_unix: 0,
        max_unix: now,
        is_open,
        closed_at: closed_days_ago.map(|days| now - days * DAY_S),
    };
    let open = span(2, None, true);
    let all_time = span(ALL_TIME_ERA_ID, None, false);
    let recently_closed = span(1, Some(10), false);
    let old = span(1, Some(60), false);

    for (label, span, age_s, expected) in [
        // Daily, not always: the daemon asks on every idle pass.
        ("open, just fetched", open, 0, false),
        ("open, under a day", open, DAY_S - 1, false),
        ("open, a day", open, DAY_S, true),
        ("all-time, a week", all_time, WEEKLY_S, false),
        ("all-time, over a month", all_time, MONTHLY_S + 1, true),
        ("recently closed, 3 days", recently_closed, 3 * DAY_S, false),
        ("recently closed, over a week", recently_closed, WEEKLY_S + 1, true),
        ("old, a week", old, WEEKLY_S, false),
        ("old, over a month", old, MONTHLY_S + 1, true),
    ] {
        assert_eq!(refresh_due(&span, now, Some(now - age_s)), expected, "{label}");
    }
    assert!(refresh_due(&open, now, None), "never fetched");
}

// Expired sessions

fn seed_session(db: &TestDb, token: &str, expires_at: &str) {
    db.execute(
        "INSERT INTO sessions(token, user_id, created_at, expires_at)
         VALUES (?, 1, '2026-01-01T00:00:00+00:00', ?)",
        (token, expires_at),
    )
    .unwrap();
}

fn seed_dead_and_live_session(db: &TestDb) {
    seed_session(db, "dead", "2026-06-10T00:00:00+00:00");
    seed_session(db, "live", "2026-07-11T00:00:00+00:00");
}

fn only_session(db: &TestDb) -> String {
    assert_eq!(db.count("SELECT COUNT(*) FROM sessions"), 1);
    db.query_row("SELECT token FROM sessions", [], |row| row.get(0)).unwrap()
}

#[test]
fn only_expired_sessions_are_deleted() {
    let db = TestDb::new();
    seed_dead_and_live_session(&db);

    assert_eq!(delete_expired_sessions(&db, noon()).unwrap(), 1);
    assert_eq!(only_session(&db), "live");
}

#[test]
fn maintenance_sweeps_expired_sessions() {
    let db = TestDb::new();
    seed_two_eras(&db);
    seed_dead_and_live_session(&db);

    let summary = run_fast_maintenance(&db, &full_client(), &test_config(&db), &ManualClock::at(noon())).unwrap();
    assert!(db.count("SELECT COUNT(*) FROM sqlite_stat1 WHERE tbl = 'items'") > 0, "the planner has statistics");

    assert_eq!(summary.expired_sessions, 1);
    assert_eq!(only_session(&db), "live");
}

// The whole nightly job

/// Routes for everything maintenance and the baselines ask for.
pub fn add_maintenance_routes(client: &FakeClient) {
    add_baseline_routes(client);
    client.add("/v1/assets/heroes", [ok(fixture_text("assets_heroes_match.json"))]);
    client.add("/v1/assets/items", [ok(fixture_text("assets_items_match.json"))]);
    client.add("/v1/assets/ranks", [ok(fixture_text("assets_ranks.json"))]);
    client.add("GetNewsForApp", [ok(fixture_text("steam_news.json"))]);
}

fn full_client() -> FakeClient {
    let client = FakeClient::new();
    add_maintenance_routes(&client);
    client
}

#[test]
fn maintenance_does_every_job_and_stamps_itself() {
    let db = TestDb::new();
    seed_two_eras(&db);
    queue_unavailable(&db, 42, "2026-06-09T00:00:00+00:00");
    let clock = ManualClock::at(noon());
    let client = full_client();

    let summary = run_fast_maintenance(&db, &client, &test_config(&db), &clock).unwrap();
    assert!(client.calls_matching("/analytics/").is_empty(), "baselines are not part of the nightly job");
    refresh_baselines(&db, &client, &clock, None).unwrap();

    assert_eq!(summary.revived, 1);
    assert_eq!(summary.personas, 0); // no Steam key configured
    assert_eq!(summary.queue.get("pending"), Some(&1));
    for table in ["heroes", "items", "ranks"] {
        assert!(db.count(&format!("SELECT COUNT(*) FROM {table}")) > 0, "{table}");
    }
    // Three of the four fixture posts are Valve's own; see era_candidates.
    assert_eq!(db.count("SELECT COUNT(*) FROM era_candidates"), 3);
    assert_eq!(db.count("SELECT COUNT(*) FROM baseline_snapshots"), 1);
    // Both the nightly and the monthly pass recorded that they ran.
    for key in ["last_maintenance_at", "last_gave_up_revive_at"] {
        let stamp: String =
            db.query_row("SELECT value FROM worker_meta WHERE key = ?", [key], |row| row.get(0)).unwrap();
        assert_eq!(stamp, to_iso(noon()), "{key}");
    }
}

/// Each job stands alone: whatever fails, the others run and the night counts as done.
/// Otherwise one bad answer would restart the whole job on every pass.
#[test]
fn a_failing_job_does_not_stop_the_others() {
    for (route, answer) in [
        ("/v1/assets/heroes", network_error("timed out")),
        ("/v1/assets/heroes", ok("not json")),
        ("/v1/assets/heroes", ok(r#"[{"no_id": 1}]"#)),
        ("GetNewsForApp", network_error("timed out")),
    ] {
        let db = TestDb::new();
        let client = FakeClient::new();
        client.add(route, [answer]);
        add_maintenance_routes(&client);
        run_fast_maintenance(&db, &client, &test_config(&db), &ManualClock::at(noon())).unwrap();
        assert!(db.count("SELECT COUNT(*) FROM items") > 0);
        assert_eq!(db.count("SELECT COUNT(*) FROM era_candidates") > 0, route != "GetNewsForApp");
        assert_eq!(db.count("SELECT COUNT(*) FROM worker_meta WHERE key = 'last_maintenance_at'"), 1);
    }
}

/// The nightly refresh loads the current rank names; the ones from before the ranked
/// relaunch must survive it, because old matches still use them.
#[test]
fn refreshing_assets_leaves_legacy_ranks_untouched() {
    let ranks = |db: &TestDb, system: &str| -> Vec<(i64, String, Option<String>, String)> {
        db.prepare("SELECT tier, name, color, fetched_at FROM ranks WHERE rank_system = ? ORDER BY tier")
            .unwrap()
            .query_map([system], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let db = TestDb::new();
    let legacy = ranks(&db, "legacy");
    assert_eq!(legacy.len(), 12);
    let client = FakeClient::new();
    client.add("/v1/assets/heroes", [ok(fixture_text("assets_heroes_match.json"))]);
    client.add("/v1/assets/items", [ok(fixture_text("assets_items_match.json"))]);
    client.add("/v1/assets/ranks", [ok(fixture_text("assets_ranks_seasonal.json"))]);

    refresh_assets(&db, &client, noon()).unwrap();

    assert_eq!(ranks(&db, "legacy"), legacy);
    let seasonal = ranks(&db, "seasonal");
    assert_eq!(seasonal.len(), 12);
    assert!(seasonal.iter().any(|(tier, name, ..)| (*tier, name.as_str()) == (5, "Mystic")));
}

/// One failing endpoint must not cost the others their refresh, or the whole nightly run.
#[test]
fn a_failing_assets_endpoint_is_skipped_and_archived() {
    let db = TestDb::new();
    let client = FakeClient::new();
    client.add("/v1/assets/heroes", [status(503, "down")]);
    client.add("/v1/assets/items", [ok(fixture_text("assets_items_match.json"))]);
    client.add("/v1/assets/ranks", [ok(fixture_text("assets_ranks_seasonal.json"))]);

    refresh_assets(&db, &client, noon()).unwrap();

    assert_eq!(db.count("SELECT COUNT(*) FROM heroes"), 0);
    assert!(db.count("SELECT COUNT(*) FROM items") > 0);
    assert!(db.count("SELECT COUNT(*) FROM abilities") > 0);
    assert_eq!(db.count("SELECT COUNT(*) FROM ranks WHERE rank_system = 'seasonal'"), 12);
    assert_eq!(db.count("SELECT COUNT(*) FROM raw_api_responses"), 3);
}
