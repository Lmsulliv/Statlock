//! The two-request asset refresh, with a fake client.

use chrono::{DateTime, TimeZone, Utc};
use tracker::refresh_assets::{Error, Summary, refresh_assets};
use tracker::testing::{FakeClient, TestDb, fixture_text, network_error, ok, status};

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 6, 11, 12, 0, 0).unwrap()
}

#[test]
fn heroes_items_and_abilities_come_from_two_requests() {
    let (db, client) = (TestDb::new(), FakeClient::new());
    client.add("/assets/heroes", [ok(fixture_text("assets_heroes.json"))]);
    client.add("/assets/items", [ok(fixture_text("assets_items_match.json"))]);
    let summary = refresh_assets(&db, &client, now()).unwrap();

    assert_eq!(
        client.calls(),
        ["https://api.deadlock-api.com/v1/assets/heroes", "https://api.deadlock-api.com/v1/assets/items"]
    );
    let count = |table: &str| db.count(&format!("SELECT COUNT(*) FROM {table}")) as usize;
    let Summary { heroes, shop_items, abilities, item_entries } = summary;
    assert_eq!((heroes, shop_items, abilities), (count("heroes"), count("items"), count("abilities")));
    assert!(item_entries >= shop_items + abilities && shop_items > 0 && abilities > 0, "{summary:?}");
    let archived = "SELECT COUNT(*) FROM raw_api_responses
                    WHERE status_code = 200 AND fetched_at = '2026-06-11T12:00:00+00:00'";
    assert_eq!(db.count(archived), 2);
}

#[test]
fn a_failed_request_is_archived_and_stops_the_refresh() {
    let (db, client) = (TestDb::new(), FakeClient::new());
    client.add("/assets/heroes", [status(503, "down")]);
    let error = refresh_assets(&db, &client, now()).unwrap_err();
    assert_eq!(error.to_string(), "heroes request failed: HTTP 503");
    assert_eq!(db.count("SELECT COUNT(*) FROM raw_api_responses WHERE body = 'down'"), 1);
    assert_eq!(client.calls().len(), 1);
}

#[test]
fn heroes_stay_loaded_when_the_items_request_fails() {
    let (db, client) = (TestDb::new(), FakeClient::new());
    client.add("/assets/heroes", [ok(r#"[{"id": 1, "name": "Infernus"}]"#)]);
    client.add("/assets/items", [network_error("timed out")]);
    assert!(matches!(refresh_assets(&db, &client, now()), Err(Error::Network(_))));
    assert_eq!(db.count("SELECT COUNT(*) FROM heroes"), 1);
}

/// Hard rule 2: the body is archived before anything tries to read it.
#[test]
fn a_body_that_is_not_json_is_archived_first() {
    let (db, client) = (TestDb::new(), FakeClient::new());
    client.add("/assets/heroes", [ok("<html>")]);
    assert!(matches!(refresh_assets(&db, &client, now()), Err(Error::Json { what: "heroes", .. })));
    assert_eq!(db.count("SELECT COUNT(*) FROM raw_api_responses WHERE body = '<html>'"), 1);
}
