//! Death patterns: who kills the player (raw counts, no verdict) and when in the game
//! (against a live population baseline). The binning is tested in the stats crate.

use api::scope::Scope;
use api::service::deaths::{DamageSource, DeathBin, DeathPatterns, Killer, death_patterns};
use rusqlite::params;
use serde_json::json as j;
use stats::Verdict;

use crate::habits::{WHEN, own_account};
use crate::world::{World, json, one_of_many, set_eras};

const SELF: i64 = 100;
const H_SELF: i64 = 1;
const E1: i64 = 2;
/// Played by an anonymized opponent (account 0).
const E2: i64 = 3;
/// Faced, but never fatal.
const E3: i64 = 4;

fn world_with_heroes() -> World {
    let world = World::empty();
    for (id, name) in [(H_SELF, "Wraith"), (E1, "Bebop"), (E2, "Lash"), (E3, "Haze")] {
        world.exec(
            "INSERT INTO heroes(hero_id, name, image_url, fetched_at) VALUES (?, ?, ?, ?)",
            params![id, name, image(id), WHEN],
        );
    }
    world
}

fn image(hero: i64) -> String {
    format!("http://img/{hero}.png")
}

fn add_match(world: &World, id: i64, era: Option<i64>) {
    world.exec(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team, era_id,
                             average_badge_team0, average_badge_team1, raw_json, ingested_at)
         VALUES (?, ?, 1800, '1', 0, ?, 50, 50, '{}', ?)",
        params![id, WHEN, era, WHEN],
    );
}

fn add_player(world: &World, id: i64, slot: i64, account: i64, hero: i64) {
    let team = i64::from(slot != 1);
    world.exec(
        "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, lane, won)
         VALUES (?, ?, ?, ?, ?, 1, ?)",
        [id, slot, account, hero, team, 1 - team],
    );
}

fn add_kill(world: &World, id: i64, killer: Option<i64>, victim: i64, at: Option<i64>) {
    world.exec(
        "INSERT INTO kill_events(match_id, game_time_s, victim_slot, killer_slot) VALUES (?, ?, ?, ?)",
        params![id, at, victim, killer],
    );
}

fn add_damage(world: &World, id: i64, victim: i64, source: Option<i64>, damage: i64) {
    world.exec(
        "INSERT INTO damage_taken_sources(match_id, victim_slot, source_slot, damage_taken) VALUES (?, ?, ?, ?)",
        params![id, victim, source, damage],
    );
}

fn patterns(world: &World, era: Option<i64>) -> DeathPatterns {
    let scope = Scope { account_id: Some(SELF), era_ids: era.map(|era| vec![era]), ..Scope::default() };
    death_patterns(&world.ctx(), &scope).unwrap()
}

// ── By enemy hero ────────────────────────────────────────────────────────────

/// Match 1 has E1, the anonymized E2 and E3; match 2 has E1 and E3. I am slot 1.
fn by_hero_world() -> World {
    let world = world_with_heroes();
    add_match(&world, 1, None);
    for (slot, account, hero) in [(1, SELF, H_SELF), (2, 200, E1), (3, 0, E2), (4, 201, E3)] {
        add_player(&world, 1, slot, account, hero);
    }
    add_kill(&world, 1, Some(2), 1, Some(120));
    add_kill(&world, 1, Some(2), 1, Some(650));
    add_kill(&world, 1, Some(2), 1, None); // untimed: only the hero ranking has it
    add_kill(&world, 1, Some(3), 1, Some(130));
    add_kill(&world, 1, None, 1, Some(200)); // a tower: no hero to blame
    add_kill(&world, 1, Some(1), 2, Some(300)); // my own kill
    add_damage(&world, 1, 1, Some(2), 1000);
    add_damage(&world, 1, 1, Some(3), 500);
    add_damage(&world, 1, 1, None, 9999); // the environment
    add_damage(&world, 1, 2, Some(1), 700); // my own damage

    add_match(&world, 2, None);
    for (slot, account, hero) in [(1, SELF, H_SELF), (2, 200, E1), (4, 201, E3)] {
        add_player(&world, 2, slot, account, hero);
    }
    add_kill(&world, 2, Some(2), 1, Some(300));
    add_damage(&world, 2, 1, Some(2), 2000);
    world
}

fn killer(id: i64, name: &str, deaths: i64, games_faced: i64) -> Killer {
    Killer {
        enemy_hero_id: id,
        enemy_hero_name: name.into(),
        enemy_hero_image_url: Some(image(id)),
        deaths,
        games_faced,
    }
}

#[test]
fn killers_are_counted_by_the_hero_they_played_worst_first() {
    // Bebop's untimed kill counts, the anonymous Lash is still Lash, Haze stays listed at
    // 0, and the tower kill is on nobody's account.
    let expected = [killer(E1, "Bebop", 4, 2), killer(E2, "Lash", 1, 1), killer(E3, "Haze", 0, 2)];
    assert_eq!(patterns(&by_hero_world(), None).by_enemy_hero, expected);
}

