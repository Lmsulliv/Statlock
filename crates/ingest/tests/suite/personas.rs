//! Steam personas: names and avatars for the accounts seen in matches.

use std::collections::BTreeSet;

use ingest::accounts::{STEAMID64_OFFSET, to_account_id, to_steamid64};
use ingest::personas::{BATCH_SIZE, MAX_PER_CYCLE, refresh_personas, refresh_personas_if_configured};
use serde_json::json;
use tracker::http::{HttpResponse, NetworkError};
use tracker::testing::{FakeClient, ManualClock, TestDb, fixture_text, network_error, ok, status};
use tracker::time::{Clock, to_iso};

use crate::maintenance::test_config;

const KEY: &str = "TESTKEY";

/// One match_players row per account, twelve to a match.
fn seed_match_players(db: &TestDb, accounts: impl IntoIterator<Item = i64>) {
    db.execute_batch("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (1, 'Wraith', '2026-01-01T00:00:00+00:00')")
        .unwrap();
    for (i, account_id) in accounts.into_iter().enumerate() {
        let (match_id, slot) = (i as i64 / 12 + 1, i as i64 % 12 + 1);
        db.execute(
            "INSERT OR IGNORE INTO matches(match_id, start_time, duration_s, winning_team, raw_json, ingested_at)
             VALUES (?, '2026-01-01T00:00:00+00:00', 1800, 0, '{}', '2026-01-01T00:00:00+00:00')",
            [match_id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, won)
             VALUES (?, ?, ?, 1, 0, 0)",
            (match_id, slot, account_id),
        )
        .unwrap();
    }
}

fn seed_persona(db: &TestDb, account_id: i64, name: &str, fetched_at: &str) {
    db.execute(
        "INSERT INTO steam_personas(account_id, persona_name, avatar_url, fetched_at) VALUES (?, ?, NULL, ?)",
        (account_id, name, fetched_at),
    )
    .unwrap();
}

fn summaries(names: &[(i64, &str)]) -> Result<HttpResponse, NetworkError> {
    let players: Vec<_> = names
        .iter()
        .map(|(account_id, name)| {
            json!({
                "steamid": to_steamid64(*account_id).to_string(),
                "personaname": name,
                "avatarfull": format!("https://av/{account_id}_full.jpg"),
            })
        })
        .collect();
    ok(json!({"response": {"players": players}}))
}

fn client_with(response: Result<HttpResponse, NetworkError>) -> FakeClient {
    let client = FakeClient::new();
    client.add("GetPlayerSummaries", [response]);
    client
}

fn refresh(db: &TestDb, client: &FakeClient) -> usize {
    refresh_personas(db, client, KEY, ManualClock::default().now()).unwrap()
}

