//! Match-history summaries. A freshly imported account shows real numbers from them,
//! flagged provisional. Once the full metadata arrives, the same screens gain the damage
//! metrics, the flag goes, and no match counts twice. A scope narrowed by era or badge
//! leaves summaries out, since theirs are unknown, and the population baseline never rests
//! on one.

use api::scope::Scope;
use api::service::accounts::account_progress;
use api::service::heroes::hero_records;
use api::service::metrics::performance;
use api::service::overview::overview;
use api::service::recurring::recurring_players;
use api::service::tilt::tilt;
use api::service::trends::trends;
use rusqlite::params;
use serde_json::{Value, json};
use stats::trends::TRENDS_WINDOW_DEFAULT;

use crate::habits::{add_hero, own_account};
use crate::http::Server;
use crate::scope_world::entry;
use crate::world::{self, World};

const ME: i64 = 1;
/// A player from the population, never the owner.
const POP: i64 = 2;
const WRAITH: i64 = 7;
const ABRAMS: i64 = 8;
const WHEN: &str = "2026-06-15T12:00:00+00:00";

fn owner_world() -> World {
    let world = World::empty();
    add_hero(&world, WRAITH, "Wraith");
    add_hero(&world, ABRAMS, "Abrams");
    own_account(&world, ME);
    world
}

/// A 10-minute game on Wraith, known only from the match history: damage, era and badge
/// are unknown.
struct HistorySummary {
    account: i64,
    match_id: i64,
    won: Option<bool>,
    net_worth: i64,
    duration_s: Option<i64>,
}

const SUMMARY: HistorySummary =
    HistorySummary { account: ME, match_id: 1000, won: Some(true), net_worth: 3000, duration_s: Some(600) };

fn add_summary(world: &World, summary: HistorySummary) {
    world.exec(
        "INSERT INTO account_match_summaries(account_id, match_id, hero_id, start_time, game_mode, won, kills, deaths,
                                             assists, net_worth, last_hits, denies, duration_s, fetched_at)
         VALUES (?, ?, ?, ?, '1', ?, 5, 3, 7, ?, 40, 2, ?, ?)",
        params![
            summary.account,
            summary.match_id,
            WRAITH,
            WHEN,
            summary.won,
            summary.net_worth,
            summary.duration_s,
            WHEN
        ],
    );
}

/// Matches 1000 to 1005, the first four won.
fn add_six_summaries(world: &World) {
    for i in 0..6 {
        add_summary(world, HistorySummary { match_id: 1000 + i, won: Some(i < 4), ..SUMMARY });
    }
}

struct FullPlayer {
    account: i64,
    hero: i64,
    team: i64,
    won: bool,
    net_worth: i64,
    damage_taken: i64,
}

const MY_SIDE: FullPlayer =
    FullPlayer { account: ME, hero: WRAITH, team: 0, won: true, net_worth: 3000, damage_taken: 40_000 };

/// The full metadata of a 10-minute match at badge 50, its players in slots 1, 2, ...
fn add_full(world: &World, match_id: i64, era_id: Option<i64>, players: &[FullPlayer]) {
    world.exec(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team, era_id, average_badge_team0,
                             average_badge_team1, raw_json, ingested_at)
         VALUES (?, ?, 600, '1', 0, ?, 50, 50, '{}', ?)",
        params![match_id, WHEN, era_id, WHEN],
    );
    for (slot, p) in (1..).zip(players) {
        world.exec(
            "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, kills, deaths, assists,
                                       net_worth, last_hits, denies, player_damage, obj_damage, healing,
                                       player_damage_taken, won)
             VALUES (?, ?, ?, ?, ?, 5, 3, 7, ?, 40, 2, 1000, 500, 0, ?, ?)",
            params![match_id, slot, p.account, p.hero, p.team, p.net_worth, p.damage_taken, p.won],
        );
    }
}

// ── What the screens answer ──────────────────────────────────────────────────

fn heroes(world: &World, scope: &Scope) -> Value {
    world::json(hero_records(&world.ctx(), scope).unwrap())
}

fn first_hero(world: &World) -> Value {
    heroes(world, &Scope::default())["heroes"][0].clone()
}

fn performance_body(world: &World) -> Value {
    world::json(performance(&world.ctx(), &Scope::default()).unwrap())
}

