//! The snapshot baseline cache: the same numbers as the query, one entry for every scope
//! the query can't tell apart, and never a stale baseline after a refresh.

use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::world::{E_BRACKET, E_WEAK, HERO_ME, SNAPSHOT, World};
use api::cache::BaselineCache;
use api::queries::stored::StoredEras;
use api::queries::{baseline_version, items::baseline_item_stats, matchups::baseline_matchups};
use api::scope::Scope;
use api::service::item_page::cached_baseline_item_population;
use api::service::items::{cached_baseline_hero_buy_counts, cached_baseline_item_stats};
use api::service::matchups::cached_baseline_matchups;

fn my_scope() -> Scope {
    Scope { account_id: Some(1), ..Default::default() }
}

fn stored_eras(world: &World, scope: &Scope) -> StoredEras {
    StoredEras::of(&world.db, scope).unwrap()
}

/// The population's games on my hero against `enemy`, through the cache.
fn cached_games(world: &World, scope: &Scope, enemy: i64) -> Option<i64> {
    let baseline = cached_baseline_matchups(&world.ctx(), scope, SNAPSHOT).unwrap();
    baseline.iter().find(|(cell, _)| cell.group == (HERO_ME, enemy)).map(|(_, count)| count.matches)
}

fn hits_and_misses(world: &World) -> (u64, u64) {
    let stats = world.caches.snapshot.stats();
    (stats.hits, stats.misses)
}

fn add_games_in_place(world: &World) {
    world.exec(
        "UPDATE baseline_hero_matchups SET matches = matches + 1000
         WHERE snapshot_id = ? AND hero_id = ? AND enemy_hero_id = ?",
        [SNAPSHOT, HERO_ME, E_WEAK],
    );
}

// ── Transparency ─────────────────────────────────────────────────────────────

#[test]
fn a_hit_returns_the_same_numbers_and_skips_the_query() {
    let world = World::seeded();
    let direct = baseline_matchups(&world.db, &my_scope(), &stored_eras(&world, &my_scope()), SNAPSHOT).unwrap();

    let first = cached_baseline_matchups(&world.ctx(), &my_scope(), SNAPSHOT).unwrap();
    add_games_in_place(&world); // a second query would see this
    let second = cached_baseline_matchups(&world.ctx(), &my_scope(), SNAPSHOT).unwrap();

    assert_eq!((&*first, &*second), (&direct, &direct));
    assert_eq!(hits_and_misses(&world), (1, 1));
}

#[test]
fn cached_item_stats_match_the_direct_query() {
    let world = World::seeded();
    let direct = baseline_item_stats(&world.db, &my_scope(), &[0], HERO_ME, SNAPSHOT).unwrap();
    let cached = cached_baseline_item_stats(&world.ctx(), &my_scope(), HERO_ME, SNAPSHOT).unwrap();
    assert_eq!(*cached, direct);
    assert!(!direct.is_empty());
}

// ── What is in the key ───────────────────────────────────────────────────────

/// The baseline against McGinnis is stored in three brackets of 100 games.
#[test]
fn the_badge_range_changes_the_key_and_the_result() {
    let world = World::seeded();
    let narrow = Scope { badge_min: 0, badge_max: 30, ..my_scope() };
    assert_eq!(cached_games(&world, &my_scope(), E_BRACKET), Some(300));
    assert_eq!(cached_games(&world, &narrow, E_BRACKET), Some(100));
    assert_eq!(hits_and_misses(&world), (0, 2));
}

/// The seeded rows are all overall ones, none of them in-lane.
#[test]
fn in_lane_changes_the_key() {
    let world = World::seeded();
    let in_lane = Scope { in_lane: true, ..my_scope() };
    assert!(!cached_baseline_matchups(&world.ctx(), &my_scope(), SNAPSHOT).unwrap().is_empty());
    assert!(cached_baseline_matchups(&world.ctx(), &in_lane, SNAPSHOT).unwrap().is_empty());
    assert_eq!(hits_and_misses(&world), (0, 2));
}

#[test]
fn eras_change_the_key() {
    let world = World::seeded();
    cached_games(&world, &my_scope(), E_WEAK);
    cached_games(&world, &Scope { era_ids: Some(vec![2]), ..my_scope() }, E_WEAK);
    assert_eq!(hits_and_misses(&world), (0, 2));
}

/// The query ignores both, so every user at the same rank shares an entry.
#[test]
fn the_account_and_the_mode_do_not_change_the_key() {
    let world = World::seeded();
    cached_games(&world, &my_scope(), E_WEAK);
    cached_games(&world, &Scope { account_id: Some(999), game_mode: "4".into(), ..Default::default() }, E_WEAK);
    assert_eq!(hits_and_misses(&world), (1, 1));
}

/// The same numbers in the key, for five kinds of value. The brackets are the fifth, which
/// the last three each look up while loading.
#[test]
fn different_kinds_never_share_a_key() {
    let world = World::seeded();
    let (ctx, scope) = (world.ctx(), my_scope());
    for _ in 0..2 {
        cached_baseline_matchups(&ctx, &scope, SNAPSHOT).unwrap();
        cached_baseline_item_stats(&ctx, &scope, HERO_ME, SNAPSHOT).unwrap();
        cached_baseline_item_population(&ctx, &scope, SNAPSHOT, HERO_ME).unwrap();
        cached_baseline_hero_buy_counts(&ctx, &scope, SNAPSHOT, HERO_ME).unwrap();
    }
    assert_eq!(hits_and_misses(&world), (6, 5));
}

