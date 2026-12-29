//! Fetching hero match totals, the denominator of an item's buy rate
//! (ingestion-spec scenarios 23 and 25).

use std::collections::BTreeMap;

use chrono::{TimeZone, Utc};
use ingest::maintenance::baselines::{BASELINE_RETRY_BASE_S, DAY_S, refresh_baselines, retry_failed_baselines};
use rusqlite::Connection;
use serde_json::{Value, json};
use tracker::http::{HttpResponse, NetworkError};
use tracker::migrate::{migrate, migrate_to};
use tracker::testing::{FakeClient, ManualClock, TestDb, ok, status};

use crate::baseline_retry::{Failure, failures, one_era};

const HERO: i64 = 1;
const OTHER_HERO: i64 = 2;

fn clock() -> ManualClock {
    ManualClock::at(Utc.with_ymd_and_hms(2026, 6, 11, 12, 0, 0).unwrap())
}

fn badge_row(hero: i64, badge: i64, wins: i64, matches: i64) -> Value {
    json!({"hero_id": hero, "bucket": badge, "wins": wins, "matches": matches})
}

fn client_with(hero_response: Result<HttpResponse, NetworkError>) -> FakeClient {
    let client = FakeClient::new();
    client.add("hero-counter-stats", [ok("[]")]);
    client.add("item-stats", [ok("[]")]);
    client.add("hero-stats", [hero_response]);
    client
}

/// (hero, badge_min, badge_max) -> (wins, matches) stored for one era.
fn totals(conn: &Connection, era_id: i64) -> BTreeMap<(i64, i64, i64), (i64, i64)> {
    conn.prepare("SELECT hero_id, badge_min, badge_max, wins, matches FROM baseline_hero_totals WHERE era_id = ?")
        .unwrap()
        .query_map([era_id], |row| Ok(((row.get(0)?, row.get(1)?, row.get(2)?), (row.get(3)?, row.get(4)?))))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn badge_rows_are_summed_into_decade_brackets() {
    let db = TestDb::new();
    let era = one_era(&db);
    let client = client_with(ok(json!([
        badge_row(HERO, 51, 5, 10),
        badge_row(HERO, 56, 7, 20),
        badge_row(HERO, 61, 1, 3),
        badge_row(OTHER_HERO, 116, 2, 4),
    ])));

    refresh_baselines(&db, &client, &clock(), None).unwrap();

    assert_eq!(
        totals(&db, era),
        BTreeMap::from([((HERO, 50, 59), (12, 30)), ((HERO, 60, 69), (1, 3)), ((OTHER_HERO, 110, 116), (2, 4)),])
    );
}

#[test]
fn one_call_per_span_with_explicit_dates() {
    let db = TestDb::new();
    one_era(&db);
    let client = client_with(ok("[]"));

    refresh_baselines(&db, &client, &clock(), None).unwrap();

    let calls = client.calls_matching("hero-stats");
    assert_eq!(calls.len(), 2); // the era and all-time
    for url in &calls {
        for part in ["bucket=avg_badge", "game_mode=normal", "min_unix_timestamp=", "max_unix_timestamp="] {
            assert!(url.contains(part), "{part} missing from {url}");
        }
        assert!(!url.contains("average_badge="), "a badge filter would drop matches: {url}");
    }
}

#[test]
fn a_failed_call_keeps_old_totals_and_is_retried_alone() {
    let db = TestDb::new();
    let era = one_era(&db);
    let clock = clock();
    refresh_baselines(&db, &client_with(ok(json!([badge_row(HERO, 51, 5, 10)]))), &clock, None).unwrap();
    clock.advance(DAY_S as f64);
    refresh_baselines(&db, &client_with(status(504, "")), &clock, None).unwrap();

    assert_eq!(totals(&db, era), BTreeMap::from([((HERO, 50, 59), (5, 10))]));
    assert_eq!(failures(&db).iter().map(Failure::key).collect::<Vec<_>>(), [(era, "hero-stats", 0, 0)]);

    clock.advance(BASELINE_RETRY_BASE_S);
    let client = client_with(ok(json!([badge_row(HERO, 61, 6, 12)])));
    assert_eq!(retry_failed_baselines(&db, &client, &clock, None).unwrap(), 1);
    let calls = client.calls();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].contains("hero-stats"));
    // The call covers every bracket, so its success replaces every bracket.
    assert_eq!(totals(&db, era), BTreeMap::from([((HERO, 60, 69), (6, 12))]));
    assert!(failures(&db).is_empty());
}

#[test]
fn v26_queues_hero_totals_for_already_refreshed_eras() {
    let db = TestDb::unmigrated();
    migrate_to(&db, 25).unwrap();
    let era = db.count("SELECT MIN(era_id) FROM patch_eras");
    db.execute("INSERT INTO baseline_refresh_state VALUES (?, 't'), (0, 't')", [era]).unwrap();
    db.execute_batch(
        "INSERT INTO baseline_snapshots(snapshot_id, fetched_at) VALUES (1, 't');
         INSERT INTO items(item_id, name, fetched_at) VALUES (7, 'Boots', 't');",
    )
    .unwrap();

    migrate(&db).unwrap();

    let queued = failures(&db);
    assert_eq!(
        queued.iter().map(Failure::key).collect::<Vec<_>>(),
        [(0, "hero-stats", 0, 0), (era, "hero-stats", 0, 0)]
    );
    let client = client_with(ok(json!([badge_row(HERO, 51, 5, 10)])));
    assert_eq!(retry_failed_baselines(&db, &client, &clock(), None).unwrap(), 2);
    assert!(client.calls().iter().all(|url| url.contains("hero-stats")));
    for era_id in [era, 0] {
        assert_eq!(totals(&db, era_id).into_keys().collect::<Vec<_>>(), [(HERO, 50, 59)]);
    }
    // Existing items survive, with the new columns unknown until the next refresh.
    let item: (String, Option<i64>, Option<i64>) = db
        .query_row("SELECT name, cost, is_disabled FROM items WHERE item_id = 7", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap();
    assert_eq!(item, ("Boots".to_string(), None, None));
}
