//! Habit entries in the improvement digest (presentation-spec acceptance scenarios 45-49).
//!
//! `SmallWorld` is shared with the summary and across-heroes tests. Each test seeds only
//! the metrics it is about: every other column stays NULL, so it has no baseline and
//! can't add an entry of its own. The field plays constant values, because only its mean
//! and its size matter to a verdict.

use std::cell::Cell;

use api::scope::{CompareTo, Scope};
use api::service::improvement::{DigestLists, HabitEntry, Improvement, Report, improvement, improvement_with_summary};
use api::service::items::items;
use api::service::matchups::matchups;
use api::service::metrics::{MetricsRow, laning, performance};
use rusqlite::params;
use serde_json::json as j;
use stats::{BASELINE_FLOOR, VERDICT_FLOOR, Verdict};

use crate::world::{World, add_hero_totals, json, one_of_many};

pub const ME: i64 = 1;
pub const FIELD: i64 = 2;
const ENEMY: i64 = 3;
pub const HAZE: i64 = 7;
pub const IVY: i64 = 8;
pub const ENEMY_HERO: i64 = 9;
const ITEM: i64 = 100;
pub const WHEN: &str = "2026-06-15T12:00:00+00:00";

/// Means 1.5 and 9.5, clearly on either side of 5.
pub const LOW: [i64; 6] = [1, 2, 1, 2, 1, 2];
pub const HIGH: [i64; 6] = [9, 10, 9, 10, 9, 10];
/// Mean 3.83: only the 70% interval excludes 5.
pub const LEANING_LOW: [i64; 6] = [4, 2, 5, 3, 6, 3];

/// These games five times over: 30 is what a habit needs to be confirmed.
pub fn often(values: &[i64; 6]) -> Vec<i64> {
    values.repeat(5)
}

pub fn add_hero(world: &World, id: i64, name: &str) {
    world.exec("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, ?, ?)", params![id, name, WHEN]);
}

/// Track an account and make it the default user's own.
pub fn own_account(world: &World, id: i64) {
    world.exec("INSERT INTO tracked_accounts(account_id, is_self, added_at) VALUES (?, 1, ?)", params![id, WHEN]);
    world.exec(
        "INSERT INTO user_accounts(user_id, account_id, is_self, added_at) VALUES (1, ?, 1, ?)",
        params![id, WHEN],
    );
}

pub struct SmallWorld {
    pub world: World,
    next_id: Cell<i64>,
}

impl SmallWorld {
    pub fn new() -> Self {
        let world = World::empty();
        for (id, name) in [(HAZE, "Haze"), (IVY, "Ivy"), (ENEMY_HERO, "Lash")] {
            add_hero(&world, id, name);
        }
        own_account(&world, ME);
        SmallWorld { world, next_id: Cell::new(1000) }
    }

    pub fn exec(&self, sql: &str, params: impl rusqlite::Params) {
        self.world.exec(sql, params);
    }

    /// Run many inserts as one transaction, which is much faster.
    pub fn batch(&self, insert: impl FnOnce()) {
        let tx = self.world.db.conn.unchecked_transaction().unwrap();
        insert();
        tx.commit().unwrap();
    }

