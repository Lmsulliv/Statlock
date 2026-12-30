//! Account ids: what people paste, and registering an account.

use chrono::{DateTime, TimeZone, Utc};
use ingest::accounts::{AccountIdError, NewAccount, STEAMID64_OFFSET, add_account, to_account_id, to_steamid64};
use tracker::testing::TestDb;

const ACCOUNT: i64 = 891231519;

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 6, 11, 12, 0, 0).unwrap()
}

#[test]
fn every_accepted_form_gives_the_account_id() {
    let forms = [
        "891231519",
        " 891231519\n",
        "76561198851497247",
        "https://steamcommunity.com/profiles/76561198851497247",
        "https://steamcommunity.com/profiles/76561198851497247/",
        "steamcommunity.com/profiles/76561198851497247/games?tab=all",
    ];
    for form in forms {
        assert_eq!(to_account_id(form), Ok(ACCOUNT), "{form}");
    }
}

#[test]
fn a_vanity_url_is_rejected_with_a_helpful_message() {
    let error = to_account_id("https://steamcommunity.com/id/somename").unwrap_err();
    assert_eq!(error, AccountIdError::VanityUrl);
    assert!(error.to_string().starts_with("Vanity URLs"));
}

#[test]
fn garbage_is_rejected() {
    for garbage in ["not an id", "-5", "", "12.5", "+5", "99999999999999999999999"] {
        assert_eq!(to_account_id(garbage), Err(AccountIdError::Unrecognized(garbage.to_string())), "{garbage}");
    }
    assert_eq!(to_account_id("0"), Err(AccountIdError::NotPositive("0".to_string())));
}

/// Account 0 is every anonymized player at once, and ids are 32-bit: tracking anything
/// else would spend the request budget on an account that can't exist.
#[test]
fn ids_no_account_can_have_are_rejected() {
    let largest = i64::from(u32::MAX);
    assert_eq!(to_account_id(&largest.to_string()), Ok(largest));
    assert_eq!(to_account_id(&to_steamid64(largest).to_string()), Ok(largest));

    let zero = STEAMID64_OFFSET.to_string();
    assert_eq!(to_account_id(&zero), Err(AccountIdError::NotPositive(zero)));
    for id in [largest + 1, 99_999_999_999, STEAMID64_OFFSET - 1, to_steamid64(largest + 1), i64::MAX] {
        assert_eq!(to_account_id(&id.to_string()), Err(AccountIdError::Unrecognized(id.to_string())), "{id}");
    }
}

#[test]
fn a_steamid64_converts_both_ways() {
    assert_eq!(to_steamid64(ACCOUNT), ACCOUNT + STEAMID64_OFFSET);
    assert_eq!(to_account_id(&to_steamid64(ACCOUNT).to_string()), Ok(ACCOUNT));
}

fn me() -> NewAccount<'static> {
    NewAccount { display_name: Some("me"), is_self: true, ..NewAccount::default() }
}

#[test]
fn adding_an_account_creates_its_tracked_user_and_sync_rows() {
    let db = TestDb::new();
    add_account(&db, ACCOUNT, me(), now()).unwrap();
    let tracked: (String, bool, String) = db
        .query_row(
            "SELECT display_name, is_self, added_at FROM tracked_accounts WHERE account_id = ?",
            [ACCOUNT],
            |r| r.try_into(),
        )
        .unwrap();
    assert_eq!(tracked, ("me".to_string(), true, "2026-06-11T12:00:00+00:00".to_string()));
    let linked = "SELECT COUNT(*) FROM user_accounts WHERE user_id = 1 AND account_id = 891231519 AND is_self = 1";
    assert_eq!(db.count(linked), 1);
    let last_match: Option<i64> =
        db.query_row("SELECT last_match_id FROM sync_state WHERE account_id = ?", [ACCOUNT], |r| r.get(0)).unwrap();
    assert_eq!(last_match, None);
}

#[test]
fn adding_an_account_again_changes_nothing() {
    let db = TestDb::new();
    add_account(&db, ACCOUNT, me(), now()).unwrap();
    add_account(&db, ACCOUNT, NewAccount::default(), now()).unwrap();
    for table in ["tracked_accounts", "user_accounts", "sync_state"] {
        assert_eq!(db.count(&format!("SELECT COUNT(*) FROM {table}")), 1, "{table}");
    }
    assert_eq!(db.count("SELECT COUNT(*) FROM user_accounts WHERE is_self = 1"), 1);
}

#[test]
fn adding_an_account_joins_an_open_transaction() {
    let db = TestDb::new();
    let tx = db.unchecked_transaction().unwrap();
    add_account(&tx, ACCOUNT, me(), now()).unwrap();
    tx.rollback().unwrap();
    assert_eq!(db.count("SELECT COUNT(*) FROM tracked_accounts"), 0);
}
