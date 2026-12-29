//! Ranked seasons and the two rank systems.
//!
//! Badges are numbered the same way (tier * 10 + subtier) on both ladders: 55 is Ritualist
//! 5 before the cutover of 2026-07-30 and Mystic 5 after it (docs/api-findings.md, "Ranked
//! seasons and rank systems").

use api::queries::{Season, list_ranked_seasons, list_ranks};
use api::scope::Scope;
use api::service::accounts::player_profile;
use api::service::overview::overview;
use api::service::ranks::{RankTimeline, SeasonEntry, rank_timeline, resolve_badge, season_for};
use chrono::{TimeDelta, TimeZone, Utc};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use tracker::migrate::{migrate, migrate_to};
use tracker::reference::load_ranks;
use tracker::testing::{TestDb, load_fixture};
use tracker::time::{parse_instant, to_iso};

use crate::world::{self, World};

const PLAYER: i64 = 891_231_519;
const SEASONAL_FIXTURE: &str = "assets_ranks_seasonal.json";
const SEASONAL_FETCHED_AT: &str = "2026-11-09T23:23:06+00:00";

const LEGACY_START: &str = "2024-10-10T00:00:00+00:00";
const S1_START: &str = "2026-07-30T17:00:00+00:00";
const S2_START: &str = "2026-11-05T20:00:00+00:00";

/// In Beta Season 2, with the seasonal ladder loaded.
fn season_2_world(mut world: World) -> World {
    world.now = Utc.with_ymd_and_hms(2026, 11, 10, 0, 0, 0).unwrap();
    load_ranks(&world.db, load_fixture(SEASONAL_FIXTURE).as_array().unwrap(), SEASONAL_FETCHED_AT).unwrap();
    world
}

fn insert_rank(world: &World, account_id: i64, match_id: i64, badge: i64, recorded_at: &str) {
    world.exec(
        "INSERT INTO account_rank_history(account_id, match_id, badge, recorded_at) VALUES (?, ?, ?, ?)",
        params![account_id, match_id, badge, recorded_at],
    );
}

// ── The seed ─────────────────────────────────────────────────────────────────

#[test]
fn seasons_are_seeded_with_the_api_dates() {
    let seasons = list_ranked_seasons(&TestDb::new()).unwrap();
    let rows: Vec<[&str; 4]> = seasons.iter().map(|s| [&*s.slug, &*s.label, &*s.rank_system, &*s.started_at]).collect();
    assert_eq!(
        rows,
        [
            ["legacy", "Legacy ranks", "legacy", LEGACY_START],
            ["beta-season-1", "Beta Season 1", "seasonal", S1_START],
            ["beta-season-2", "Beta Season 2", "seasonal", S2_START],
        ]
    );
}

// ── Which season an instant is in ────────────────────────────────────────────

fn slug_at<'a>(seasons: &'a [Season], when: &str) -> Option<&'a str> {
    season_for(seasons, parse_instant(when).unwrap()).unwrap().map(|season| season.slug.as_str())
}

#[test]
fn a_season_starts_at_its_first_instant() {
    let seasons = list_ranked_seasons(&TestDb::new()).unwrap();
    for (start, before, at) in [
        (LEGACY_START, None, "legacy"),
        (S1_START, Some("legacy"), "beta-season-1"),
        (S2_START, Some("beta-season-1"), "beta-season-2"),
    ] {
        let shifted = |seconds| to_iso(parse_instant(start).unwrap() + TimeDelta::seconds(seconds));
        assert_eq!(slug_at(&seasons, &shifted(-1)), before, "{start}");
        assert_eq!(slug_at(&seasons, start), Some(at), "{start}");
        assert_eq!(slug_at(&seasons, &shifted(1)), Some(at), "{start}");
    }
}

#[test]
fn there_is_no_season_before_the_first_one() {
    assert_eq!(slug_at(&list_ranked_seasons(&TestDb::new()).unwrap(), "2024-01-01T00:00:00+00:00"), None);
}

#[test]
fn the_last_season_has_no_end() {
    let seasons = list_ranked_seasons(&TestDb::new()).unwrap();
    assert_eq!(slug_at(&seasons, "2027-01-15T12:00:00+00:00"), Some("beta-season-2"));
}

/// The same instant written with "Z" sorts BELOW "+00:00" as a string, which would put this
/// rank in the previous season.
#[test]
fn seasons_compare_instants_not_strings() {
    let world = season_2_world(World::empty());
    let start = "2026-11-05T20:00:00Z";
    assert_eq!(slug_at(&list_ranked_seasons(&world.db).unwrap(), start), Some("beta-season-2"));
    insert_rank(&world, PLAYER, 1, 55, start);
    assert_eq!(timeline(&world).mmr_series[0].season, "beta-season-2");
}