#[test]
fn damage_is_averaged_over_the_games_faced_hardest_hitter_first() {
    // Neither the environment's 9999 nor the 700 I dealt belongs to an enemy facing me.
    let source = |id, name: &str, total_damage, games_faced, avg_per_game| DamageSource {
        enemy_hero_id: id,
        enemy_hero_name: name.into(),
        enemy_hero_image_url: Some(image(id)),
        total_damage,
        games_faced,
        avg_per_game,
    };
    let expected =
        [source(E1, "Bebop", 3000, 2, 1500.0), source(E2, "Lash", 500, 1, 500.0), source(E3, "Haze", 0, 2, 0.0)];
    assert_eq!(patterns(&by_hero_world(), None).by_damage_source, expected);
}

// ── Timeline ─────────────────────────────────────────────────────────────────

/// Repeats of the era-1 field, to clear the baseline floor with the same death rate.
const POP_COPIES: i64 = 17;

/// Era 1: six matches where I die once in minute 10 and the only opponent once in minute
/// 2, plus one untimed death of mine, plus matches of others on my hero. Era 2: five
/// matches with nobody else in them, where I die in minute 5.
fn timeline_world() -> World {
    let world = world_with_heroes();
    let tx = world.db.conn.unchecked_transaction().unwrap();
    own_account(&world, SELF);
    set_eras(&world.db, &[("E1", "2026-01-01T00:00:00+00:00"), ("E2", "2026-04-01T00:00:00+00:00")]).unwrap();
    for id in 10..16 {
        add_match(&world, id, Some(1));
        add_player(&world, id, 1, SELF, H_SELF);
        add_player(&world, id, 2, 200, E1);
        add_kill(&world, id, Some(2), 1, Some(610));
        add_kill(&world, id, Some(1), 2, Some(130));
    }
    add_kill(&world, 10, Some(2), 1, None);
    for i in 0..6 * (POP_COPIES - 1) {
        add_match(&world, 1000 + i, Some(1));
        add_player(&world, 1000 + i, 2, one_of_many(200, i), H_SELF);
        add_kill(&world, 1000 + i, None, 2, Some(130));
    }
    for id in 20..25 {
        add_match(&world, id, Some(2));
        add_player(&world, id, 1, SELF, H_SELF);
        add_kill(&world, id, None, 1, Some(320));
    }
    tx.commit().unwrap();
    world
}

fn bin(result: &DeathPatterns, minute: i64) -> &DeathBin {
    result.timeline.iter().find(|bin| bin.minute == minute).unwrap()
}

#[test]
fn dying_less_than_the_field_is_a_strength() {
    let world = timeline_world();
    add_kill(&world, 10, Some(2), 1, Some(130));
    let result = patterns(&world, Some(1));
    assert_eq!(result.games, 6);
    let minute2 = bin(&result, 2);
    assert_eq!((minute2.deaths, minute2.fields.mean, minute2.fields.baseline_mean), (1, Some(0.17), Some(1.0)));
    assert_eq!(minute2.fields.verdict, Verdict::ClearStrength);
}

#[test]
fn dying_more_than_the_field_is_a_weakness() {
    let world = timeline_world();
    add_kill(&world, 10, Some(2), 1, Some(650));
    let result = patterns(&world, Some(1));
    let minute10 = bin(&result, 10);
    assert_eq!((minute10.deaths, minute10.fields.mean, minute10.fields.baseline_mean), (7, Some(1.17), Some(0.0)));
    assert_eq!(minute10.fields.verdict, Verdict::ClearWeakness);
}

/// Six games that each had one death don't say how much they vary.
#[test]
fn a_minute_where_every_game_was_alike_has_no_verdict() {
    let result = patterns(&timeline_world(), Some(1));
    let fields = &bin(&result, 10).fields;
    assert_eq!((fields.mean, fields.ci_low, fields.ci_high), (Some(1.0), None, None));
    assert_eq!(fields.verdict, Verdict::NotEnoughData);
}

/// Six games without a death rule out more than 3.69 / 6 = 0.61 of them per game, and the
/// field has 1.
#[test]
fn a_minute_without_a_single_death_is_evidence() {
    let result = patterns(&timeline_world(), Some(1));
    let fields = &bin(&result, 2).fields;
    assert_eq!((fields.mean, fields.ci_low, fields.ci_high), (Some(0.0), Some(0.0), Some(0.61)));
    assert_eq!((fields.baseline_mean, fields.verdict), (Some(1.0), Verdict::ClearStrength));
}

#[test]
fn an_untimed_death_is_only_in_the_hero_ranking() {
    let result = patterns(&timeline_world(), Some(1));
    assert_eq!(result.total_deaths, 6);
    assert_eq!(result.by_enemy_hero[0], killer(E1, "Bebop", 7, 6));
}

#[test]
fn a_timeline_without_a_population_has_no_verdict() {
    let result = patterns(&timeline_world(), Some(2));
    assert_eq!(result.games, 5);
    let minute5 = bin(&result, 5);
    assert_eq!((minute5.deaths, minute5.fields.baseline_mean), (5, None));
    assert_eq!(minute5.fields.verdict, Verdict::NotEnoughData);
}

#[test]
fn an_account_without_games_gets_an_empty_response() {
    let world = world_with_heroes();
    own_account(&world, SELF);
    let empty = j!({"by_enemy_hero": [], "by_damage_source": [], "timeline": [], "total_deaths": 0, "games": 0,
                    "timeline_left_out_games": 0});
    assert_eq!(json(patterns(&world, None)), empty);
}