/// (persona_name, avatar_url), or None when the account has no row.
fn persona(db: &TestDb, account_id: i64) -> Option<(Option<String>, Option<String>)> {
    db.prepare("SELECT persona_name, avatar_url FROM steam_personas WHERE account_id = ?")
        .unwrap()
        .query_map([account_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .next()
        .map(Result::unwrap)
}

fn requested_accounts(url: &str) -> BTreeSet<i64> {
    let ids = url.split("steamids=").nth(1).unwrap();
    ids.split(',').map(|id| id.parse::<i64>().unwrap() - STEAMID64_OFFSET).collect()
}

#[test]
fn steamid_conversion_is_exact_and_reversible() {
    assert_eq!(to_steamid64(100), 100 + STEAMID64_OFFSET);
    for account_id in [1, 100, 12_345, 999_999] {
        assert_eq!(to_account_id(&to_steamid64(account_id).to_string()), Ok(account_id));
    }
}

#[test]
fn anonymized_accounts_are_never_asked_for() {
    let db = TestDb::new();
    seed_match_players(&db, [100, 200, 0, -5, 300]);
    let client = client_with(summaries(&[(100, "A"), (200, "B"), (300, "C")]));

    assert_eq!(refresh(&db, &client), 3);

    assert_eq!(client.calls().len(), 1);
    assert_eq!(requested_accounts(&client.calls()[0]), BTreeSet::from([100, 200, 300]));
}

#[test]
fn name_and_full_size_avatar_are_stored() {
    let db = TestDb::new();
    seed_match_players(&db, [100, 300]);

    refresh(&db, &client_with(ok(fixture_text("steam_player_summaries.json"))));

    assert_eq!(
        persona(&db, 100),
        Some((Some("Alice".into()), Some("https://avatars.steamstatic.com/alice_full.jpg".into())))
    );
    assert_eq!(persona(&db, 300).unwrap().0.as_deref(), Some("Carol"));
}

#[test]
fn a_missing_profile_gets_a_null_placeholder() {
    let db = TestDb::new();
    seed_match_players(&db, [100, 200, 300]);

    assert_eq!(refresh(&db, &client_with(summaries(&[(100, "A"), (300, "C")]))), 2);

    assert_eq!(db.count("SELECT COUNT(*) FROM steam_personas"), 3);
    assert_eq!(persona(&db, 200), Some((None, None)));
    // Dated, so it is not asked for again until it is old.
    assert_eq!(db.count("SELECT COUNT(*) FROM steam_personas WHERE account_id = 200 AND fetched_at IS NOT NULL"), 1);
}

#[test]
fn stale_personas_are_fetched_again_and_fresh_ones_are_not() {
    let db = TestDb::new();
    seed_match_players(&db, [100, 200]);
    seed_persona(&db, 100, "OldName", "2026-01-01T00:00:00+00:00");
    seed_persona(&db, 200, "FreshName", &to_iso(ManualClock::default().now()));
    let client = client_with(summaries(&[(100, "NewName")]));

    refresh(&db, &client);

    assert_eq!(requested_accounts(&client.calls()[0]), BTreeSet::from([100]));
    assert_eq!(persona(&db, 100).unwrap().0.as_deref(), Some("NewName"));
    assert_eq!(persona(&db, 200).unwrap().0.as_deref(), Some("FreshName"));
}

#[test]
fn nothing_happens_without_a_key() {
    let db = TestDb::new();
    seed_match_players(&db, [100, 200]);
    let config = test_config(&db);
    assert_eq!(config.steam_api_key, None);

    assert_eq!(refresh_personas_if_configured(&db, &config, ManualClock::default().now()).unwrap(), 0);

    assert_eq!(db.count("SELECT COUNT(*) FROM steam_personas"), 0);
    assert_eq!(db.count("SELECT COUNT(*) FROM raw_api_responses"), 0);
}

#[test]
fn the_archived_url_does_not_contain_the_key() {
    let db = TestDb::new();
    seed_match_players(&db, [100]);
    let client = client_with(summaries(&[(100, "A")]));

    refresh(&db, &client);

    assert!(client.calls()[0].contains("key=TESTKEY"));
    let archived: Vec<String> = db
        .prepare("SELECT url FROM raw_api_responses")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(archived.len(), 1);
    assert!(archived[0].contains("GetPlayerSummaries") && archived[0].contains("key=***"));
    assert!(!archived[0].contains(KEY));
}

#[test]
fn accounts_are_asked_for_in_batches_up_to_a_limit_per_run() {
    for (accounts, expected_calls) in [(150, 2), (600, MAX_PER_CYCLE / BATCH_SIZE)] {
        let db = TestDb::new();
        seed_match_players(&db, 1..=accounts);
        let client = client_with(summaries(&[]));

        refresh(&db, &client);

        assert_eq!(client.calls().len(), expected_calls, "{accounts} accounts");
    }
}

/// Names are a nicety: whatever goes wrong, maintenance goes on and the accounts are
/// asked for again next time.
#[test]
fn a_failed_call_leaves_its_accounts_due() {
    for bad in [status(500, ""), ok(""), ok("not json"), network_error("timed out")] {
        let case = format!("{bad:?}");
        let db = TestDb::new();
        seed_match_players(&db, [100]);

        assert_eq!(refresh(&db, &client_with(bad)), 0, "{case}");
        assert_eq!(persona(&db, 100), None, "{case}");
        assert_eq!(refresh(&db, &client_with(summaries(&[(100, "A")]))), 1, "{case}");
    }
}