// ── A badge is named by its rank system ──────────────────────────────────────

#[test]
fn badge_55_is_ritualist_in_legacy_and_mystic_in_seasonal() {
    let tiers = list_ranks(&season_2_world(World::empty()).db).unwrap();
    // Each system has its own badge art.
    for (system, name, art) in
        [("legacy", "Ritualist", "/ranks/rank5/badge_lg.png"), ("seasonal", "Mystic", "/ranks/rank05_lg.png")]
    {
        let rank = resolve_badge(55, system, &tiers);
        assert_eq!((rank.name.as_deref(), rank.subtier, &*rank.rank_system), (Some(name), 5, system));
        assert!(rank.badge_url.ends_with(art), "{}", rank.badge_url);
    }
}

// ── The rank timeline: points, seasons, peak, current rank ───────────────────

fn world_with_history() -> World {
    let world = season_2_world(World::empty());
    for (match_id, badge, recorded_at) in [
        (1, 0, "2024-06-01T00:00:00+00:00"),  // before ranks existed
        (2, 55, "2026-06-01T00:00:00+00:00"), // legacy Ritualist 5
        (3, 71, "2026-07-20T00:00:00+00:00"), // legacy Archon 1
        (4, 34, "2026-08-05T03:16:17+00:00"), // season 1 placement
        (5, 55, "2026-09-01T00:00:00+00:00"), // season 1 Mystic 5, its peak
        (6, 36, "2026-10-31T20:26:16+00:00"), // season 1, the latest; no season 2 games
    ] {
        insert_rank(&world, PLAYER, match_id, badge, recorded_at);
    }
    world
}

fn timeline(world: &World) -> RankTimeline {
    rank_timeline(&world.ctx(), PLAYER).unwrap()
}

fn slugs(seasons: &[SeasonEntry]) -> Vec<&str> {
    seasons.iter().map(|entry| entry.season.slug.as_str()).collect()
}

#[test]
fn points_are_named_by_their_own_season() {
    let series = timeline(&world_with_history()).mmr_series;
    // The point from before ranks has no season, so no system to name it, and is left out.
    assert_eq!(series.iter().map(|point| point.match_id).collect::<Vec<_>>(), [2, 3, 4, 5, 6]);
    let named = |i: usize| (&*series[i].season, &*series[i].rank.rank_system, series[i].rank.name.as_deref());
    assert_eq!(named(0), ("legacy", "legacy", Some("Ritualist")));
    assert_eq!(named(3), ("beta-season-1", "seasonal", Some("Mystic")));
    assert!(series[3].rank.badge_url.ends_with("rank05_lg.png"));
}

#[test]
fn seasons_are_listed_newest_first_with_peaks() {
    let seasons = timeline(&world_with_history()).seasons;
    assert_eq!(slugs(&seasons), ["beta-season-2", "beta-season-1", "legacy"]);
    assert_eq!(seasons.iter().map(|entry| entry.is_current).collect::<Vec<_>>(), [true, false, false]);
    assert_eq!(seasons[0].peak, None); // no ranked games in season 2 yet
    let peak = seasons[1].peak.as_ref().unwrap();
    assert_eq!((peak.rank.badge, peak.rank.name.as_deref(), peak.match_id), (55, Some("Mystic"), 5));
    assert_eq!(seasons[2].peak, None); // legacy never gets a peak

    let sent = world::json(&seasons[1]);
    let mut keys: Vec<&str> = sent.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["is_current", "label", "peak", "rank_system", "slug", "started_at"]);
}

#[test]
fn the_peak_is_the_first_time_a_badge_was_reached() {
    let world = season_2_world(World::empty());
    insert_rank(&world, PLAYER, 10, 40, "2026-08-10T00:00:00+00:00");
    insert_rank(&world, PLAYER, 11, 40, "2026-08-20T00:00:00+00:00");
    let seasons = timeline(&world).seasons;
    assert_eq!(seasons[1].season.slug, "beta-season-1");
    assert_eq!(seasons[1].peak.as_ref().unwrap().match_id, 10);
}

#[test]
fn a_season_that_has_not_started_is_not_listed() {
    let world = season_2_world(World::empty());
    world.exec(
        "INSERT INTO ranked_seasons(slug, label, rank_system, started_at)
         VALUES ('beta-season-3', 'Beta Season 3', 'seasonal', '2027-03-11T22:00:00+00:00')",
        [],
    );
    let seasons = timeline(&world).seasons;
    assert_eq!((&*seasons[0].season.slug, seasons[0].is_current), ("beta-season-2", true));
}

