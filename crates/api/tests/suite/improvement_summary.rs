//! The short summary that leads the improvement digest (presentation-spec acceptance
//! scenarios 50-54). Haze is the hero that loses and Ivy the one that wins, so each test
//! can put weaknesses and strengths of any kind side by side.

use std::collections::BTreeSet;

use api::scope::Scope;
use api::service::improvement::{Improvement, Report, Summary, SummaryEntry, SummaryItem, SummarySide};
use rusqlite::params;
use serde_json::{Value, json as j};
use stats::Verdict;

use crate::habits::{ENEMY_HERO, HAZE, HIGH, IVY, LEANING_LOW, LOW, ME, SmallWorld, WHEN, above_me};
use crate::world::{add_hero_totals, json};

const FIELD_NET_WORTH: i64 = 4000;

fn nothing() -> SummarySide {
    SummarySide { entries: Vec::new(), confirmed: 0, leaning: 0 }
}

/// 40 games, enough to confirm a habit, with these values over and over.
fn forty(values: &[i64; 6]) -> Vec<i64> {
    values.iter().copied().cycle().take(40).collect()
}

/// The results of 40 games: 30 alike, then 10 of the other kind.
fn mostly(won: i64) -> Vec<i64> {
    [vec![won; 30], vec![1 - won; 10]].concat()
}

/// "habit Haze deaths", "item Ivy Item 100", "matchup Lash".
fn name_of(entry: &SummaryEntry) -> String {
    match &entry.item {
        SummaryItem::Habit { entry, .. } => {
            format!("habit {} {}", entry.hero.hero_name.as_ref().unwrap(), entry.metric.key)
        }
        SummaryItem::Matchup(entry) => format!("matchup {}", entry.subject),
        SummaryItem::Item { entry, hero_name } => format!("item {hero_name} {}", entry.subject),
    }
}

fn names(side: &SummarySide) -> Vec<String> {
    side.entries.iter().map(name_of).collect()
}

fn verdict_of(entry: &SummaryEntry) -> Verdict {
    match &entry.item {
        SummaryItem::Habit { entry, .. } => entry.metric.fields.verdict,
        SummaryItem::Matchup(entry) => entry.row.stats.verdict,
        SummaryItem::Item { entry, .. } => entry.row.stats.verdict,
    }
}

fn snapshot(w: &SmallWorld) {
    w.exec("INSERT OR IGNORE INTO baseline_snapshots(snapshot_id, fetched_at) VALUES (1, ?)", [WHEN]);
}

/// I bought each item in all my games on `hero` that ended this way, and in no other. The
/// items come with the wins of their baseline, out of 1000.
fn buy_when(w: &SmallWorld, hero: i64, won: i64, items: &[(i64, i64)]) {
    snapshot(w);
    let mean_wins = items.iter().map(|(_, wins)| wins).sum::<i64>() / items.len() as i64;
    add_hero_totals(&w.world, hero, 0, (0, 116), 2 * mean_wins, 2000);
    for (item, wins) in items {
        w.exec(
            "INSERT OR IGNORE INTO items(item_id, name, fetched_at) VALUES (?, ?, ?)",
            params![item, format!("Item {item}"), WHEN],
        );
        w.exec(
            "INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id, badge_min, badge_max,
                                                  wins, matches, avg_purchase_s, fetched_at)
             VALUES (1, ?, ?, 0, 0, 116, ?, 1000, 500, ?)",
            params![hero, item, wins, WHEN],
        );
        w.exec(
            "INSERT INTO match_item_purchases(match_id, player_slot, account_id, item_id, purchase_time_s)
             SELECT match_id, 1, account_id, ?, 600 FROM match_players
             WHERE account_id = ? AND hero_id = ? AND won = ?",
            [*item, ME, hero, won],
        );
    }
}

fn matchup_baseline(w: &SmallWorld, hero: i64, wins: i64) {
    snapshot(w);
    w.exec(
        "INSERT INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id, era_id, wins, matches, fetched_at)
         VALUES (1, ?, ?, 0, ?, 1000, ?)",
        params![hero, ENEMY_HERO, wins, WHEN],
    );
}

