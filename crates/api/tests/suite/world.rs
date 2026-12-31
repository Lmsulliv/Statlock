//! A small, fully controlled world for the presentation-layer scenarios. The counts are
//! hand-picked so each scenario's verdict is predictable.

#![allow(dead_code)]

use api::Ctx;
use api::cache::Caches;
use chrono::{DateTime, TimeZone, Utc};
use rusqlite::{Connection, params};
use tracker::config::Config;
use tracker::testing::TestDb;

/// The tracked "self" account.
pub const ME: i64 = 1;
/// A synthetic, untracked enemy.
pub const ENEMY: i64 = 900_000;
pub const SNAPSHOT: i64 = 1;

/// The hero "I" play in Normal games, and in Street Brawl.
pub const HERO_ME: i64 = 7;
pub const HERO_BRAWL: i64 = 81;

pub const E_TWO: i64 = 17; // scenario 1: only 2 games, never a verdict
pub const E_BRACKET: i64 = 10; // scenario 2: split across rank brackets
pub const E_ERA: i64 = 15; // scenario 3: split across the E1/E2 boundary
pub const E_WEAK: i64 = 20; // scenario 5: confirmed weakness
pub const E_WATCH: i64 = 25; // scenario 5: large delta, unconfirmed
pub const E_BRAWL: i64 = 30; // scenario 7: Street Brawl opponent

pub const IT_WEAK: i64 = 100;
pub const IT_WATCH: i64 = 101;

pub const ERA1: i64 = 1;
pub const ERA2: i64 = 2;
pub const MAY: &str = "2026-05-15T12:00:00+00:00"; // before the E2 boundary
pub const JUNE: &str = "2026-06-15T12:00:00+00:00"; // after it
pub const BADGE_LOW: i64 = 20;
pub const BADGE_MID: i64 = 50;

/// A database plus everything a `Ctx` needs. Writes are open and login is off, as in
/// local use; the live cache has no time floor, so new data shows at once.
pub struct World {
    pub db: TestDb,
    pub now: DateTime<Utc>,
    pub caches: Caches,
    pub config: Config,
}

impl World {
    /// Migrated, with only what the migrations seed.
    pub fn empty() -> Self {
        let db = TestDb::new();
        let config = Config { db_path: db.path.clone(), open_writes: true, ..Config::default() };
        World {
            db,
            now: Utc.with_ymd_and_hms(2026, 12, 28, 12, 0, 0).unwrap(),
            caches: Caches::with_live_ttl(std::time::Duration::ZERO),
            config,
        }
    }

    /// Seeded with the presentation scenarios.
    pub fn seeded() -> Self {
        let world = World::empty();
        seed(&world.db.conn).expect("seed the test world");
        world
    }

    pub fn ctx(&self) -> Ctx<'_> {
        let user_id = Some(ingest::accounts::DEFAULT_USER_ID);
        Ctx { conn: &self.db.conn, now: self.now, caches: &self.caches, config: &self.config, user_id }
    }

    pub fn exec(&self, sql: &str, params: impl rusqlite::Params) {
        self.db.conn.execute(sql, params).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
}

/// A response as the JSON a client would get.
pub fn json(value: impl serde::Serialize) -> serde_json::Value {
    serde_json::to_value(value).expect("serializes")
}

/// Replace the eras the migrations seed with these, numbered from 1.
pub fn set_eras(conn: &Connection, eras: &[(&str, &str)]) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM patch_eras", [])?;
    conn.execute("DELETE FROM sqlite_sequence WHERE name = 'patch_eras'", [])?;
    for (label, started_at) in eras {
        conn.execute("INSERT INTO patch_eras(label, started_at) VALUES (?, ?)", [label, started_at])?;
    }
    Ok(())
}

