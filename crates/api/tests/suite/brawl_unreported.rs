//! Street Brawl sends a placeholder 0 for denies. The API must return it as unknown, and
//! keep the real zeros of Normal games (presentation-spec scenario 10). Storing it is
//! tested in the ingest crate. The fixture is a real match, trimmed.

use std::collections::BTreeSet;

use api::match_detail::parse_players;
use api::scope::Scope;
use api::service::trends::{TrendMetric, trends};
use ingest::parse::{KnownIds, insert_match, parse_metadata};
use serde_json::{Value, json};
use tracker::testing::load_fixture;

use crate::habits::own_account;
use crate::world::World;

/// The tracked account who played the match.
const OWNER: i64 = 926_300_724;

fn brawl_meta() -> Value {
    load_fixture("match_metadata_brawl_136494270.json")
}

/// The same body, with the same zeros, as a Normal match.
fn normal_twin_meta() -> Value {
    let mut meta = brawl_meta();
    meta["match_info"]["match_id"] = json!(136_494_271);
    meta["match_info"]["game_mode"] = json!(1);
    meta
}

#[test]
fn a_brawl_roster_has_no_denies_and_a_normal_one_keeps_zero() {
    let players = parse_players(&brawl_meta());
    assert_eq!(players.len(), 8);
    assert!(players.iter().all(|p| p.denies.is_none() && p.net_worth.is_some()));

    let denies: BTreeSet<_> = parse_players(&normal_twin_meta()).iter().map(|p| p.denies).collect();
    assert_eq!(denies, BTreeSet::from([Some(0)]));
}

fn both_matches() -> World {
    let world = World::empty();
    // No curated era, so that the scope covers both matches.
    world.exec("DELETE FROM patch_eras", []);
    own_account(&world, OWNER);
    for meta in [brawl_meta(), normal_twin_meta()] {
        for player in meta["match_info"]["players"].as_array().unwrap() {
            let hero = player["hero_id"].as_i64().unwrap();
            world.exec(
                "INSERT OR IGNORE INTO heroes(hero_id, name, fetched_at) VALUES (?, ?, 't')",
                (hero, format!("Hero{hero}")),
            );
        }
        let body = meta.to_string();
        let parsed = parse_metadata(&meta, &body, &KnownIds::default(), None, "2026-11-13T00:00:00+00:00").unwrap();
        insert_match(&world.db, &parsed).unwrap();
    }
    world
}

fn metrics(world: &World, game_mode: &str) -> Vec<TrendMetric> {
    let scope = Scope { game_mode: game_mode.into(), ..Scope::default() };
    trends(&world.ctx(), &scope, "rolling", "week", 20, None).unwrap().metrics
}

fn metric<'a>(metrics: &'a [TrendMetric], key: &str) -> &'a TrendMetric {
    metrics.iter().find(|metric| metric.key == key).unwrap()
}

#[test]
fn brawl_trends_mark_denies_untracked_and_give_no_numbers() {
    let metrics = metrics(&both_matches(), "4");
    let denies = metric(&metrics, "denies");
    assert!(!denies.tracked);
    assert_eq!(denies.baseline, None);
    assert!(!denies.points.is_empty() && denies.points.iter().all(|point| point.value.is_none()));

    assert!(metrics.iter().filter(|metric| metric.key != "denies").all(|metric| metric.tracked));
    for key in ["player_damage", "kills"] {
        assert!(metric(&metrics, key).points.last().unwrap().value.is_some(), "{key}");
    }
}

#[test]
fn normal_trends_track_every_metric_and_keep_zero() {
    let metrics = metrics(&both_matches(), "1");
    assert!(metrics.iter().all(|metric| metric.tracked));
    assert_eq!(metric(&metrics, "denies").points.last().unwrap().value, Some(0.0));
}