/// The row over all heroes.
fn overall(body: &Value) -> &Value {
    entry(&body["rows"], "scope", "overall")
}

fn metric<'a>(body: &'a Value, key: &str) -> &'a Value {
    entry(&overall(body)["metrics"], "key", key)
}

fn tilt_games(world: &World) -> i64 {
    tilt(&world.ctx(), &Scope::default()).unwrap().overall.games
}

fn progress(world: &World) -> Value {
    world::json(account_progress(&world.ctx(), ME).unwrap())
}

// ── Scenario 1: only summaries give real numbers, flagged provisional ────────

#[test]
fn summaries_alone_are_shown_as_provisional() {
    let world = owner_world();
    add_six_summaries(&world);
    let (ctx, scope) = (&world.ctx(), &Scope::default());

    let body = performance_body(&world);
    assert_eq!(body["provisional"], true);
    assert_eq!(metric(&body, "net_worth_per_min")["mean"], 300.0); // 3000 / 10
    // A summary doesn't know the damage taken, so it is unknown and NEVER 0.
    let damage_taken = metric(&body, "player_damage_taken");
    assert_eq!(json!([damage_taken["mean"], damage_taken["games"]]), json!([null, 0]));

    let records = heroes(&world, scope);
    assert_eq!(records["provisional"], true);
    let wraith = entry(&records["heroes"], "hero_name", "Wraith");
    assert_eq!(json!([wraith["games"], wraith["wins"], wraith["provisional"]]), json!([6, 4, true]));

    assert!(tilt(ctx, scope).unwrap().provisional);
    assert!(trends(ctx, scope, "rolling", "week", TRENDS_WINDOW_DEFAULT, None).unwrap().provisional);
    assert!(overview(ctx, scope, true).unwrap().provisional);
}

// ── Scenario 2: full metadata adds damage, drops the flag, counts no match twice ─

#[test]
fn full_metadata_drops_the_flag_without_counting_twice() {
    let world = owner_world();
    add_six_summaries(&world);
    assert_eq!(first_hero(&world)["games"], 6);

    for i in 0..6 {
        add_full(&world, 1000 + i, None, &[FullPlayer { won: i < 4, ..MY_SIDE }]);
    }
    let body = performance_body(&world);
    assert_eq!(body["provisional"], false);
    assert_eq!(metric(&body, "player_damage_taken")["mean"], 40_000.0);
    assert_eq!(overall(&body)["games"], 6); // not 12
    let hero = first_hero(&world);
    assert_eq!(json!([hero["games"], hero["provisional"]]), json!([6, false]));
}

// ── Scenario 3: a narrowed scope leaves summaries out ────────────────────────

/// A summary has no era and no badge, so neither filter can include it.
#[test]
fn an_era_or_a_narrower_badge_range_leaves_summaries_out() {
    let world = owner_world();
    add_summary(&world, SUMMARY);
    add_full(&world, 2000, Some(5), &[MY_SIDE]);
    assert_eq!(first_hero(&world)["games"], 2);
    for scope in [
        Scope { era_ids: Some(vec![5]), ..Scope::default() },
        Scope { badge_min: 30, badge_max: 59, ..Scope::default() },
    ] {
        let records = heroes(&world, &scope);
        let hero = &records["heroes"][0];
        assert_eq!(
            json!([hero["games"], hero["provisional"], records["provisional"]]),
            json!([1, false, false]),
            "{scope:?}"
        );
    }
}

// ── Scenario 4: an unknown result never scores, an unknown duration still counts kills ─

#[test]
fn a_summary_with_an_unknown_result_never_feeds_a_win_rate() {
    let world = owner_world();
    add_summary(&world, HistorySummary { won: None, ..SUMMARY });
    add_summary(&world, HistorySummary { match_id: 1001, won: Some(false), ..SUMMARY });
    let hero = first_hero(&world);
    assert_eq!(json!([hero["games"], hero["wins"]]), json!([1, 0]));
    assert_eq!(tilt_games(&world), 1);
}

#[test]
fn a_summary_with_an_unknown_duration_counts_kills_but_no_rate_per_minute() {
    let world = owner_world();
    add_summary(&world, HistorySummary { duration_s: None, ..SUMMARY });
    let body = performance_body(&world);
    assert_eq!(metric(&body, "kills")["mean"], 5.0);
    assert_eq!(metric(&body, "net_worth_per_min")["mean"], Value::Null);
}

