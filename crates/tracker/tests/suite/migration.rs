//! The schema, and upgrading an older database in place.

use std::collections::BTreeSet;
use std::sync::Barrier;

use rusqlite::types::FromSql;
use rusqlite::{Connection, ErrorCode, Row};
use tracker::db::connect;
use tracker::migrate::{MigrateError, STEPS, migrate, migrate_to, schema_version};
use tracker::testing::{TestDb, repo_root};

const HEAD: usize = 28;

fn rows<T>(conn: &Connection, sql: &str, map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>) -> Vec<T> {
    conn.prepare(sql).unwrap().query_map([], map).unwrap().map(Result::unwrap).collect()
}

fn value<T: FromSql>(conn: &Connection, sql: &str) -> T {
    conn.query_row(sql, [], |row| row.get(0)).unwrap_or_else(|e| panic!("{sql}: {e}"))
}

fn set<const N: usize>(names: [&str; N]) -> BTreeSet<String> {
    names.map(str::to_string).into()
}

fn names_of_type(conn: &Connection, kind: &str) -> BTreeSet<String> {
    BTreeSet::from_iter(rows(conn, &format!("SELECT name FROM sqlite_master WHERE type = '{kind}'"), |r| r.get(0)))
}

fn columns(conn: &Connection, table: &str) -> BTreeSet<String> {
    BTreeSet::from_iter(rows(conn, &format!("PRAGMA table_info({table})"), |r| r.get("name")))
}

fn index_columns(conn: &Connection, index: &str) -> Vec<String> {
    rows(conn, &format!("PRAGMA index_info({index})"), |r| r.get("name"))
}

/// A database that stopped at schema `version`, with some rows in it, then upgraded.
fn upgraded_from(version: usize, seed: &str) -> TestDb {
    let db = TestDb::unmigrated();
    migrate_to(&db, version).unwrap();
    assert_eq!(schema_version(&db).unwrap(), version);
    db.execute_batch(seed).unwrap();
    let applied = migrate(&db).unwrap();
    assert_eq!((applied.len(), schema_version(&db).unwrap()), (HEAD - version, HEAD));
    db
}

fn assert_constraint_violation(result: rusqlite::Result<usize>) {
    assert_eq!(result.unwrap_err().sqlite_error_code(), Some(ErrorCode::ConstraintViolation));
}

// ── The newest schema ────────────────────────────────────────────────────────

#[test]
fn all_tables_views_and_indexes_are_created() {
    let db = TestDb::new();
    let expected = [
        (
            "table",
            &[
                "heroes",
                "items",
                "ranks",
                "patch_eras",
                "matches",
                "match_players",
                "account_rank_history",
                "match_item_purchases",
                "baseline_hero_matchups",
                "baseline_hero_item_stats",
                "baseline_snapshots",
                "baseline_refresh_state",
                "tracked_accounts",
                "sync_state",
                "fetch_queue",
                "raw_api_responses",
                "era_candidates",
                "worker_meta",
                "kill_events",
                "steam_personas",
                "account_labels",
                "laning_stats",
                "users",
                "user_accounts",
                "sessions",
                "account_match_summaries",
                "discovery_requests",
                "baseline_fetch_failures",
                "abilities",
                "ability_events",
                "ranked_seasons",
                "item_components",
                "baseline_hero_totals",
            ][..],
        ),
        ("view", &["v_my_matchups", "v_my_item_stats", "v_account_matches"]),
        (
            "index",
            &[
                "idx_mp_hero",
                "idx_ke_match_victim",
                "idx_ke_match_killer",
                "idx_fetch_queue_drain",
                "idx_ams_account_start",
                "idx_fetch_queue_account",
                "idx_ae_match_slot",
                "idx_mp_account_match",
            ],
        ),
    ];
    for (kind, names) in expected {
        let found = names_of_type(&db, kind);
        let missing: Vec<&&str> = names.iter().filter(|name| !found.contains(**name)).collect();
        assert!(missing.is_empty(), "{kind}: {missing:?}");
    }
}

#[test]
fn the_schema_version_is_the_number_of_steps() {
    assert_eq!(STEPS.len(), HEAD);
    assert_eq!(schema_version(&TestDb::new()).unwrap(), HEAD);
}

