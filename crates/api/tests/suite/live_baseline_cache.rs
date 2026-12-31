//! The live baseline cache: it is emptied when a match is ingested, but not before its
//! time floor has passed, and its keys hold what each population filters on.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rusqlite::params;

use crate::world::World;
use api::cache::{BaselineCache, LIVE_TTL};
use api::queries::abilities::ability_path_population;
use api::queries::ingest_version;
use api::scope::Scope;
use api::service::deaths::cached_population_deaths;
use api::service::improvement::{cached_baseline_early_deaths, improvement};
use api::service::item_page::cached_bought_against;
use api::service::metrics::{cached_baseline_laning, cached_baseline_performance};
use api::service::skill_order::cached_ability_paths;
use stats::ability_order::path_summary;

const WHEN: &str = "2026-06-15T12:00:00+00:00";
const HERO: i64 = 7;

fn ingest_match(world: &World, match_id: i64) {
    world.exec(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team, average_badge_team0,
                             average_badge_team1, raw_json, ingested_at)
         VALUES (?, ?, 600, '1', 0, 50, 50, '{}', ?)",
        params![match_id, WHEN, WHEN],
    );
}

fn world_with_a_match() -> World {
    let world = World::empty();
    ingest_match(&world, 1);
    world
}

/// One match of mine with a lane-end snapshot, which is what loads the baselines.
fn world_with_my_match() -> World {
    let world = world_with_a_match();
    world.exec("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, 'Wraith', 't')", [HERO]);
    world.exec(
        "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, won) VALUES (1, 1, 1, ?, 0, 1)",
        [HERO],
    );
    world.exec(
        "INSERT INTO laning_stats(match_id, player_slot, net_worth, last_hits, denies, sampled_at_s)
         VALUES (1, 1, 5000, 40, 5, 540)",
        [],
    );
    world
}

fn account(account_id: i64) -> Scope {
    Scope { account_id: Some(account_id), ..Default::default() }
}

fn read_paths(world: &World, scope: &Scope, hero_id: i64) {
    cached_ability_paths(&world.ctx(), scope, hero_id).unwrap();
}

fn hits_and_misses(world: &World) -> (u64, u64) {
    let stats = world.caches.live.stats();
    (stats.hits, stats.misses)
}

// ── Keys ─────────────────────────────────────────────────────────────────────

#[test]
fn a_second_read_hits_and_the_stats_show_it() {
    let world = world_with_a_match();
    read_paths(&world, &account(1), HERO);
    read_paths(&world, &account(1), HERO);
    let stats = world.caches.live.stats();
    assert_eq!((stats.hits, stats.misses, stats.size), (1, 1, 1));
    assert!(stats.maxsize > 0);
}

/// The same id is an item to one and a hero to the others.
#[test]
fn different_kinds_never_share_a_key() {
    let world = world_with_a_match();
    for _ in 0..2 {
        read_paths(&world, &account(1), 7);
        cached_bought_against(&world.ctx(), &account(1), 7).unwrap();
        cached_baseline_performance(&world.ctx(), &account(1)).unwrap();
        cached_baseline_laning(&world.ctx(), &account(1)).unwrap();
        cached_baseline_early_deaths(&world.ctx(), &account(1)).unwrap();
        cached_population_deaths(&world.ctx(), &account(1)).unwrap();
    }
    assert_eq!(hits_and_misses(&world), (6, 6));
}

/// The population leaves out the scoped account, so two accounts can't share an entry.
#[test]
fn every_field_the_population_filters_on_is_in_the_key() {
    let world = world_with_a_match();
    read_paths(&world, &account(1), HERO);
    let others = [
        (account(2), HERO),
        (Scope { game_mode: "4".into(), ..account(1) }, HERO),
        (Scope { era_ids: Some(vec![3]), ..account(1) }, HERO),
        (Scope { badge_min: 50, ..account(1) }, HERO),
        (Scope { badge_max: 29, ..account(1) }, HERO),
        (account(1), HERO + 1),
    ];
    for (scope, hero_id) in &others {
        read_paths(&world, scope, *hero_id);
    }
    assert_eq!(hits_and_misses(&world), (0, 1 + others.len() as u64));
}

/// A baseline holds every hero, so looking at one of them loads nothing new.
#[test]
fn choosing_a_hero_reuses_the_same_entries() {
    let world = world_with_my_match();
    let digest = |hero| improvement(&world.ctx(), &account(1), hero).unwrap();
    digest(None);
    let (_, misses) = hits_and_misses(&world);
    digest(Some(HERO));
    assert_eq!(hits_and_misses(&world).1, misses);
}

#[test]
fn in_lane_and_min_games_are_not_in_the_key() {
    let world = world_with_a_match();
    read_paths(&world, &Scope { in_lane: false, min_games: 3, ..account(1) }, HERO);
    read_paths(&world, &Scope { in_lane: true, min_games: 9, ..account(1) }, HERO);
    assert_eq!(hits_and_misses(&world), (1, 1));
}