/// Haze games of mine with this net worth at lane end.
fn lane_games(w: &SmallWorld, games: usize, won: i64, net_worth: i64) {
    w.mine(HAZE, &[("won", &vec![won; games]), ("lane_net_worth", &vec![net_worth; games])]);
}

fn lane_field(w: &SmallWorld) {
    w.field(HAZE, &[("lane_net_worth", FIELD_NET_WORTH)]);
}

// ── Scenario 50: capped, with the full lists intact ──────────────────────────

#[test]
fn many_confirmed_entries_are_capped_and_the_lists_stay_complete() {
    let w = SmallWorld::new();
    for hero in [HAZE, IVY] {
        w.field(hero, &[("kills", 5), ("assists", 5), ("denies", 5)]);
    }
    let (low, high) = (forty(&LOW), forty(&HIGH));
    w.mine(HAZE, &[("kills", &low), ("assists", &low), ("denies", &low), ("won", &mostly(0))]);
    w.mine(IVY, &[("kills", &high), ("assists", &high), ("denies", &high), ("won", &mostly(1))]);
    buy_when(&w, HAZE, 0, &[(100, 600), (101, 700)]);
    buy_when(&w, IVY, 1, &[(200, 300), (201, 400)]);

    let body = w.digest();
    let Summary { work_on, strengths } = &body.summary;
    let verdicts = |side: &SummarySide| side.entries.iter().map(verdict_of).collect::<Vec<_>>();
    assert_eq!(verdicts(work_on), [Verdict::ClearWeakness; 3]);
    assert_eq!(verdicts(strengths), [Verdict::ClearStrength; 2]);
    assert_eq!((work_on.confirmed, strengths.confirmed), (5, 5));
    assert_eq!((work_on.leaning, strengths.leaning), (0, 0));

    let items = |list: &str| -> Vec<Value> {
        json(&body)[list].as_array().unwrap().iter().map(|entry| entry["item_id"].clone()).collect()
    };
    assert_eq!(items("confirmed_weaknesses"), [101, 100]);
    assert_eq!(items("confirmed_strengths"), [200, 201]);
    let every_metric = BTreeSet::from(["kills", "assists", "denies"]);
    for group in &body.digest.habits {
        let lists = &group.lists;
        let full =
            if group.hero.hero_id == Some(HAZE) { &lists.confirmed_weaknesses } else { &lists.confirmed_strengths };
        assert_eq!(full.iter().map(|entry| entry.metric.key).collect::<BTreeSet<_>>(), every_metric);
    }
    assert_eq!(body.digest.habits.len(), 2);
}

#[test]
fn a_summary_entry_is_the_digest_entry_plus_its_extras() {
    let w = SmallWorld::new();
    w.field(HAZE, &[("assists", 5)]);
    w.mine(HAZE, &[("assists", &forty(&LOW)), ("won", &mostly(0))]);
    buy_when(&w, HAZE, 0, &[(100, 700)]);

    let body = json(w.digest());
    let with = |entry: &Value, extras: Value| {
        let mut entry = entry.clone();
        entry.as_object_mut().unwrap().extend(extras.as_object().unwrap().clone());
        entry
    };
    let habit = with(&body["habits"][0]["confirmed_weaknesses"][0], j!({"provisional": false, "association": null}));
    let item = with(&body["confirmed_weaknesses"][0], j!({"hero_name": "Haze", "association": null}));
    assert_eq!(body["summary"]["work_on"]["entries"], j!([habit, item]));
}

// ── Scenario 51: the order ───────────────────────────────────────────────────

fn lose_with_two_habits_and_two_items(w: &SmallWorld) {
    w.field(HAZE, &[("assists", 5), ("kills", 5)]);
    let kills = forty(&[1, 4, 1, 4, 1, 4]); // assists rank higher
    w.mine(HAZE, &[("assists", &forty(&LOW)), ("kills", &kills), ("won", &mostly(0))]);
    buy_when(w, HAZE, 0, &[(100, 600), (101, 700)]); // 101 has the larger gap
}

