//! matches.raw_json: compressed on write, and readable whichever way it was stored.

use rusqlite::types::ValueRef;
use tracker::rawstore::{dump, load};
use tracker::testing::TestDb;

fn text(value: ValueRef<'_>) -> Option<String> {
    load(value).unwrap()
}

/// Whatever is rebuilt from the archive later must get back exactly what was fetched.
#[test]
fn a_body_round_trips_byte_for_byte() {
    let players: Vec<String> = (0..500).map(|i| format!("{{\"i\": {i}, \"name\": \"é☃\"}}")).collect();
    let body = format!("{{\"match_info\": {{\"players\": [{}]}}}}\n", players.join(", "));
    assert_eq!(text(ValueRef::Blob(&dump(&body))), Some(body));
    assert_eq!(text(ValueRef::Blob(&dump(""))), Some(String::new()));
}

#[test]
fn a_large_body_shrinks() {
    let body = "abc".repeat(100_000);
    assert!(dump(&body).len() < body.len() / 100);
}

#[test]
fn an_old_uncompressed_row_is_returned_unchanged() {
    assert_eq!(text(ValueRef::Text(br#"{"legacy": true}"#)).as_deref(), Some(r#"{"legacy": true}"#));
}

#[test]
fn no_archive_stays_none() {
    assert_eq!(text(ValueRef::Null), None);
}

#[test]
fn a_blob_that_is_not_compressed_is_read_as_text() {
    assert_eq!(text(ValueRef::Blob(br#"{"plain": 1}"#)).as_deref(), Some(r#"{"plain": 1}"#));
}

/// The bytes zlib level 6 gives for `{"a": 1}`, as the old worker stored them.
#[test]
fn a_stream_written_by_the_old_worker_is_readable() {
    let stored = [0x78, 0x9c, 0xab, 0x56, 0x4a, 0x54, 0xb2, 0x52, 0x30, 0xac, 0x5, 0x0, 0x9, 0xe5, 0x2, 0x29];
    assert_eq!(text(ValueRef::Blob(&stored)).as_deref(), Some(r#"{"a": 1}"#));
}

#[test]
fn a_damaged_archive_is_an_error_not_a_guess() {
    let mut stored = dump(&"x".repeat(5000));
    stored.truncate(stored.len() / 2);
    assert!(load(ValueRef::Blob(&stored)).is_err());
    assert!(load(ValueRef::Integer(1)).is_err());
}

#[test]
fn both_kinds_of_row_read_back_through_the_database() {
    let db = TestDb::new();
    let insert = "INSERT INTO matches(match_id, start_time, duration_s, winning_team, raw_json, ingested_at)
                  VALUES (?, 't', 1, 0, ?, 't')";
    db.execute(insert, (1, "{}")).unwrap();
    db.execute(insert, (2, dump("{}"))).unwrap();
    for match_id in [1, 2] {
        let read = db.query_row("SELECT raw_json FROM matches WHERE match_id = ?", [match_id], |row| {
            Ok(text(row.get_ref("raw_json")?))
        });
        assert_eq!(read.unwrap().as_deref(), Some("{}"), "match {match_id}");
    }
}