/// The steps are compiled in, so a new SQL file does nothing until it is listed.
#[test]
fn every_migration_file_is_a_step_in_order() {
    let folder = std::fs::read_dir(repo_root().join("db/migrations")).unwrap();
    let mut files: Vec<String> = folder.map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
    files.sort();
    files.insert(0, "schema.sql".to_string());
    assert_eq!(STEPS.iter().map(|(name, _)| *name).collect::<Vec<_>>(), files);
}

#[test]
fn migrating_again_changes_nothing() {
    let db = TestDb::unmigrated();
    assert_eq!(migrate(&db).unwrap().len(), HEAD);
    assert!(migrate(&db).unwrap().is_empty());
    assert_eq!(schema_version(&db).unwrap(), HEAD);
}

// ── Interrupted and simultaneous upgrades ────────────────────────────────────

fn foreign_keys_on(conn: &Connection) -> bool {
    value::<i64>(conn, "PRAGMA foreign_keys") == 1
}

/// Step 026 adds columns, then creates tables. A table already in the way makes it fail
/// after the columns, which is what a crash half way through would leave behind.
#[test]
fn a_step_that_fails_half_way_leaves_nothing_behind_and_can_be_retried() {
    let db = TestDb::unmigrated();
    migrate_to(&db, 25).unwrap();
    db.execute_batch("CREATE TABLE baseline_hero_totals (in_the_way INTEGER)").unwrap();

    assert!(matches!(migrate(&db), Err(MigrateError::Db(_))));
    assert_eq!(schema_version(&db).unwrap(), 25);
    assert!(!columns(&db, "items").contains("cost"), "the finished half was undone");
    assert!(!names_of_type(&db, "table").contains("item_components"));

    db.execute_batch("DROP TABLE baseline_hero_totals").unwrap();
    assert_eq!(migrate(&db).unwrap().len(), HEAD - 25);
    assert_eq!(schema_version(&db).unwrap(), HEAD);
}

/// Steps 005 and 011 rebuild tables with foreign keys off, so they check them at the end.
#[test]
fn a_rebuild_that_finds_a_broken_foreign_key_is_undone() {
    let db = TestDb::unmigrated();
    migrate_to(&db, 4).unwrap();
    db.execute_batch(
        "PRAGMA foreign_keys = OFF;
         INSERT INTO sync_state(account_id) VALUES (404);
         PRAGMA foreign_keys = ON;",
    )
    .unwrap();

    let error = migrate(&db).unwrap_err();
    assert!(matches!(error, MigrateError::ForeignKeys { step: "005_player_slot.sql", .. }), "{error}");
    assert_eq!(schema_version(&db).unwrap(), 4);
    assert!(!columns(&db, "match_players").contains("player_slot"));
    assert!(foreign_keys_on(&db), "enforced again after a failure");

    db.execute_batch("DELETE FROM sync_state").unwrap();
    migrate(&db).unwrap();
    assert!(foreign_keys_on(&db), "enforced again after a success");
}

/// The api and worker containers start together and both migrate the same file.
#[test]
fn processes_migrating_at_once_apply_each_step_once() {
    const PROCESSES: usize = 3;
    for start in [0, 4, 12, 24] {
        for _ in 0..3 {
            let db = TestDb::unmigrated();
            migrate_to(&db, start).unwrap();
            let ready = Barrier::new(PROCESSES);
            let run = || {
                let conn = connect(&db.path).unwrap();
                ready.wait();
                migrate(&conn).unwrap_or_else(|e| panic!("from {start}: {e}"))
            };
            let mut applied: Vec<&str> = std::thread::scope(|scope| {
                let runs: Vec<_> = (0..PROCESSES).map(|_| scope.spawn(run)).collect();
                runs.into_iter().flat_map(|run| run.join().unwrap()).collect()
            });
            applied.sort_unstable_by_key(|name| STEPS.iter().position(|(step, _)| step == name));
            assert_eq!(applied, STEPS[start..].iter().map(|(name, _)| *name).collect::<Vec<_>>(), "from {start}");
            assert_eq!(schema_version(&db).unwrap(), HEAD);
        }
    }
}

