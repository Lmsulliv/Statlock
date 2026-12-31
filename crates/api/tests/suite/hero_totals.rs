//! An item's buy rate: which brackets both sides rest on (ingestion-spec scenario 24) and
//! the rate itself (data-model "Buy rate: the denominator").

use std::collections::BTreeMap;

use crate::world::World;
use api::queries::items::{Bracket, BuyCount, ItemBuyCounts, baseline_buy_counts, buy_rate_brackets};
use api::queries::stored::StoredEras;
use api::scope::Scope;
use stats::BASELINE_FLOOR;
use stats::items::{RankStatus, buy_rate, coverage_share, rank_status};

const HERO: i64 = 1;
const OTHER_HERO: i64 = 2;
const ITEM: i64 = 7;
const OTHER_ITEM: i64 = 8;

fn snapshot_world() -> World {
    let world = World::empty();
    world.exec("INSERT INTO baseline_snapshots(snapshot_id, fetched_at) VALUES (1, 't')", []);
    world
}

fn add_games(world: &World, hero: i64, era: i64, badge_min: i64, games: i64) {
    world.exec(
        "INSERT INTO baseline_hero_totals VALUES (1, ?, ?, ?, ?, 0, ?, 't')",
        [hero, era, badge_min, badge_min + 9, games],
    );
}

fn add_buyers(world: &World, item: i64, era: i64, badge_min: i64, buyers: i64) {
    world.exec(
        "INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id, badge_min, badge_max,
                                              wins, matches, fetched_at)
         VALUES (1, ?, ?, ?, ?, ?, 0, ?, 't')",
        [HERO, item, era, badge_min, badge_min + 9, buyers],
    );
}

fn buy_counts(world: &World, scope: Scope) -> ItemBuyCounts {
    let eras = StoredEras::of(&world.db, &scope).unwrap();
    let brackets = buy_rate_brackets(&world.db, &scope, &eras, 1).unwrap();
    baseline_buy_counts(&world.db, brackets, 1, ITEM).unwrap()
}

fn bracket(era_id: i64, badge_min: i64) -> Bracket {
    Bracket { era_id, badge_min, badge_max: badge_min + 9 }
}

fn only_hero(buyers: i64, games: i64) -> BTreeMap<i64, BuyCount> {
    BTreeMap::from([(HERO, BuyCount { buyers: Some(buyers), games })])
}

#[test]
fn a_bracket_without_item_rows_is_left_out_of_the_denominator() {
    let world = snapshot_world();
    add_games(&world, HERO, 0, 50, 1000);
    add_buyers(&world, ITEM, 0, 50, 400);
    add_games(&world, HERO, 0, 60, 9000); // its item call failed

    let counts = buy_counts(&world, Scope::default());

    assert_eq!(counts.heroes, only_hero(400, 1000)); // not 10,000
    assert_eq!(counts.brackets.used, [bracket(0, 50)]);
    assert_eq!(counts.brackets.skipped, [bracket(0, 60)]);
}

#[test]
fn a_bracket_without_hero_totals_is_left_out_of_the_numerator() {
    let world = snapshot_world();
    add_games(&world, HERO, 0, 50, 1000);
    add_buyers(&world, ITEM, 0, 50, 400);
    add_buyers(&world, ITEM, 0, 60, 300);

    let counts = buy_counts(&world, Scope::default());

    assert_eq!(counts.heroes, only_hero(400, 1000));
    assert_eq!(counts.brackets.skipped, [bracket(0, 60)]);
}

/// The item call succeeded (it has other items), so the bracket's games count.
#[test]
fn a_bracket_whose_item_call_worked_counts_even_without_this_item() {
    let world = snapshot_world();
    add_games(&world, HERO, 0, 50, 1000);
    add_buyers(&world, ITEM, 0, 50, 400);
    add_games(&world, HERO, 0, 60, 500);
    add_buyers(&world, OTHER_ITEM, 0, 60, 90);

    let counts = buy_counts(&world, Scope::default());

    assert_eq!(counts.heroes, only_hero(400, 1500));
    assert_eq!(counts.brackets.skipped, []);
}

#[test]
fn a_hero_with_no_row_for_the_item_has_unknown_buyers_not_zero() {
    let world = snapshot_world();
    add_games(&world, HERO, 0, 50, 1000);
    add_buyers(&world, ITEM, 0, 50, 400);
    add_games(&world, OTHER_HERO, 0, 50, 800);
    let counts = buy_counts(&world, Scope::default());
    assert_eq!(counts.heroes[&OTHER_HERO], BuyCount { buyers: None, games: 800 });
}

#[test]
fn a_scope_limits_eras_and_brackets_on_both_sides() {
    let world = snapshot_world();
    // All-time rows (era 0) never mix into an era scope.
    for (era, badge, games, buyers) in [(1, 50, 1000, 400), (1, 60, 100, 10), (2, 50, 50, 5), (0, 50, 7777, 777)] {
        add_games(&world, HERO, era, badge, games);
        add_buyers(&world, ITEM, era, badge, buyers);
    }
    let both_eras = Scope { era_ids: Some(vec![1, 2]), ..Default::default() };
    assert_eq!(buy_counts(&world, both_eras.clone()).heroes, only_hero(415, 1150));

    let narrow = buy_counts(&world, Scope { badge_min: 50, badge_max: 59, ..both_eras });
    assert_eq!(narrow.heroes, only_hero(405, 1050));
    assert_eq!(narrow.brackets.used, [bracket(1, 50), bracket(2, 50)]);
}

#[test]
fn nothing_usable_returns_no_heroes() {
    let world = snapshot_world();
    add_games(&world, HERO, 0, 50, 1000);
    let counts = buy_counts(&world, Scope::default());
    assert_eq!(counts.heroes, BTreeMap::new());
    assert_eq!((counts.brackets.used, counts.brackets.skipped), (vec![], vec![bracket(0, 50)]));
}

#[test]
fn a_buy_rate_needs_known_buyers_and_some_games() {
    let cases = [
        (Some(400), 1000, Some(0.4)),
        (Some(0), 10, Some(0.0)),
        (None, 1000, None), // under the API's floor: unknown, not zero
        (Some(5), 0, None),
        (Some(1001), 1000, Some(1.0)), // the two sides were fetched on different days
    ];
    for (buyers, games, rate) in cases {
        assert_eq!(buy_rate(buyers, games), rate, "{buyers:?} of {games}");
    }
}

/// presentation-spec scenario 71.
#[test]
fn a_hero_is_ranked_only_with_enough_games_and_known_buyers() {
    let cases = [
        (Some(20), BASELINE_FLOOR, RankStatus::Ranked),
        (Some(20), BASELINE_FLOOR - 1, RankStatus::TooFewGames),
        (None, BASELINE_FLOOR, RankStatus::FewPurchases),
        (None, 1, RankStatus::TooFewGames),            // the game count explains more
        (Some(0), BASELINE_FLOOR, RankStatus::Ranked), // a known zero is a real 0%
    ];
    for (buyers, games, status) in cases {
        assert_eq!(rank_status(buyers, games), status, "{buyers:?} of {games}");
    }
}

#[test]
fn a_coverage_share_needs_games_in_scope() {
    assert_eq!(coverage_share(25, 100), Some(0.25));
    assert_eq!(coverage_share(0, 100), Some(0.0));
    assert_eq!(coverage_share(0, 0), None);
}
