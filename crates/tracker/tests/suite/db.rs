//! What every connection is set up with.

use tracker::testing::TestDb;

#[test]
fn a_connection_checks_foreign_keys_and_keeps_more_than_the_default_2_mb_of_pages() {
    let db = TestDb::new();
    let conn = tracker::db::connect(&db.path).unwrap();
    let pragma = |name: &str| conn.query_row(&format!("PRAGMA {name}"), [], |row| row.get::<_, i64>(0)).unwrap();
    assert_eq!(pragma("foreign_keys"), 1);
    assert_eq!(pragma("cache_size"), -32 * 1024);
}