#[test]
fn tables_have_exactly_these_columns() {
    let db = TestDb::new();
    let expected = [
        ("steam_personas", set(["account_id", "persona_name", "avatar_url", "fetched_at"])),
        ("account_labels", set(["user_id", "account_id", "display_name", "updated_at"])),
        ("account_rank_history", set(["account_id", "match_id", "badge", "recorded_at"])),
        ("sessions", set(["token", "user_id", "created_at", "expires_at"])),
        ("discovery_requests", set(["account_id", "requested_at"])),
        ("abilities", set(["ability_id", "name", "ability_type", "image_url", "fetched_at"])),
        (
            "ability_events",
            set([
                "event_id",
                "match_id",
                "player_slot",
                "account_id",
                "hero_id",
                "ability_id",
                "point_number",
                "game_time_s",
            ]),
        ),
        (
            "account_match_summaries",
            set([
                "account_id",
                "match_id",
                "hero_id",
                "start_time",
                "game_mode",
                "won",
                "kills",
                "deaths",
                "assists",
                "net_worth",
                "last_hits",
                "denies",
                "duration_s",
                "fetched_at",
            ]),
        ),
    ];
    for (table, names) in expected {
        assert_eq!(columns(&db, table), names, "{table}");
    }
}

#[test]
fn tables_have_the_new_columns_and_not_the_replaced_ones() {
    let db = TestDb::new();
    let expected = [
        ("users", &["user_id", "created_at", "steam_account_id"][..], &[][..]),
        ("fetch_queue", &["deferred_since", "next_retry_at"], &[]),
        ("matches", &["average_badge_team0", "average_badge_team1"], &["average_badge"]),
        ("match_item_purchases", &["sold_time_s"], &["sold"]),
    ];
    for (table, present, absent) in expected {
        let found = columns(&db, table);
        assert!(present.iter().all(|name| found.contains(*name)), "{table}: {found:?}");
        assert!(!absent.iter().any(|name| found.contains(*name)), "{table}: {found:?}");
    }
}

/// The drain loop picks a row on every step, so its queries must not scan the queue.
#[test]
fn the_queue_indexes_cover_the_drain_queries() {
    let db = TestDb::new();
    assert_eq!(index_columns(&db, "idx_fetch_queue_drain"), ["status", "next_retry_at", "discovered_at"]);
    assert_eq!(index_columns(&db, "idx_fetch_queue_account"), ["status", "discovered_for_account", "match_id"]);
}

/// Every baseline query names a snapshot and its eras, so a read must go straight to
/// those rows. The table holds dozens of eras.
#[test]
fn the_baseline_keys_find_an_era_without_reading_the_others() {
    let db = TestDb::new();
    for table in ["baseline_hero_matchups", "baseline_hero_item_stats", "baseline_hero_totals"] {
        let plan = format!("EXPLAIN QUERY PLAN SELECT SUM(matches) FROM {table} WHERE snapshot_id = 1 AND era_id = 2");
        let steps: Vec<String> = rows(&db, &plan, |r| r.get("detail"));
        assert!(steps[0].contains("(snapshot_id=? AND era_id=?)"), "{table}: {steps:?}");
    }
}

/// An index that starts another index of the same table only costs space and writes.
#[test]
fn no_index_repeats_the_start_of_another() {
    let db = TestDb::new();
    for table in names_of_type(&db, "table") {
        let names: Vec<String> = rows(&db, &format!("PRAGMA index_list({table})"), |r| r.get("name"));
        let indexes: Vec<_> = names.iter().map(|name| (name, index_columns(&db, name))).collect();
        for (name, columns) in &indexes {
            let repeated = indexes.iter().any(|(other, longer)| other != name && longer.starts_with(columns));
            assert!(!repeated, "{table}: {name}");
        }
    }
}

/// A brand-new hero must never block a summary row.
#[test]
fn match_summaries_have_no_foreign_keys() {
    let db = TestDb::new();
    assert_eq!(db.count("SELECT COUNT(*) FROM pragma_foreign_key_list('account_match_summaries')"), 0);
}