/// What the field did on a hero in one stored bracket, with or without any item.
pub fn add_hero_totals(world: &World, hero: i64, era: i64, badges: (i64, i64), wins: i64, games: i64) {
    world.exec(
        "INSERT OR REPLACE INTO baseline_hero_totals(snapshot_id, hero_id, era_id, badge_min, badge_max, wins, matches,
                                                     fetched_at)
         VALUES (1, ?, ?, ?, ?, ?, ?, 't')",
        [hero, era, badges.0, badges.1, wins, games],
    );
}

/// One 1v1 match: I am slot 1 on team 0, the enemy slot 2 on team 1.
pub struct SeedMatch<'a> {
    pub match_id: i64,
    pub start: &'a str,
    pub mode: &'a str,
    pub my_hero: i64,
    pub enemy: i64,
    pub badge: i64,
    pub won: bool,
    pub era: i64,
    /// (item id, purchase second)
    pub items: &'a [(i64, i64)],
}

impl Default for SeedMatch<'_> {
    fn default() -> Self {
        SeedMatch {
            match_id: 0,
            start: JUNE,
            mode: "1",
            my_hero: HERO_ME,
            enemy: E_TWO,
            badge: BADGE_MID,
            won: true,
            era: ERA2,
            items: &[],
        }
    }
}

/// Everyone but me stands for a crowd: a baseline from one player's games is thin.
pub fn one_of_many(account_id: i64, match_id: i64) -> i64 {
    if account_id == ME { ME } else { account_id * 1000 + match_id % 40 }
}

pub fn add_match(conn: &Connection, m: SeedMatch<'_>) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team, era_id,
                             average_badge_team0, average_badge_team1, raw_json, ingested_at)
         VALUES (?, ?, 1800, ?, ?, ?, ?, ?, '{}', ?)",
        params![m.match_id, m.start, m.mode, i64::from(!m.won), m.era, m.badge, m.badge, JUNE],
    )?;
    for (slot, account, hero, team, won) in [(1, ME, m.my_hero, 0, m.won), (2, ENEMY, m.enemy, 1, !m.won)] {
        conn.execute(
            "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, won)
             VALUES (?, ?, ?, ?, ?, ?)",
            params![m.match_id, slot, account, hero, team, won],
        )?;
    }
    for (item, bought_at) in m.items {
        conn.execute(
            "INSERT INTO match_item_purchases(match_id, player_slot, account_id, item_id, purchase_time_s, sold_time_s)
             VALUES (?, 1, ?, ?, ?, 0)",
            params![m.match_id, ME, item, bought_at],
        )?;
    }
    Ok(())
}