#[test]
fn each_kind_gives_its_best_entry_in_turn() {
    let w = SmallWorld::new();
    lose_with_two_habits_and_two_items(&w);
    matchup_baseline(&w, HAZE, 600);
    assert_eq!(names(&w.digest().summary.work_on), ["habit Haze assists", "matchup Lash", "item Haze Item 101"]);
}

#[test]
fn a_kind_with_nothing_to_say_gives_up_its_turn() {
    let w = SmallWorld::new();
    lose_with_two_habits_and_two_items(&w);
    assert_eq!(names(&w.digest().summary.work_on), ["habit Haze assists", "item Haze Item 101", "habit Haze kills"]);
}

/// 20 games are too few to confirm a habit, but the items' records are strong enough.
#[test]
fn confirmed_entries_come_before_unconfirmed_ones() {
    let w = SmallWorld::new();
    w.field(HAZE, &[("assists", 5)]);
    let won = [vec![0; 14], vec![1; 6]].concat();
    w.mine(HAZE, &[("assists", &forty(&LOW)[..20]), ("won", &won)]);
    buy_when(&w, HAZE, 0, &[(100, 600), (101, 700)]);
    let side = w.digest().summary.work_on;
    // Habits take the first turn, but only within the confirmed tier.
    assert_eq!(names(&side), ["item Haze Item 101", "item Haze Item 100", "habit Haze assists"]);
    assert_eq!((side.confirmed, side.leaning), (2, 1));
}

#[test]
fn an_unconfirmed_entry_only_joins_its_own_side() {
    let w = SmallWorld::new();
    w.field(HAZE, &[("kills", 5), ("assists", 5)]);
    w.mine(HAZE, &[("kills", &LOW), ("assists", &HIGH)]);
    let body = w.digest();
    let watched: BTreeSet<_> = body.digest.habits[0].lists.watch_list.iter().map(|e| e.metric.key).collect();
    assert_eq!(watched, BTreeSet::from(["kills", "assists"]));
    assert_eq!(names(&body.summary.work_on), ["habit Haze kills"]);
    assert_eq!(names(&body.summary.strengths), ["habit Haze assists"]);
}

#[test]
fn one_stat_on_one_hero_takes_one_place() {
    let w = SmallWorld::new();
    for hero in [HAZE, IVY] {
        w.field(hero, &[("denies", 5), ("lane_denies", 5)]);
        w.mine(hero, &[("denies", &forty(&LOW)), ("lane_denies", &forty(&LOW))]);
    }
    let side = w.digest().summary.work_on;
    let mut shown = names(&side);
    shown.sort_unstable();
    assert_eq!(shown, ["habit Haze denies", "habit Ivy denies"]);
    assert_eq!(side.confirmed, 4); // the counts still cover every entry
}

#[test]
fn a_stat_named_differently_at_lane_end_still_counts_as_one() {
    let w = SmallWorld::new();
    w.field(HAZE, &[("lane_net_worth", FIELD_NET_WORTH), ("net_worth", 20_000)]);
    let lane = forty(&[2000, 2200, 2000, 2200, 2000, 2200]);
    let end: Vec<i64> = lane.iter().map(|x| x * 5).collect();
    w.mine(HAZE, &[("lane_net_worth", &lane), ("net_worth", &end)]);
    let side = w.digest().summary.work_on;
    assert_eq!(side.confirmed, 2); // net_worth at lane end, net_worth_per_min
    assert_eq!(side.entries.len(), 1);
}

// ── Scenarios 52 and 53: one side, or both, with nothing to confirm ──────────

#[test]
fn a_player_with_only_strengths() {
    let w = SmallWorld::new();
    w.field(IVY, &[("assists", 5)]);
    w.mine(IVY, &[("assists", &HIGH)]);
    let summary = w.digest().summary;
    assert_eq!(summary.work_on, nothing());
    assert_eq!(names(&summary.strengths), ["habit Ivy assists"]);
}