/// A summary shows only until the match's metadata arrives, so a match counts once.
#[test]
fn the_account_matches_view_shows_each_match_once() {
    let db = TestDb::new();
    let sql = "SELECT source, kills, player_damage FROM v_account_matches WHERE account_id = 1 AND match_id = 100";
    let shown = || -> Vec<(String, Option<i64>, Option<i64>)> { rows(&db, sql, |r| r.try_into()) };
    db.execute_batch(
        "INSERT INTO heroes(hero_id, name, fetched_at) VALUES (7, 'Wraith', 't');
         INSERT INTO account_match_summaries(account_id, match_id, hero_id, start_time, game_mode, won, kills, fetched_at)
         VALUES (1, 100, 7, 't', '1', 1, 5, 't');",
    )
    .unwrap();
    assert_eq!(shown(), [("summary".to_string(), Some(5), None)]);

    db.execute_batch(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team, raw_json, ingested_at)
         VALUES (100, 't', 1800, '1', 0, '{}', 't');
         INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, kills, player_damage, won)
         VALUES (100, 1, 1, 7, 0, 5, 999, 1);",
    )
    .unwrap();
    assert_eq!(shown(), [("full".to_string(), Some(5), Some(999))]);
}

#[test]
fn a_fresh_database_has_the_local_user() {
    assert_eq!(rows::<i64>(&TestDb::new(), "SELECT user_id FROM users", |r| r.get(0)), [1]);
}

#[test]
fn two_users_cannot_claim_the_same_steam_account() {
    let db = TestDb::new();
    let insert = "INSERT INTO users(steam_account_id, created_at) VALUES (42, 't')";
    db.execute(insert, []).unwrap();
    assert_constraint_violation(db.execute(insert, []));
}

#[test]
fn an_era_candidate_is_kept_once_per_post() {
    let db = TestDb::new();
    let insert = "INSERT OR IGNORE INTO era_candidates(post_url, posted_at) VALUES ('http://x', '2026-06-01')";
    db.execute(insert, []).unwrap();
    db.execute(insert, []).unwrap();
    assert_eq!(db.count("SELECT COUNT(*) FROM era_candidates"), 1);
}

#[test]
fn a_player_with_an_unknown_hero_is_rejected() {
    let db = TestDb::new();
    db.execute(
        "INSERT INTO matches(match_id, start_time, duration_s, winning_team, raw_json, ingested_at)
         VALUES (1, '2026-01-01T00:00:00Z', 1800, 0, '{}', '2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    assert_constraint_violation(db.execute(
        "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, won) VALUES (1, 1, 100, 9999, 0, 1)",
        [],
    ));
}

// ── Upgrades ─────────────────────────────────────────────────────────────────

#[test]
fn an_upgrade_from_v1_keeps_its_data() {
    let db = upgraded_from(
        1,
        "INSERT INTO tracked_accounts(account_id, display_name, added_at)
         VALUES (891231519, 'me', '2026-06-01T00:00:00Z');",
    );
    assert_eq!(db.count("SELECT COUNT(*) FROM tracked_accounts"), 1);
    assert_eq!(db.count("SELECT COUNT(*) FROM era_candidates"), 0);
    assert_eq!(db.count("SELECT COUNT(*) FROM ranks"), 12); // migration 022 seeds the old ladder
    assert_eq!(db.count("SELECT COUNT(*) FROM baseline_refresh_state"), 0);
}

/// v5 stamps each row with its player's slot, read from the archived JSON. The slots
/// have gaps on purpose, and one player is anonymized (account 0).
#[test]
fn v5_fills_player_slots_from_the_raw_json() {
    let db = upgraded_from(
        4,
        r#"INSERT INTO heroes(hero_id, name, fetched_at) VALUES (7, 'Wraith', 't');
           INSERT INTO items(item_id, name, fetched_at) VALUES (100, 'Boots', 't');
           INSERT INTO matches(match_id, start_time, duration_s, winning_team, raw_json, ingested_at)
           VALUES (1, 't', 1800, 0, '{"match_info": {"match_id": 1, "players": [
               {"player_slot": 4, "account_id": 500},
               {"player_slot": 7, "account_id": 0},
               {"player_slot": 9, "account_id": 600}]}}', 't');
           INSERT INTO match_players(match_id, account_id, hero_id, team, won)
           VALUES (1, 500, 7, 0, 1), (1, 0, 7, 1, 0), (1, 600, 7, 1, 0);
           INSERT INTO match_item_purchases(match_id, account_id, item_id, purchase_time_s, sold_time_s)
           VALUES (1, 500, 100, 600, 0);"#,
    );
    let slots =
        rows::<(i64, i64)>(&db, "SELECT account_id, player_slot FROM match_players ORDER BY 1", |r| r.try_into());
    assert_eq!(slots, [(0, 7), (500, 4), (600, 9)]);
    assert_eq!(value::<i64>(&db, "SELECT player_slot FROM match_item_purchases WHERE item_id = 100"), 4);
}