#[test]
fn the_current_rank_carries_its_season() {
    let rank = timeline(&world_with_history()).current_rank.unwrap();
    assert_eq!((rank.rank.badge, rank.rank.name.as_deref(), &*rank.season), (36, Some("Acolyte"), "beta-season-1"));
}

#[test]
fn the_profile_carries_the_current_rank_and_the_seasons() {
    let world = world_with_history();
    let profile = world::json(player_profile(&world.ctx(), PLAYER).unwrap());
    assert_eq!(profile["current_rank"]["season"], "beta-season-1");
    let slugs: Vec<&Value> = profile["seasons"].as_array().unwrap().iter().map(|season| &season["slug"]).collect();
    assert_eq!(slugs, ["beta-season-2", "beta-season-1", "legacy"]);
}

#[test]
fn the_overview_carries_the_same_timeline() {
    let world = season_2_world(World::seeded());
    insert_rank(&world, world::ME, 7, 45, "2026-11-07T01:35:26+00:00");
    let body = world::json(overview(&world.ctx(), &Scope::default(), true).unwrap());
    assert_eq!(body["account_id"], world::ME);
    assert_eq!(body["mmr_series"].as_array().unwrap().last().unwrap()["name"], "Sentinel");
    assert_eq!(body["current_rank"]["season"], "beta-season-2");
    let season = &body["seasons"][0];
    assert_eq!(json!([season["slug"], season["peak"]["badge"]]), json!(["beta-season-2", 45]));
}

// ── Upgrading a database whose ranks table holds one ladder ──────────────────

type Tier = (i64, String, String);

fn seasonal_tiers() -> Vec<Tier> {
    let text = |value: &Value| value.as_str().unwrap().to_string();
    let fixture = load_fixture(SEASONAL_FIXTURE);
    let tiers = fixture.as_array().unwrap().iter();
    tiers.map(|rank| (rank["tier"].as_i64().unwrap(), text(&rank["name"]), text(&rank["color"]))).collect()
}

/// A database with these ranks from before the second rank system, then upgraded.
fn upgraded(ranks: &[Tier], fetched_at: &str) -> TestDb {
    let db = TestDb::unmigrated();
    migrate_to(&db, 21).unwrap();
    for (tier, name, color) in ranks {
        db.execute(
            "INSERT INTO ranks(tier, name, color, fetched_at) VALUES (?, ?, ?, ?)",
            params![tier, name, color, fetched_at],
        )
        .unwrap();
    }
    migrate(&db).unwrap();
    db
}

fn rank_row(db: &Connection, system: &str, tier: i64) -> (String, String, String) {
    db.query_row(
        "SELECT name, color, fetched_at FROM ranks WHERE rank_system = ? AND tier = ?",
        params![system, tier],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )
    .unwrap()
}

#[test]
fn an_upgrade_keeps_seasonal_ranks_and_seeds_legacy() {
    let seasonal = seasonal_tiers();
    let db = upgraded(&seasonal, SEASONAL_FETCHED_AT);
    assert_eq!(db.count("SELECT COUNT(*) FROM ranks"), 24);
    for (tier, name, color) in seasonal {
        assert_eq!(rank_row(&db, "seasonal", tier), (name, color, SEASONAL_FETCHED_AT.to_string()));
    }
    assert_eq!(rank_row(&db, "legacy", 5).0, "Ritualist");
    assert_eq!(rank_row(&db, "legacy", 7).0, "Archon");
}

#[test]
fn an_upgrade_recognizes_a_table_of_legacy_ranks() {
    let mut ranks = seasonal_tiers();
    for (tier, name, _) in &mut ranks {
        let legacy = match *tier {
            3 => "Alchemist",
            4 => "Arcanist",
            5 => "Ritualist",
            6 => "Emissary",
            7 => "Archon",
            _ => continue,
        };
        *name = legacy.to_string();
    }
    let fetched_at = "2026-07-01T00:00:00+00:00";
    let db = upgraded(&ranks, fetched_at);
    // All of them are still the database's own rows, and none is in the seasonal ladder.
    let kept = format!("SELECT COUNT(*) FROM ranks WHERE rank_system = 'legacy' AND fetched_at = '{fetched_at}'");
    assert_eq!((db.count(&kept), db.count("SELECT COUNT(*) FROM ranks")), (12, 12));
}