#[test]
fn nothing_confirmed_still_shows_and_counts_what_is_clear_alone() {
    let w = SmallWorld::new();
    w.field(HAZE, &[("assists", 5)]);
    w.mine(HAZE, &[("assists", &LOW)]);
    let summary = w.digest().summary;
    assert_eq!(summary.work_on.entries.iter().map(verdict_of).collect::<Vec<_>>(), [Verdict::LeaningWeakness]);
    assert_eq!((summary.work_on.confirmed, summary.work_on.leaning), (0, 1));
    assert_eq!(summary.strengths, nothing());
}

/// Its 95% interval includes the baseline. Three rows in ten lean like this by chance, so
/// it is counted but never leads the page.
#[test]
fn a_merely_leaning_entry_is_counted_but_not_shown() {
    let w = SmallWorld::new();
    w.field(HAZE, &[("assists", 5)]);
    w.mine(HAZE, &[("assists", &LEANING_LOW)]);
    let work_on = w.digest().summary.work_on;
    assert_eq!((names(&work_on), work_on.leaning), (vec![], 1));
}

#[test]
fn nothing_to_call_is_an_empty_summary() {
    let average = [5, 4, 6, 5, 4, 6];
    for (scope, assists) in [(Scope::default(), average), (above_me(), LOW)] {
        let w = SmallWorld::new();
        w.field(HAZE, &[("assists", 5)]);
        w.mine(HAZE, &[("assists", &assists)]);
        let summary = w.digest_for(&scope, None).summary;
        assert_eq!(summary, Summary { work_on: nothing(), strengths: nothing() });
    }
}

#[test]
fn no_account_is_an_empty_summary() {
    let w = SmallWorld::new();
    w.forget_accounts();
    assert_eq!(w.digest().summary, Summary { work_on: nothing(), strengths: nothing() });
}

// ── Scenario 54: citing "what wins your games" ───────────────────────────────

fn lane_entry(body: &Improvement) -> SummaryEntry {
    let entries = &body.summary.work_on.entries;
    entries.iter().find(|entry| matches!(entry.item, SummaryItem::Habit { .. })).unwrap().clone()
}

#[test]
fn a_lane_habit_cites_its_win_condition() {
    let w = SmallWorld::new();
    lane_field(&w);
    lane_games(&w, 6, 1, 4100);
    lane_games(&w, 24, 0, 3000);
    let body = w.digest();
    let entry = lane_entry(&body);
    let SummaryItem::Habit { entry: habit, .. } = &entry.item else { panic!("a habit") };
    assert_eq!((habit.report, habit.metric.key), (Report::Laning, "net_worth"));
    assert_eq!(verdict_of(&entry), Verdict::ClearWeakness);
    let condition = body.digest.win_conditions.iter().find(|c| c.key == "won_lane").unwrap();
    assert!(condition.gap > 0.0);
    assert_eq!(entry.association.as_ref(), Some(condition));
}

#[test]
fn a_condition_that_goes_with_losing_is_not_cited() {
    let w = SmallWorld::new();
    lane_field(&w);
    lane_games(&w, 6, 0, 4100);
    lane_games(&w, 24, 1, 3000);
    let body = w.digest();
    assert!(body.digest.win_conditions.iter().find(|c| c.key == "won_lane").unwrap().gap < 0.0);
    let entry = lane_entry(&body);
    assert_eq!(name_of(&entry), "habit Haze net_worth");
    assert_eq!(entry.association, None);
}

// ── The provisional flag follows the entry's own source ──────────────────────

#[test]
fn only_performance_habits_are_provisional() {
    let w = SmallWorld::new();
    w.field(HAZE, &[("assists", 5), ("lane_denies", 5)]);
    w.mine(HAZE, &[("assists", &LOW), ("lane_denies", &LOW)]);
    w.summary_game(1, HAZE, None, None, 600);
    let entries = w.digest().summary.work_on.entries;
    let mut flags: Vec<(&str, bool)> = entries
        .iter()
        .map(|entry| match &entry.item {
            SummaryItem::Habit { entry, provisional } => (entry.metric.key, *provisional),
            other => panic!("only habits here, got {other:?}"),
        })
        .collect();
    flags.sort_unstable();
    assert_eq!(flags, [("assists", true), ("denies", false)]);
}