/// v9 copies the names people typed; v11 then gives them to the first user.
#[test]
fn v9_copies_display_names_into_labels() {
    let db = upgraded_from(
        8,
        "INSERT INTO tracked_accounts(account_id, display_name, added_at) VALUES (5, 'Named', 't'), (6, NULL, 't');",
    );
    let labels = rows::<(i64, i64, String)>(&db, "SELECT user_id, account_id, display_name FROM account_labels", |r| {
        r.try_into()
    });
    assert_eq!(labels, [(1, 5, "Named".to_string())]);
}

#[test]
fn v11_links_tracked_accounts_and_labels_to_the_first_user() {
    let db = upgraded_from(
        10,
        "INSERT INTO tracked_accounts(account_id, is_self, added_at) VALUES (50, 1, 't'), (60, 0, 't');
         INSERT INTO account_labels(owner_id, account_id, display_name, updated_at) VALUES (0, 77, 'Rival', 't');",
    );
    let links = "SELECT account_id, is_self FROM user_accounts WHERE user_id = 1 ORDER BY 1";
    assert_eq!(rows::<(i64, i64)>(&db, links, |r| r.try_into()), [(50, 1), (60, 0)]);
    let label = "SELECT user_id, display_name FROM account_labels WHERE account_id = 77";
    assert_eq!(rows::<(i64, String)>(&db, label, |r| r.try_into()), [(1, "Rival".to_string())]);
}

/// v13 replaces the eras, bins every match again and drops baselines of eras that are
/// gone, but keeps the all-time ones (era 0).
#[test]
fn v13_replaces_the_eras_and_bins_matches_again() {
    let db = upgraded_from(
        12,
        "INSERT INTO matches(match_id, start_time, duration_s, winning_team, era_id, raw_json, ingested_at)
         VALUES (1, '2024-12-01T00:00:00Z', 1800, 0, NULL, '{}', 't'),
                (2, '2026-05-26T12:00:00Z', 1800, 0, NULL, '{}', 't');
         INSERT INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id, era_id, badge_min, badge_max,
                                            same_lane, wins, matches, fetched_at)
         VALUES (1, 1, 2, 0, 0, 116, 0, 5, 10, 't'), (1, 1, 2, 999, 0, 116, 0, 5, 10, 't');
         INSERT INTO baseline_refresh_state(era_id, last_refreshed_at) VALUES (0, 't'), (999, 't');",
    );
    let eras =
        rows::<(String, String)>(&db, "SELECT label, started_at FROM patch_eras ORDER BY started_at", |r| r.try_into());
    assert_eq!(eras.len(), 12);
    assert_eq!(eras[0], ("Major Map Rework".into(), "2025-02-25T00:00:00Z".into()));
    assert_eq!(eras[11], ("Minor Update (Jun 11)".into(), "2026-06-11T00:00:00Z".into()));

    // The first match is older than every era.
    let binned = "SELECT match_id, label FROM matches LEFT JOIN patch_eras USING (era_id) ORDER BY 1";
    let labels = rows::<(i64, Option<String>)>(&db, binned, |r| r.try_into());
    assert_eq!(labels, [(1, None), (2, Some("Urn Update 2".to_string()))]);

    for table in ["baseline_hero_matchups", "baseline_refresh_state"] {
        assert_eq!(rows::<i64>(&db, &format!("SELECT era_id FROM {table}"), |r| r.get(0)), [0], "{table}");
    }
}

/// Rows from before v18 land in the lowest tier with no owner.
#[test]
fn v18_adds_drain_priority() {
    let db = upgraded_from(
        17,
        "INSERT INTO tracked_accounts(account_id, added_at) VALUES (5, 't');
         INSERT INTO sync_state(account_id) VALUES (5);
         INSERT INTO fetch_queue(match_id, discovered_at) VALUES (1, 't');",
    );
    let queued =
        rows::<(i64, Option<i64>)>(&db, "SELECT priority, discovered_for_account FROM fetch_queue", |r| r.try_into());
    assert_eq!(queued, [(0, None)]);
    assert_eq!(value::<Option<String>>(&db, "SELECT last_drained_at FROM sync_state"), None);
    let priority = "SELECT \"notnull\", dflt_value FROM pragma_table_info('fetch_queue') WHERE name = 'priority'";
    assert_eq!(rows::<(i64, String)>(&db, priority, |r| r.try_into()), [(1, "0".to_string())]);
}