/// The test world's live cache has no time floor.
#[test]
fn a_new_match_invalidates() {
    let world = world_with_a_match();
    read_paths(&world, &account(1), HERO);
    read_paths(&world, &account(1), HERO);
    ingest_match(&world, 2);
    read_paths(&world, &account(1), HERO);
    assert_eq!(hits_and_misses(&world), (1, 2));
}

/// The queue is drained newest first, so an import mostly adds matches older than the
/// newest one. The other signals are for changes that add no match.
#[test]
fn every_change_to_the_population_invalidates() {
    let changes = [
        "INSERT INTO matches SELECT match_id - 1, start_time, duration_s, game_mode, winning_team, era_id,
                                    average_badge_team0, average_badge_team1, raw_json, ingested_at FROM matches",
        // reprocess-archive replaces a match's kills, here by the same ones
        "DELETE FROM kill_events; INSERT INTO kill_events(match_id, game_time_s, victim_slot) VALUES (1, 60, 1)",
        "INSERT INTO worker_meta(key, value) VALUES ('last_reprocess_at', '2026-06-21T00:00:00+00:00')",
        "INSERT INTO patch_eras(label, started_at) VALUES ('new', '2027-01-01T00:00:00+00:00')",
    ];
    for change in changes {
        let world = world_with_a_match();
        world.exec("INSERT INTO kill_events(match_id, game_time_s, victim_slot) VALUES (1, 60, 1)", []);
        read_paths(&world, &account(1), HERO);
        world.db.execute_batch(change).unwrap();
        read_paths(&world, &account(1), HERO);
        assert_eq!(hits_and_misses(&world), (0, 2), "{change}");
    }
}

#[test]
fn the_cached_result_matches_the_direct_query() {
    let world = World::empty();
    world.exec("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, 'Wraith', 't')", [HERO]);
    for match_id in 1000..1006 {
        ingest_match(&world, match_id);
        // Account 1 is the scoped one, so only account 2's games are in the population.
        for (slot, account_id) in [(1, 1), (2, 2)] {
            world.exec(
                "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, won)
                 VALUES (?, ?, ?, ?, ?, 1)",
                [match_id, slot, account_id, HERO, slot - 1],
            );
            for (point, ability) in (1..).zip([10, 10, 10, 10, 20, 20, 20, 20]) {
                world.exec(
                    "INSERT INTO ability_events(match_id, player_slot, account_id, hero_id, ability_id, point_number,
                                                game_time_s)
                     VALUES (?, ?, ?, ?, ?, ?, ?)",
                    [match_id, slot, account_id, HERO, ability, point, point * 60],
                );
            }
        }
    }
    let direct = ability_path_population(&world.db, &account(1), HERO).unwrap();
    let cached = cached_ability_paths(&world.ctx(), &account(1), HERO).unwrap();
    assert_eq!(cached.paths, path_summary(&direct.games));
    assert_eq!((cached.paths.qualifying, cached.paths.players), (6, 1));
}

// ── The time floor ───────────────────────────────────────────────────────────

/// A cache on a clock the test moves, over a database the test ingests matches into.
struct Floored {
    world: World,
    cache: BaselineCache,
    seconds: Arc<AtomicU64>,
}

impl Floored {
    fn new(ttl: Duration) -> Self {
        let seconds = Arc::new(AtomicU64::new(0));
        let (start, elapsed) = (Instant::now(), seconds.clone());
        let clock = move || start + Duration::from_secs(elapsed.load(Ordering::Relaxed));
        let cache = BaselineCache::with_clock(8, ingest_version, ttl, Box::new(clock));
        Floored { world: world_with_a_match(), cache, seconds }
    }

    fn pass(&self, seconds: u64) {
        self.seconds.fetch_add(seconds, Ordering::Relaxed);
    }

    /// Read once, and return the (hits, misses) so far.
    fn read(&self) -> (u64, u64) {
        self.cache.get_or_load(&self.world.db, "k".into(), || Ok(())).unwrap();
        (self.cache.stats().hits, self.cache.stats().misses)
    }
}

/// Neither a new match alone nor time alone invalidates, only both.
#[test]
fn a_new_match_shows_only_once_the_floor_has_passed() {
    let floored = Floored::new(LIVE_TTL);
    assert_eq!(floored.read(), (0, 1));
    ingest_match(&floored.world, 2);
    assert_eq!(floored.read(), (1, 1)); // still inside the floor
    floored.pass(LIVE_TTL.as_secs() - 1);
    assert_eq!(floored.read(), (2, 1));
    floored.pass(1);
    assert_eq!(floored.read(), (2, 2));
}

#[test]
fn without_a_new_match_the_entry_outlives_the_floor() {
    let floored = Floored::new(LIVE_TTL);
    assert_eq!(floored.read(), (0, 1));
    floored.pass(10_000);
    assert_eq!(floored.read(), (1, 1));
}

/// The snapshot cache's mode.
#[test]
fn with_no_floor_the_version_is_read_every_time() {
    let floored = Floored::new(Duration::ZERO);
    assert_eq!(floored.read(), (0, 1));
    ingest_match(&floored.world, 2);
    assert_eq!(floored.read(), (0, 2));
}