    /// One match; returns its id. Each of `stats` is a match_players column, or `won`, or
    /// `lane_<column>` for one of laning_stats.
    pub fn game(&self, hero: i64, account: i64, stats: &[(&str, i64)]) -> i64 {
        let id = self.next_id.replace(self.next_id.get() + 1);
        let won = stats.iter().any(|(name, value)| *name == "won" && *value == 1);
        self.exec(
            "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team,
                                 average_badge_team0, average_badge_team1, raw_json, ingested_at)
             VALUES (?, ?, 600, '1', ?, 50, 50, '{}', ?)",
            params![id, WHEN, i64::from(!won), WHEN],
        );
        for (slot, account, hero, team, won) in [(1, account, hero, 0, won), (2, ENEMY, ENEMY_HERO, 1, !won)] {
            self.exec(
                "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, won)
                 VALUES (?, ?, ?, ?, ?, ?)",
                params![id, slot, one_of_many(account, id), hero, team, won],
            );
        }
        for (name, value) in stats.iter().filter(|(name, _)| *name != "won") {
            if let Some(column) = name.strip_prefix("lane_") {
                self.exec(
                    "INSERT OR IGNORE INTO laning_stats(match_id, player_slot, sampled_at_s) VALUES (?, 1, 540)",
                    [id],
                );
                self.exec(
                    &format!("UPDATE laning_stats SET {column} = ? WHERE match_id = ? AND player_slot = 1"),
                    [*value, id],
                );
            } else {
                self.exec(
                    &format!("UPDATE match_players SET {name} = ? WHERE match_id = ? AND player_slot = 1"),
                    [*value, id],
                );
            }
        }
        id
    }

    /// As many games of the field as a healthy baseline needs, all alike.
    pub fn field(&self, hero: i64, stats: &[(&str, i64)]) {
        self.field_games(hero, BASELINE_FLOOR, stats);
    }

    pub fn field_games(&self, hero: i64, games: i64, stats: &[(&str, i64)]) {
        self.batch(|| {
            for _ in 0..games {
                self.game(hero, FIELD, stats);
            }
        });
    }

    /// One game of mine per position: `mine(HAZE, &[("deaths", &[1, 2])])` plays two.
    pub fn mine(&self, hero: i64, series: &[(&str, &[i64])]) {
        let games = series[0].1.len();
        assert!(series.iter().all(|(_, values)| values.len() == games));
        self.batch(|| {
            for i in 0..games {
                let stats: Vec<(&str, i64)> = series.iter().map(|(name, values)| (*name, values[i])).collect();
                self.game(hero, ME, &stats);
            }
        });
    }

    /// A game known only from match history.
    pub fn summary_game(&self, match_id: i64, hero: i64, deaths: Option<i64>, net_worth: Option<i64>, duration: i64) {
        self.exec(
            "INSERT INTO account_match_summaries(account_id, match_id, hero_id, start_time, game_mode, won,
                                                 deaths, net_worth, duration_s, fetched_at)
             VALUES (?, ?, ?, ?, '1', 0, ?, ?, ?, ?)",
            params![ME, match_id, hero, WHEN, deaths, net_worth, duration, WHEN],
        );
    }

    pub fn forget_accounts(&self) {
        self.exec("DELETE FROM user_accounts", []);
        self.exec("DELETE FROM tracked_accounts", []);
    }

    pub fn digest(&self) -> Improvement {
        self.digest_for(&Scope::default(), None)
    }

    pub fn digest_for(&self, scope: &Scope, hero_id: Option<i64>) -> Improvement {
        improvement_with_summary(&self.world.ctx(), scope, hero_id).unwrap()
    }

    fn habits(&self) -> Vec<(i64, Shown)> {
        self.habits_for(&Scope::default(), None)
    }

    /// The digest's habit groups in order, each reduced to its entries' names.
    fn habits_for(&self, scope: &Scope, hero_id: Option<i64>) -> Vec<(i64, Shown)> {
        let groups = self.digest_for(scope, hero_id).digest.habits;
        groups.iter().map(|group| (group.hero.hero_id.unwrap(), shown(&group.lists))).collect()
    }
}

pub fn above_me() -> Scope {
    Scope { compare_to: Some(CompareTo::BracketAbove), ..Scope::default() }
}

fn min_games(min_games: i64) -> Scope {
    Scope { min_games, ..Scope::default() }
}