// ── Scenarios 5 and 6: what stays on full metadata ───────────────────────────

/// POP has one real Wraith game (2000 / 10 = 200) and a summary that must not count.
#[test]
fn the_population_baseline_ignores_summaries() {
    let world = owner_world();
    let pop = FullPlayer { account: POP, team: 1, won: false, net_worth: 2000, damage_taken: 60_000, ..MY_SIDE };
    add_full(&world, 1000, None, &[MY_SIDE, pop]);
    add_summary(&world, HistorySummary { account: POP, match_id: 5000, net_worth: 9999, ..SUMMARY });
    let body = performance_body(&world);
    let net_worth = metric(&body, "net_worth_per_min");
    assert_eq!(json!([net_worth["baseline_mean"], net_worth["baseline_games"]]), json!([200.0, 1]));
}

/// A summary doesn't know the co-players, so counting it only in my own win rate would
/// compare two different sets of matches.
#[test]
fn the_recurring_players_baseline_ignores_summaries() {
    let world = owner_world();
    let mate = FullPlayer { account: POP, hero: ABRAMS, net_worth: 2500, damage_taken: 30_000, ..MY_SIDE };
    add_full(&world, 1000, None, &[MY_SIDE, mate]);
    add_summary(&world, HistorySummary { match_id: 5000, won: Some(false), ..SUMMARY });
    let recurring = recurring_players(&world.ctx(), &Scope::default(), None, Some(1)).unwrap();
    assert_eq!(recurring.overall.games, 1);
    assert_eq!(tilt_games(&world), 2); // tilt does count it
}

// ── Import progress ──────────────────────────────────────────────────────────

#[test]
fn progress_follows_the_queue() {
    let world = owner_world();
    for match_id in 1000..1003 {
        add_summary(&world, HistorySummary { match_id, ..SUMMARY });
        world.exec(
            "INSERT INTO fetch_queue(match_id, discovered_at, status, priority, discovered_for_account)
             VALUES (?, ?, 'pending', 1, ?)",
            params![match_id, WHEN, ME],
        );
    }
    let set_status = |match_id: i64, status: &str| {
        world.exec("UPDATE fetch_queue SET status = ? WHERE match_id = ?", params![status, match_id]);
    };
    let expected = |analyzed: i64, prioritized_pending: i64, unavailable: i64| {
        json!({
            "account_id": ME, "known": 3, "analyzed": analyzed, "prioritized_pending": prioritized_pending,
            "backfill_pending": 0, "deferred": 0, "unavailable": unavailable,
        })
    };
    assert_eq!(progress(&world), expected(0, 3, 0));

    add_full(&world, 1000, None, &[MY_SIDE]);
    set_status(1000, "fetched");
    assert_eq!(progress(&world), expected(1, 2, 0));

    // The API couldn't serve this one; the page then hints at the ingest tool.
    set_status(1001, "unavailable");
    assert_eq!(progress(&world), expected(1, 1, 1));
}

#[test]
fn both_endpoints_are_served() {
    let world = owner_world();
    add_summary(&world, SUMMARY);
    let server = Server::new(world);
    let records = server.client().get("/api/hero-records").ok();
    assert_eq!(json!([records["provisional"], records["heroes"].as_array().unwrap().len()]), json!([true, 1]));
    let progress = server.client().get(&format!("/api/accounts/{ME}/progress")).ok();
    assert_eq!(json!([progress["known"], progress["analyzed"]]), json!([1, 0]));
}

#[test]
fn an_account_without_matches_has_empty_records_and_zero_progress() {
    let world = owner_world();
    assert_eq!(heroes(&world, &Scope::default()), json!({ "provisional": false, "heroes": [] }));
    assert_eq!(
        progress(&world),
        json!({
            "account_id": ME, "known": 0, "analyzed": 0, "prioritized_pending": 0, "backfill_pending": 0,
            "deferred": 0, "unavailable": 0,
        })
    );
}

#[test]
fn one_game_on_a_hero_gets_no_verdict() {
    let world = owner_world();
    add_summary(&world, SUMMARY);
    assert_eq!(first_hero(&world)["verdict"], "not_enough_data");
}
