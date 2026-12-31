//! The one-time archive clean-ups. Pruning deletes only bodies that `matches` also
//! holds, compressing changes no body, and each does nothing on a second run.

use ingest::maintenance::archive::{
    BATCH_SIZE, compress_legacy_raw_json, compress_response_archive, prune_metadata_archive,
};
use tracker::http::{BASE_URL, archive_response};
use tracker::rawstore;
use tracker::testing::TestDb;

const JUNE: &str = "2026-06-15T12:00:00+00:00";

fn metadata_url(match_id: i64) -> String {
    format!("{BASE_URL}/v1/matches/{match_id}/metadata")
}

fn store_match(db: &TestDb, match_id: i64, raw_json: &str) {
    db.execute(
        "INSERT INTO matches(match_id, start_time, duration_s, winning_team, raw_json, ingested_at)
         VALUES (?1, ?2, 1800, '0', ?3, ?2)",
        (match_id, JUNE, raw_json),
    )
    .unwrap();
}

fn archive(db: &TestDb, url: &str, status: u16) {
    db.execute(
        r#"INSERT INTO raw_api_responses(url, status_code, body, fetched_at) VALUES (?, ?, '{"x": 1}', ?)"#,
        (url, status, JUNE),
    )
    .unwrap();
}

fn archived(db: &TestDb) -> Vec<(String, u16)> {
    db.prepare("SELECT url, status_code FROM raw_api_responses ORDER BY id")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn prune_removes_only_duplicated_metadata_bodies() {
    let db = TestDb::new();
    store_match(&db, 100, r#"{"real": true}"#);
    store_match(&db, 300, "");
    // The only duplicates: today's look-up of a stored match, and the plain call.
    archive(&db, &metadata_url(100), 200);
    archive(&db, &format!("{}?disable_steam=true", metadata_url(100)), 200);
    let kept = [
        (metadata_url(200), 200), // never stored: recovery still needs it
        (metadata_url(300), 200), // stored without a body
        (metadata_url(100), 404), // not a success
        (format!("{BASE_URL}/v1/analytics/hero-counter-stats?x=1"), 200),
    ];
    for (url, status) in &kept {
        archive(&db, url, *status);
    }

    assert_eq!(prune_metadata_archive(&db, BATCH_SIZE).unwrap(), 2);
    assert_eq!(archived(&db), kept);
}

#[test]
fn prune_is_idempotent() {
    let db = TestDb::new();
    store_match(&db, 100, r#"{"real": true}"#);
    archive(&db, &metadata_url(100), 200);

    assert_eq!(prune_metadata_archive(&db, BATCH_SIZE).unwrap(), 1);
    assert_eq!(prune_metadata_archive(&db, BATCH_SIZE).unwrap(), 0);
    assert!(archived(&db).is_empty());
}

#[test]
fn prune_continues_across_batches() {
    let db = TestDb::new();
    for match_id in [100, 101, 102] {
        store_match(&db, match_id, r#"{"real": true}"#);
        archive(&db, &metadata_url(match_id), 200);
    }
    archive(&db, &metadata_url(999), 200); // not stored, so it stays

    assert_eq!(prune_metadata_archive(&db, 2).unwrap(), 3);
    assert_eq!(archived(&db).len(), 1);
}

/// The stored body's SQLite type, and its text.
fn stored_body(db: &TestDb, match_id: i64) -> (String, Option<String>) {
    db.query_row("SELECT typeof(raw_json), raw_json FROM matches WHERE match_id = ?", [match_id], |row| {
        Ok((row.get(0)?, rawstore::load(row.get_ref(1)?).unwrap()))
    })
    .unwrap()
}

#[test]
fn compress_converts_legacy_rows_without_changing_the_text() {
    let db = TestDb::new();
    let body = r#"{"match_info": {"players": []}}"#;
    store_match(&db, 100, body);
    assert_eq!(stored_body(&db, 100), ("text".into(), Some(body.into())));

    assert_eq!(compress_legacy_raw_json(&db).unwrap(), 1);

    assert_eq!(stored_body(&db, 100), ("blob".into(), Some(body.into())));
}

#[test]
fn compress_is_idempotent() {
    let db = TestDb::new();
    for match_id in [100, 101, 102] {
        store_match(&db, match_id, r#"{"a": 1}"#);
    }

    assert_eq!(compress_legacy_raw_json(&db).unwrap(), 3);
    assert_eq!(compress_legacy_raw_json(&db).unwrap(), 0);
}

const TEXT_BODIES: &str = "SELECT COUNT(*) FROM raw_api_responses WHERE typeof(body) = 'text'";

/// Rows from before the archive was compressed are TEXT, next to new BLOB ones.
#[test]
fn compress_archive_converts_the_old_responses_and_changes_no_body() {
    let db = TestDb::new();
    let url = format!("{BASE_URL}/v1/assets/heroes");
    for _ in 0..2 {
        archive(&db, &url, 200);
    }
    archive_response(&db, &url, 503, "down", JUNE).unwrap();
    let before = (archived(&db), db.archived_bodies());
    assert_eq!(db.count(TEXT_BODIES), 2);

    assert_eq!(compress_response_archive(&db).unwrap(), 2);
    assert_eq!(db.count(TEXT_BODIES), 0);
    assert_eq!((archived(&db), db.archived_bodies()), before);
    assert_eq!(compress_response_archive(&db).unwrap(), 0);
}

/// Stopped half way, it keeps the finished rows, and the next run does the rest.
#[test]
fn compress_archive_carries_on_after_an_interruption() {
    let db = TestDb::new();
    for status in [200, 201, 202] {
        archive(&db, "http://x", status);
    }
    db.execute_batch(
        "CREATE TRIGGER stop BEFORE UPDATE ON raw_api_responses WHEN old.status_code = 201
         BEGIN SELECT RAISE(ABORT, 'interrupted'); END",
    )
    .unwrap();
    assert!(compress_response_archive(&db).is_err());
    assert_eq!(db.count(TEXT_BODIES), 2);

    db.execute_batch("DROP TRIGGER stop").unwrap();
    assert_eq!(compress_response_archive(&db).unwrap(), 2);
}