type Names = Vec<(Report, &'static str)>;

/// The entries of the three lists.
#[derive(Debug, Default, PartialEq)]
struct Shown {
    weaknesses: Names,
    strengths: Names,
    watch: Names,
}

fn shown(lists: &DigestLists<HabitEntry>) -> Shown {
    let names = |entries: &[HabitEntry]| entries.iter().map(|e| (e.report, e.metric.key)).collect();
    Shown {
        weaknesses: names(&lists.confirmed_weaknesses),
        strengths: names(&lists.confirmed_strengths),
        watch: names(&lists.watch_list),
    }
}

fn weakness(key: &'static str) -> Shown {
    Shown { weaknesses: vec![(Report::Performance, key)], ..Shown::default() }
}

fn strength(key: &'static str) -> Shown {
    Shown { strengths: vec![(Report::Performance, key)], ..Shown::default() }
}

// ── Scenario 45: a confirmed habit weakness ──────────────────────────────────

#[test]
fn a_confirmed_weakness_carries_its_own_screens_numbers() {
    let w = SmallWorld::new();
    w.field(HAZE, &[("assists", 5), ("lane_denies", 5)]);
    w.mine(HAZE, &[("assists", &often(&LOW)), ("lane_denies", &often(&LOW))]);

    let habits = w.digest().digest.habits;
    let [group] = &habits[..] else { panic!("one group, got {habits:?}") };
    assert_eq!((group.hero.hero_id, group.hero.hero_name.as_deref()), (Some(HAZE), Some("Haze")));
    assert!(!group.provisional);
    let mut names = shown(&group.lists);
    names.weaknesses.sort_by_key(|(_, key)| *key);
    let expected = vec![(Report::Performance, "assists"), (Report::Laning, "denies")];
    assert_eq!(names, Shown { weaknesses: expected, ..Shown::default() });

    let ctx = w.world.ctx();
    let performance = performance(&ctx, &Scope::default()).unwrap().rows;
    let laning = laning(&ctx, &Scope::default()).unwrap();
    for entry in &group.lists.confirmed_weaknesses {
        let rows: &[MetricsRow] = if entry.report == Report::Laning { &laning } else { &performance };
        let hero_row = rows.iter().find(|row| row.hero.hero_id == Some(HAZE)).unwrap();
        let metric = hero_row.metrics.iter().find(|m| m.key == entry.metric.key).unwrap();
        assert_eq!(&entry.metric, metric);

        let body = json(entry);
        for (key, value) in json(metric).as_object().unwrap() {
            assert_eq!(&body[key], value, "{key}");
        }
        assert_eq!((&body["kind"], &body["hero_name"], &body["hero_id"]), (&j!("habit"), &j!("Haze"), &j!(HAZE)));
        assert_eq!(body["verdict"], "clear_weakness");
        assert_eq!((&body["games"], &body["mean"]), (&j!(30), &j!(1.5)));
        assert_eq!((&body["baseline_mean"], &body["baseline_games"]), (&j!(5.0), &j!(BASELINE_FLOOR)));
        let (low, high) = (metric.fields.ci_low.unwrap(), metric.fields.ci_high.unwrap());
        assert!(low < 1.5 && 1.5 < high && high < 5.0);
    }
}

// ── Scenario 46: lower is better ─────────────────────────────────────────────

#[test]
fn few_deaths_are_a_strength() {
    let w = SmallWorld::new();
    w.field(HAZE, &[("deaths", 5)]);
    w.mine(HAZE, &[("deaths", &often(&LOW))]);
    assert_eq!(w.habits(), [(HAZE, strength("deaths"))]);
    let entry = &w.digest().digest.habits[0].lists.confirmed_strengths[0];
    assert_eq!(entry.metric.fields.verdict, Verdict::ClearStrength);
}

#[test]
fn many_deaths_are_a_weakness() {
    let w = SmallWorld::new();
    w.field(HAZE, &[("deaths", 5)]);
    w.mine(HAZE, &[("deaths", &often(&HIGH))]);
    assert_eq!(w.habits(), [(HAZE, weakness("deaths"))]);
}

// ── Scenario 47: thin samples land in the watch list or nowhere ──────────────

#[test]
fn a_leaning_habit_is_only_in_the_watch_list() {
    let w = SmallWorld::new();
    w.field(HAZE, &[("assists", 5)]);
    w.mine(HAZE, &[("assists", &LEANING_LOW)]);
    let watched = Shown { watch: vec![(Report::Performance, "assists")], ..Shown::default() };
    assert_eq!(w.habits(), [(HAZE, watched)]);
    let entry = &w.digest().digest.habits[0].lists.watch_list[0];
    assert_eq!(entry.metric.fields.verdict, Verdict::LeaningWeakness);
    assert!(entry.metric.fields.priority.unwrap() <= 0.0);
}

/// 1.5 against 5 is clear on the hero's own screen at any size, but a handful of games is
/// too few to confirm it among everything the digest looks at.
#[test]
fn a_clear_habit_on_a_few_games_is_unconfirmed() {
    let w = SmallWorld::new();
    w.field(HAZE, &[("assists", 5)]);
    w.mine(HAZE, &[("assists", &LOW)]);
    let entry = &w.digest().digest.habits[0].lists.watch_list[0];
    assert_eq!((entry.metric.fields.games, entry.metric.fields.verdict), (6, Verdict::LeaningWeakness));
    let rows = performance(&w.world.ctx(), &Scope::default()).unwrap().rows;
    let own_screen = rows[1].metrics.iter().find(|metric| metric.key == "assists").unwrap();
    assert_eq!(own_screen.fields.verdict, Verdict::ClearWeakness);
}

#[test]
fn below_the_verdict_floor_is_nowhere() {
    let w = SmallWorld::new();
    w.field(HAZE, &[("assists", 5)]);
    w.mine(HAZE, &[("assists", &LOW[..VERDICT_FLOOR as usize - 1])]);
    assert_eq!(w.habits_for(&min_games(1), None), []);
}

#[test]
fn below_min_games_is_nowhere() {
    let w = SmallWorld::new();
    w.field(HAZE, &[("assists", 5)]);
    w.mine(HAZE, &[("assists", &often(&LOW))]);
    assert_eq!(w.habits_for(&min_games(30), None), [(HAZE, weakness("assists"))]);
    assert_eq!(w.habits_for(&min_games(31), None), []);
}

#[test]
fn a_thin_baseline_is_nowhere() {
    let w = SmallWorld::new();
    w.field_games(HAZE, BASELINE_FLOOR - 1, &[("assists", 5)]);
    w.mine(HAZE, &[("assists", &often(&LOW))]);
    assert_eq!(w.habits(), []);
    w.field_games(HAZE, 1, &[("assists", 5)]);
    assert_eq!(w.habits(), [(HAZE, weakness("assists"))]);
}

// ── Scenario 48: hero scoping ────────────────────────────────────────────────

#[test]
fn hero_id_returns_only_that_heros_group() {
    let w = SmallWorld::new();
    for hero in [HAZE, IVY] {
        w.field(hero, &[("assists", 5), ("deaths", 5)]);
    }
    w.mine(HAZE, &[("assists", &often(&LOW))]);
    w.mine(IVY, &[("deaths", &often(&LOW))]);

    let scope = Scope::default();
    assert_eq!(w.habits_for(&scope, Some(HAZE)), [(HAZE, weakness("assists"))]);
    assert_eq!(w.habits_for(&scope, Some(IVY)), [(IVY, strength("deaths"))]);
    assert_eq!(w.habits_for(&scope, Some(ENEMY_HERO)), []);
    // Without it: both, and no group for the pooled overall row.
    assert_eq!(w.habits(), [(HAZE, weakness("assists")), (IVY, strength("deaths"))]);
}

#[test]
fn each_hero_is_judged_against_its_own_field() {
    // The same play is weak on Haze and strong on Ivy, whose field assists less.
    let w = SmallWorld::new();
    w.field(HAZE, &[("assists", 9)]);
    w.field(IVY, &[("assists", 0)]);
    for hero in [HAZE, IVY] {
        w.mine(hero, &[("assists", &often(&[4, 5, 4, 5, 4, 5]))]);
    }
    assert_eq!(w.habits(), [(HAZE, weakness("assists")), (IVY, strength("assists"))]);
}

// ── Scenario 49: order, and the other two kinds left alone ───────────────────

#[test]
fn entries_are_ordered_by_priority() {
    let w = SmallWorld::new();
    w.field(HAZE, &[("kills", 5), ("assists", 5), ("player_damage", 9000)]);
    // Player damage has by far the largest raw gap but the smallest one relative to its
    // own spread. Kills never vary, so they earn no verdict and no entry.
    let damage = [2000, 8000, 3000, 7000, 4000, 6000];
    w.mine(HAZE, &[("kills", &[1; 30]), ("assists", &often(&LOW)), ("player_damage", &often(&damage))]);

    let habits = w.digest().digest.habits;
    let weak = &habits[0].lists.confirmed_weaknesses;
    assert_eq!(weak.iter().map(|e| e.metric.key).collect::<Vec<_>>(), ["assists", "player_damage"]);
    let priority: Vec<Option<f64>> = weak.iter().map(|e| e.metric.fields.priority).collect();
    assert!(priority[0] > priority[1] && priority[1] > Some(0.0), "{priority:?}");
}

#[test]
fn heroes_with_a_confirmed_weakness_come_first() {
    // Alphabetical order would put Haze first, but it has only a strength.
    let w = SmallWorld::new();
    for hero in [HAZE, IVY] {
        w.field(hero, &[("assists", 5)]);
    }
    w.mine(HAZE, &[("assists", &often(&HIGH))]);
    w.mine(IVY, &[("assists", &often(&LOW))]);
    assert_eq!(w.habits().iter().map(|(hero, _)| *hero).collect::<Vec<_>>(), [IVY, HAZE]);
}

#[test]
fn matchups_and_items_are_untouched_by_habits() {
    let w = SmallWorld::new();
    w.field(HAZE, &[("assists", 5)]);
    w.exec("INSERT INTO items(item_id, name, fetched_at) VALUES (?, 'Item', ?)", params![ITEM, WHEN]);
    // 20 wins in 60 games, and none in the 40 with the item.
    for (i, assists) in LOW.repeat(10).into_iter().enumerate() {
        let id = w.game(HAZE, ME, &[("assists", assists), ("won", i64::from(i >= 40))]);
        if i >= 40 {
            continue;
        }
        w.exec(
            "INSERT INTO match_item_purchases(match_id, player_slot, account_id, item_id, purchase_time_s)
             VALUES (?, 1, ?, ?, 600)",
            [id, ME, ITEM],
        );
    }
    w.exec("INSERT INTO baseline_snapshots(snapshot_id, fetched_at) VALUES (1, ?)", [WHEN]);
    w.exec(
        "INSERT INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id, era_id, wins, matches, fetched_at)
         VALUES (1, ?, ?, 0, 250, 500, ?)",
        params![HAZE, ENEMY_HERO, WHEN],
    );
    w.exec(
        "INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id, badge_min, badge_max,
                                              wins, matches, avg_purchase_s, fetched_at)
         VALUES (1, ?, ?, 0, 0, 116, 300, 500, 500, ?)",
        params![HAZE, ITEM, WHEN],
    );

    add_hero_totals(&w.world, HAZE, 0, (0, 116), 500, 1000);

    let (ctx, scope) = (w.world.ctx(), Scope::default());
    let (matchups, items) = (matchups(&ctx, &scope, None).unwrap(), items(&ctx, &scope, HAZE).unwrap());
    assert_eq!((matchups.len(), items.len()), (1, 1));
    let digest = improvement(&ctx, &scope, None).unwrap();
    assert!(!digest.habits.is_empty());

    let (mut item, mut matchup) = (json(&items[0]), json(&matchups[0]));
    item.as_object_mut().unwrap().extend([
        ("kind".into(), j!("item")),
        ("subject".into(), j!("Item")),
        ("hero_id".into(), j!(HAZE)),
    ]);
    matchup.as_object_mut().unwrap().extend([("kind".into(), j!("matchup")), ("subject".into(), j!("Lash"))]);
    let body = json(&digest);
    // The item's gap is the larger one, so it comes first.
    assert_eq!(body["confirmed_weaknesses"], j!([item, matchup]));
    assert_eq!((&body["confirmed_strengths"], &body["watch_list"]), (&j!([]), &j!([])));
}

// ── The rest of the scope still applies ──────────────────────────────────────

#[test]
fn unanalyzed_matches_flag_only_the_groups_that_use_them() {
    let w = SmallWorld::new();
    for hero in [HAZE, IVY] {
        w.field(hero, &[("assists", 5), ("lane_denies", 5)]);
    }
    w.mine(HAZE, &[("assists", &LOW)]);
    w.mine(IVY, &[("lane_denies", &LOW)]);
    w.summary_game(1, HAZE, None, None, 600);
    w.summary_game(2, IVY, None, None, 600);

    // Ivy's only habit comes from Laning, which never reads summaries.
    let groups = w.digest().digest.habits;
    let mut flags: Vec<_> = groups.iter().map(|g| (g.hero.hero_id.unwrap(), g.provisional)).collect();
    flags.sort_unstable();
    assert_eq!(flags, [(HAZE, true), (IVY, false)]);
}

#[test]
fn no_bracket_above_means_no_habits() {
    let w = SmallWorld::new();
    w.field(HAZE, &[("assists", 5)]);
    w.mine(HAZE, &[("assists", &LOW)]);
    assert_eq!(w.habits_for(&above_me(), None), []);
}