// ── Invalidation ─────────────────────────────────────────────────────────────

#[test]
fn a_new_snapshot_invalidates_even_the_same_key() {
    let world = World::seeded();
    cached_games(&world, &my_scope(), E_WEAK);
    world.exec(
        "INSERT INTO baseline_snapshots(snapshot_id, fetched_at, notes) VALUES (2, '2026-06-20T00:00:00+00:00', 'new')",
        [],
    );
    cached_games(&world, &my_scope(), E_WEAK);
    assert_eq!(hits_and_misses(&world), (0, 2));
}

/// A staggered refresh rewrites rows inside the same snapshot and a retry touches neither
/// the snapshot nor the refresh times, so each has its own signal.
#[test]
fn a_refresh_inside_the_same_snapshot_is_never_stale() {
    let signals = [
        "INSERT INTO baseline_refresh_state(era_id, last_refreshed_at) VALUES (0, '2026-06-21T00:00:00+00:00')",
        "INSERT INTO worker_meta(key, value) VALUES ('last_baseline_retry_at', '2026-06-21T00:00:00+00:00')",
    ];
    for signal in signals {
        let world = World::seeded();
        assert_eq!(cached_games(&world, &my_scope(), E_WEAK), Some(500));
        add_games_in_place(&world);
        world.exec(signal, []);
        assert_eq!(cached_games(&world, &my_scope(), E_WEAK), Some(1500), "{signal}");
    }
}

// ── The cache itself ─────────────────────────────────────────────────────────

#[test]
fn the_least_recently_used_entry_goes_first() {
    let world = World::seeded();
    let cache = BaselineCache::new(2, baseline_version, Duration::ZERO);
    let load = |n: i64| *cache.get_or_load(&world.db, n.to_string(), || Ok(n)).unwrap();

    load(1);
    load(2);
    load(1); // now 2 is the oldest
    load(3); // over capacity: 2 goes

    assert_eq!(cache.stats().size, 2);
    assert_eq!(load(1), 1);
    assert_eq!(cache.stats().hits, 2);
    load(2);
    assert_eq!(cache.stats().misses, 4);
}

#[test]
fn a_failed_load_is_not_cached() {
    let world = World::seeded();
    let cache = BaselineCache::new(2, baseline_version, Duration::ZERO);
    let failed = cache.get_or_load::<i64>(&world.db, "k".into(), || Err(api::Error::Internal("broken".into())));
    assert!(failed.is_err());
    assert_eq!(*cache.get_or_load(&world.db, "k".into(), || Ok(1)).unwrap(), 1);
}

/// A cold population scan takes seconds. Four pages asking for it at once must not each
/// run it.
#[test]
fn concurrent_requests_for_one_key_share_one_load() {
    let world = World::seeded();
    let cache = BaselineCache::new(4, baseline_version, Duration::ZERO);
    let loads = AtomicUsize::new(0);
    std::thread::scope(|threads| {
        for _ in 0..4 {
            threads.spawn(|| {
                let conn = tracker::db::connect(&world.db.path).unwrap();
                let slow = || {
                    loads.fetch_add(1, Ordering::Relaxed);
                    std::thread::sleep(Duration::from_millis(300));
                    Ok(7)
                };
                assert_eq!(*cache.get_or_load(&conn, "k".into(), slow).unwrap(), 7);
            });
        }
    });
    assert_eq!(loads.into_inner(), 1);
    assert_eq!((cache.stats().hits, cache.stats().misses), (3, 1));
}

/// The one that waited must not take the failure for an answer.
#[test]
fn a_waiting_request_loads_for_itself_after_a_failure() {
    let world = World::seeded();
    let cache = BaselineCache::new(4, baseline_version, Duration::ZERO);
    let started = Barrier::new(2);
    std::thread::scope(|threads| {
        threads.spawn(|| {
            let conn = tracker::db::connect(&world.db.path).unwrap();
            let failed = cache.get_or_load::<i64>(&conn, "k".into(), || {
                started.wait();
                std::thread::sleep(Duration::from_millis(200));
                Err(api::Error::Internal("broken".into()))
            });
            assert!(failed.is_err());
        });
        started.wait();
        assert_eq!(*cache.get_or_load(&world.db, "k".into(), || Ok(1)).unwrap(), 1);
    });
}

#[test]
fn concurrent_requests_get_their_own_values() {
    let world = World::seeded();
    let cache = BaselineCache::new(4, baseline_version, Duration::ZERO);
    std::thread::scope(|threads| {
        for _ in 0..8 {
            threads.spawn(|| {
                let conn = tracker::db::connect(&world.db.path).unwrap();
                for i in 0..200 {
                    let n = i % 8;
                    assert_eq!(*cache.get_or_load(&conn, n.to_string(), || Ok(n)).unwrap(), n);
                }
            });
        }
    });
    let stats = cache.stats();
    assert_eq!(stats.hits + stats.misses, 8 * 200);
    assert!(stats.size <= 4);
}
