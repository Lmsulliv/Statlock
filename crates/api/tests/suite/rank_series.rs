//! An account's rank over time as read from the database, and badges as display ranks.

use api::queries::{list_ranks, mmr_series};
use api::service::ranks::resolve_badge;
use tracker::reference::load_ranks;
use tracker::testing::{TestDb, load_fixture};

const ME: i64 = 891_231_519;

/// (match, badge, recorded at), in this order.
fn with_ranks(account_id: i64, rows: &[(i64, i64, &str)]) -> TestDb {
    let db = TestDb::new();
    add_ranks(&db, account_id, rows);
    db
}

fn add_ranks(db: &TestDb, account_id: i64, rows: &[(i64, i64, &str)]) {
    for (match_id, badge, recorded_at) in rows {
        db.execute(
            "INSERT INTO account_rank_history(account_id, match_id, badge, recorded_at) VALUES (?, ?, ?, ?)",
            (account_id, match_id, badge, recorded_at),
        )
        .unwrap();
    }
}

fn series(db: &TestDb) -> Vec<(i64, i64, String)> {
    mmr_series(db, ME).unwrap().into_iter().map(|row| (row.match_id, row.badge, row.start_time)).collect()
}

#[test]
fn ranks_of_matches_we_never_ingested_are_kept() {
    let db = with_ranks(
        ME,
        &[
            (1001, 30, "2026-01-01T00:00:00+00:00"),
            (1002, 40, "2026-02-01T00:00:00+00:00"),
            (1003, 55, "2026-03-01T00:00:00+00:00"),
        ],
    );
    assert_eq!(db.count("SELECT COUNT(*) FROM matches"), 0);
    let ranks: Vec<_> = series(&db).into_iter().map(|(id, badge, _)| (id, badge)).collect();
    assert_eq!(ranks, [(1001, 30), (1002, 40), (1003, 55)]);
}

#[test]
fn the_series_is_in_time_order() {
    let (january, february, march) =
        ("2026-01-01T00:00:00+00:00", "2026-02-01T00:00:00+00:00", "2026-03-01T00:00:00+00:00");
    let db = with_ranks(ME, &[(5, 55, march), (1, 10, january), (9, 40, february)]);
    let times: Vec<_> = series(&db).into_iter().map(|(_, _, at)| at).collect();
    assert_eq!(times, [january, february, march]);
}

#[test]
fn the_series_is_per_account() {
    let db = with_ranks(ME, &[(1, 10, "2026-01-01T00:00:00+00:00")]);
    add_ranks(&db, 999, &[(2, 20, "2026-01-02T00:00:00+00:00")]);
    assert_eq!(series(&db), [(1, 10, "2026-01-01T00:00:00+00:00".to_string())]);
}

#[test]
fn a_badge_is_a_tier_and_a_subtier() {
    let db = TestDb::new();
    // The fixture has tiers 0, 1, 6 and 11.
    load_ranks(&db, load_fixture("assets_ranks.json").as_array().unwrap(), "2026-06-27T00:00:00+00:00").unwrap();
    let tiers = list_ranks(&db).unwrap();
    for (badge, tier, subtier) in [(0, 0, 0), (10, 1, 0), (16, 1, 6), (63, 6, 3), (116, 11, 6)] {
        let rank = resolve_badge(badge, "seasonal", &tiers);
        assert_eq!((rank.tier, rank.subtier), (tier, subtier), "{badge}");
    }
    let named = |badge| resolve_badge(badge, "seasonal", &tiers);
    assert_eq!(named(0).name.as_deref(), Some("Obscurus"));
    assert_eq!(named(116).name.as_deref(), Some("Eternus"));
    assert!(named(116).badge_url.ends_with("/rank11_lg.png"));
}

#[test]
fn a_tier_without_a_row_keeps_its_numbers() {
    let rank = resolve_badge(95, "seasonal", &[]);
    assert_eq!((rank.tier, rank.subtier, rank.name, rank.color), (9, 5, None, None));
}