fn seed(conn: &Connection) -> rusqlite::Result<()> {
    let heroes = [
        (HERO_ME, "Wraith"),
        (HERO_BRAWL, "Abrams"),
        (E_TWO, "Haze"),
        (E_BRACKET, "McGinnis"),
        (E_ERA, "Bebop"),
        (E_WEAK, "Lash"),
        (E_WATCH, "Vindicta"),
        (E_BRAWL, "Brawler"),
    ];
    for (id, name) in heroes {
        conn.execute("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, ?, ?)", params![id, name, JUNE])?;
    }
    for (id, name) in [(IT_WEAK, "Headshot Booster"), (IT_WATCH, "Extra Health")] {
        conn.execute("INSERT INTO items(item_id, name, fetched_at) VALUES (?, ?, ?)", params![id, name, JUNE])?;
    }
    conn.execute("INSERT INTO tracked_accounts(account_id, is_self, added_at) VALUES (?, 1, ?)", params![ME, JUNE])?;
    conn.execute(
        "INSERT INTO user_accounts(user_id, account_id, is_self, added_at) VALUES (1, ?, 1, ?)",
        params![ME, JUNE],
    )?;
    set_eras(conn, &[("E1", "2020-01-01T00:00:00+00:00"), ("E2", "2026-06-01T00:00:00+00:00")])?;

    let add = |m: SeedMatch<'_>| add_match(conn, m);
    // Scenario 1: 2 wins vs Haze, an interval too wide for a verdict.
    for i in 0..2 {
        add(SeedMatch { match_id: 1000 + i, ..Default::default() })?;
    }
    // Scenario 2: vs McGinnis, 4 games at a low badge (2 won) and 4 at a mid one (3 won).
    for i in 0..4 {
        let vs = SeedMatch { enemy: E_BRACKET, ..Default::default() };
        add(SeedMatch { match_id: 2000 + i, badge: BADGE_LOW, won: i < 2, ..vs })?;
        let vs = SeedMatch { enemy: E_BRACKET, ..Default::default() };
        add(SeedMatch { match_id: 2100 + i, won: i < 3, ..vs })?;
    }
    // Scenario 3: vs Bebop, 2 games in May (E1) and 2 in June (E2).
    for (match_id, start, era, won) in
        [(3000, MAY, ERA1, true), (3001, MAY, ERA1, false), (3100, JUNE, ERA2, true), (3101, JUNE, ERA2, false)]
    {
        add(SeedMatch { match_id, start, era, won, enemy: E_ERA, ..Default::default() })?;
    }
    // Scenario 5: a confirmed weakness vs Lash (6 of 30) with an item in each game, and a
    // watch-list entry vs Vindicta (1 of 5).
    for i in 0..30 {
        add(SeedMatch {
            match_id: 4000 + i,
            enemy: E_WEAK,
            won: i < 6,
            items: &[(IT_WEAK, 600)],
            ..Default::default()
        })?;
    }
    for i in 0..5 {
        add(SeedMatch {
            match_id: 4100 + i,
            enemy: E_WATCH,
            won: i < 1,
            items: &[(IT_WATCH, 350)],
            ..Default::default()
        })?;
    }
    // Scenario 7: Street Brawl games must never mix with Normal ones.
    for i in 0..3 {
        add(SeedMatch {
            match_id: 5000 + i,
            mode: "4",
            my_hero: HERO_BRAWL,
            enemy: E_BRAWL,
            won: i < 2,
            ..Default::default()
        })?;
    }

    conn.execute(
        "INSERT INTO baseline_snapshots(snapshot_id, fetched_at, notes) VALUES (?, ?, 'test')",
        params![SNAPSHOT, JUNE],
    )?;
    // (enemy, era, badge range, wins, games). McGinnis is split across three brackets, so
    // moving the rank slider sums different rows.
    let matchups = [
        (E_TWO, 0, 0, 116, 50, 100),
        (E_WEAK, 0, 0, 116, 250, 500),
        (E_WATCH, 0, 0, 116, 250, 500),
        (E_BRACKET, 0, 0, 30, 30, 100),
        (E_BRACKET, 0, 31, 60, 60, 100),
        (E_BRACKET, 0, 61, 116, 10, 100),
        (E_ERA, ERA2, 0, 116, 50, 100),
    ];
    for (enemy, era, badge_min, badge_max, wins, matches) in matchups {
        conn.execute(
            "INSERT INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id, era_id, badge_min, badge_max,
                                                wins, matches, fetched_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![SNAPSHOT, HERO_ME, enemy, era, badge_min, badge_max, wins, matches, JUNE],
        )?;
    }
    for (item, avg_purchase_s) in [(IT_WEAK, 540.0), (IT_WATCH, 300.0)] {
        conn.execute(
            "INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id, badge_min, badge_max,
                                                  wins, matches, avg_purchase_s, fetched_at)
             VALUES (?, ?, ?, 0, 0, 116, 250, 500, ?, ?)",
            params![SNAPSHOT, HERO_ME, item, avg_purchase_s, JUNE],
        )?;
    }
    // Half of these games are without the item, and won as often.
    conn.execute(
        "INSERT INTO baseline_hero_totals(snapshot_id, hero_id, era_id, badge_min, badge_max, wins, matches, fetched_at)
         VALUES (?, ?, 0, 0, 116, 500, 1000, ?)",
        params![SNAPSHOT, HERO_ME, JUNE],
    )?;
    Ok(())
}