/// The sync clocks that v20 and v23 add start as NULL: due now, and never pressed.
#[test]
fn new_sync_clocks_start_empty_and_keep_the_old_row() {
    for (version, column) in [(19, "next_discovery_at"), (22, "refresh_requested_at")] {
        let db = upgraded_from(
            version,
            "INSERT INTO tracked_accounts(account_id, added_at) VALUES (5, 't');
             INSERT INTO sync_state(account_id, last_synced_at) VALUES (5, 't');",
        );
        let sql = format!("SELECT last_synced_at, {column} FROM sync_state WHERE account_id = 5");
        let state = rows::<(String, Option<String>)>(&db, &sql, |r| r.try_into());
        assert_eq!(state, [("t".to_string(), None)], "{column}");
    }
}

#[test]
fn v21_upgrades_an_empty_v20_database() {
    let db = upgraded_from(20, "");
    assert_eq!(db.count("SELECT COUNT(*) FROM ability_events"), 0);
}

/// Every profile stays public until its owner opts in.
#[test]
fn v24_leaves_existing_profiles_public() {
    let db = upgraded_from(23, "INSERT INTO users(steam_account_id, created_at) VALUES (5, 't');");
    let sql = "SELECT steam_account_id, profile_private FROM users ORDER BY user_id";
    assert_eq!(rows::<(Option<i64>, i64)>(&db, sql, |r| r.try_into()), [(None, 0), (Some(5), 0)]);
}

/// v28 gives both baseline tables a new key. Every row survives, those of older
/// snapshots included.
#[test]
fn v28_keeps_every_baseline_row() {
    let db = upgraded_from(
        27,
        "INSERT INTO baseline_snapshots(snapshot_id, fetched_at) VALUES (1, 't'), (2, 't');
         INSERT INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id, era_id, badge_min, badge_max,
                                            same_lane, wins, matches, fetched_at)
         VALUES (1, 7, 8, 0, 0, 116, 0, 1, 2, 'old'), (2, 7, 8, 3, 50, 59, 0, 5, 10, 'new'),
                (2, 7, 8, 3, 50, 59, 1, 6, 11, 'new'), (2, 6, 8, 3, 50, 59, 0, 7, 12, 'new');
         INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id, badge_min, badge_max,
                                              wins, matches, avg_purchase_s, fetched_at)
         VALUES (1, 7, 100, 0, 0, 116, 1, 2, NULL, 'old'), (2, 7, 100, 3, 50, 59, 5, 10, 61.5, 'new');",
    );
    type Matchup = (i64, i64, i64, i64, i64, i64, i64, i64, i64, String);
    let matchups = "SELECT snapshot_id, hero_id, enemy_hero_id, era_id, badge_min, badge_max, same_lane, wins, matches,
                           fetched_at FROM baseline_hero_matchups ORDER BY snapshot_id, wins";
    let text = |s: &str| s.to_string();
    assert_eq!(
        rows::<Matchup>(&db, matchups, |r| r.try_into()),
        [
            (1, 7, 8, 0, 0, 116, 0, 1, 2, text("old")),
            (2, 7, 8, 3, 50, 59, 0, 5, 10, text("new")),
            (2, 7, 8, 3, 50, 59, 1, 6, 11, text("new")),
            (2, 6, 8, 3, 50, 59, 0, 7, 12, text("new")),
        ]
    );
    type Item = (i64, i64, i64, i64, i64, i64, i64, i64, Option<f64>, String);
    let items = "SELECT snapshot_id, hero_id, item_id, era_id, badge_min, badge_max, wins, matches, avg_purchase_s,
                        fetched_at FROM baseline_hero_item_stats ORDER BY snapshot_id";
    assert_eq!(
        rows::<Item>(&db, items, |r| r.try_into()),
        [(1, 7, 100, 0, 0, 116, 1, 2, None, text("old")), (2, 7, 100, 3, 50, 59, 5, 10, Some(61.5), text("new"))]
    );
}
