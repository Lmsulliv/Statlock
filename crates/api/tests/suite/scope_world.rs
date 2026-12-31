//! A world for testing one scope setting on every screen at once. Each match gets a row in
//! every table a screen reads, so it counts exactly once everywhere.

use api::scope::Scope;
use api::service::heroes::{hero_records, played_heroes};
use api::service::improvement::improvement_with_summary;
use api::service::items::items;
use api::service::matchups::matchups;
use api::service::metrics::{laning, performance};
use api::service::recurring::recurring_players;
use api::service::scoping::{scope_comparison, scope_window};
use api::service::tilt::tilt;
use api::service::trends::trends;
use api::service::{deaths::death_patterns, skill_order::hero_skill_order};
use chrono::{TimeZone, Utc};
use rusqlite::params;
use serde_json::Value;
use stats::trends::TRENDS_WINDOW_DEFAULT;

use crate::habits::{add_hero, own_account};
use crate::world::{World, json, one_of_many};

pub const ME: i64 = 1;
/// The opponent in every match.
pub const ENEMY: i64 = 900;
/// Someone else who plays my hero: the population I am compared with.
pub const FIELD: i64 = 901;
pub const MY_HERO: i64 = 7;
pub const ENEMY_HERO: i64 = 9;
pub const ITEM: i64 = 100;
pub const NOW: &str = "2026-12-23T15:00:00+00:00";

/// My account, two heroes, an item and an empty baseline snapshot; no matches yet.
pub fn scope_world() -> World {
    let mut world = World::empty();
    world.now = Utc.with_ymd_and_hms(2026, 12, 23, 15, 0, 0).unwrap();
    add_hero(&world, MY_HERO, "Wraith");
    add_hero(&world, ENEMY_HERO, "Lash");
    own_account(&world, ME);
    world.exec("INSERT INTO items(item_id, name, fetched_at) VALUES (?, 'Item', ?)", params![ITEM, NOW]);
    world.exec("INSERT INTO baseline_snapshots(snapshot_id, fetched_at) VALUES (1, ?)", [NOW]);
    world
}

/// One match of `account` on my hero against ENEMY.
#[derive(Clone, Copy)]
pub struct Game<'a> {
    pub start: &'a str,
    pub account: i64,
    pub won: bool,
    pub mode: &'a str,
    pub kills: i64,
    pub badge: i64,
    pub era: Option<i64>,
    /// At nine minutes.
    pub lane_worth: i64,
}

pub fn next_match_id(world: &World) -> i64 {
    world.db.count(
        "SELECT 1 + MAX(999, (SELECT COALESCE(MAX(match_id), 0) FROM matches),
                             (SELECT COALESCE(MAX(match_id), 0) FROM account_match_summaries))",
    )
}

pub fn play(world: &World, game: Game<'_>) -> i64 {
    let id = next_match_id(world);
    let player = if game.account == FIELD { one_of_many(FIELD, id) } else { game.account };
    let transaction = world.db.unchecked_transaction().unwrap();
    world.exec(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team, era_id,
                             average_badge_team0, average_badge_team1, raw_json, ingested_at)
         VALUES (?, ?, 1800, ?, ?, ?, ?, ?, '{}', ?)",
        params![id, game.start, game.mode, i64::from(!game.won), game.era, game.badge, game.badge, game.start],
    );
    for (slot, account, hero, won) in [(1, player, MY_HERO, game.won), (2, ENEMY, ENEMY_HERO, !game.won)] {
        world.exec(
            "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, lane, kills, deaths,
                                       net_worth, won)
             VALUES (?, ?, ?, ?, ?, 1, ?, 2, 9000, ?)",
            params![id, slot, account, hero, slot - 1, game.kills, won],
        );
        world.exec(
            "INSERT INTO laning_stats(match_id, player_slot, net_worth, last_hits, denies, sampled_at_s)
             VALUES (?, ?, ?, 30, 3, 540)",
            params![id, slot, game.lane_worth],
        );
    }
    world.exec(
        "INSERT INTO match_item_purchases(match_id, player_slot, account_id, item_id, purchase_time_s)
         VALUES (?, 1, ?, ?, 600)",
        params![id, player, ITEM],
    );
    world.exec("INSERT INTO kill_events(match_id, game_time_s, victim_slot, killer_slot) VALUES (?, 90, 1, 2)", [id]);
    transaction.commit().unwrap();
    id
}

/// What a screen's endpoint answers, by the last part of its path. `trends-by-month` is
/// `trends` in calendar months.
pub fn screen(world: &World, name: &str, scope: &Scope) -> Value {
    let ctx = &world.ctx();
    match name {
        "matchups" => json(matchups(ctx, scope, None).unwrap()),
        "items" => json(items(ctx, scope, MY_HERO).unwrap()),
        "hero-skill-order" => json(hero_skill_order(ctx, scope, MY_HERO).unwrap()),
        "heroes" => json(played_heroes(ctx, scope).unwrap()),
        "hero-records" => json(hero_records(ctx, scope).unwrap()),
        "performance" => json(performance(ctx, scope).unwrap()),
        "laning" => json(laning(ctx, scope).unwrap()),
        "trends" => json(trends(ctx, scope, "rolling", "week", TRENDS_WINDOW_DEFAULT, None).unwrap()),
        "trends-by-month" => json(trends(ctx, scope, "calendar", "month", TRENDS_WINDOW_DEFAULT, None).unwrap()),
        "death-patterns" => json(death_patterns(ctx, scope).unwrap()),
        "tilt" => json(tilt(ctx, scope).unwrap()),
        "recurring-players" => json(recurring_players(ctx, scope, None, Some(1)).unwrap()),
        "improvement" => json(improvement_with_summary(ctx, scope, None).unwrap()),
        "scope-window" => json(scope_window(ctx, scope).unwrap()),
        "scope-comparison" => json(scope_comparison(ctx, scope).unwrap()),
        _ => panic!("no screen named {name}"),
    }
}

/// The entry of a list whose `key` is `value`.
pub fn entry<'a>(list: &'a Value, key: &str, value: &str) -> &'a Value {
    let mut entries = list.as_array().expect("a list").iter();
    entries.find(|entry| entry[key] == value).unwrap_or_else(|| panic!("no {key} {value} in {list}"))
}

/// Everything the improvement digest lists.
pub fn digest_entries(improvement: &Value) -> Vec<&Value> {
    ["confirmed_weaknesses", "confirmed_strengths", "watch_list"]
        .iter()
        .flat_map(|list| improvement[list].as_array().expect("a list"))
        .collect()
}
