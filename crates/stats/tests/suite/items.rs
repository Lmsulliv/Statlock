//! Buy rates and the popular-items rule (data-model.md, "Popular items bought less often").

use stats::items::{
    CLEARLY_LESS_RATIO, MIN_GAMES_TO_COMPARE, POPULAR_SHARE, RankStatus, bought_clearly_less, buy_rate, compare_item,
    coverage_share, games_to_compare, is_popular, rank_status,
};
use stats::{BASELINE_FLOOR, Verdict, Z_CLEAR, wilson_interval};

use crate::close;

#[test]
fn popular_starts_at_the_threshold() {
    assert!(is_popular(Some(POPULAR_SHARE)));
    assert!(!is_popular(Some(POPULAR_SHARE - 0.0001)));
    assert!(!is_popular(None)); // unknown is not popular, and not zero either
}

#[test]
fn games_to_compare_counts_down_to_zero() {
    assert_eq!(MIN_GAMES_TO_COMPARE, 10);
    for (games, needed) in [(0, 10), (9, 1), (10, 0), (300, 0)] {
        assert_eq!(games_to_compare(games), needed, "{games} games");
    }
}

#[test]
fn never_bought_is_clearly_less_once_there_are_enough_games() {
    assert!(bought_clearly_less(0, MIN_GAMES_TO_COMPARE, POPULAR_SHARE));
    // Nothing below the minimum, however large the gap looks.
    assert!(!bought_clearly_less(0, MIN_GAMES_TO_COMPARE - 1, 0.95));
    assert!(!bought_clearly_less(0, 0, 0.95));
}

#[test]
fn a_gap_the_interval_does_not_rule_out_is_not_listed() {
    // 2 of 10 is half of 40%, but its interval reaches past 40%.
    assert!(2.0 / 10.0 <= CLEARLY_LESS_RATIO * 0.4 && wilson_interval(2, 10, Z_CLEAR).1 > 0.4);
    assert!(!bought_clearly_less(2, 10, 0.4));
}

#[test]
fn a_certain_but_small_gap_is_not_listed() {
    // 400 of 1000 against 50%: chance is ruled out, but the gap is small.
    assert!(wilson_interval(400, 1000, Z_CLEAR).1 < 0.5);
    assert!(!bought_clearly_less(400, 1000, 0.5));
    assert!(bought_clearly_less(250, 1000, 0.5)); // exactly half counts
}

#[test]
fn buying_more_is_never_less() {
    assert!(!bought_clearly_less(100, 100, 0.5));
}

#[test]
fn an_unknown_buy_rate_is_not_zero() {
    assert_eq!(buy_rate(None, 100), None);
    assert_eq!(buy_rate(Some(5), 0), None);
    assert_eq!(buy_rate(Some(0), 100), Some(0.0));
    assert_eq!(buy_rate(Some(25), 100), Some(0.25));
    assert_eq!(buy_rate(Some(120), 100), Some(1.0)); // the counts are from separate calls
}

#[test]
fn the_game_count_decides_the_rank_status_first() {
    assert_eq!(rank_status(None, BASELINE_FLOOR - 1), RankStatus::TooFewGames);
    assert_eq!(rank_status(Some(9), BASELINE_FLOOR - 1), RankStatus::TooFewGames);
    assert_eq!(rank_status(None, BASELINE_FLOOR), RankStatus::FewPurchases);
    assert_eq!(rank_status(Some(0), BASELINE_FLOOR), RankStatus::Ranked);
}

#[test]
fn coverage_without_games_is_unknown() {
    assert_eq!(coverage_share(3, 4), Some(0.75));
    assert_eq!(coverage_share(0, 0), None);
}

// ── The win rate an item is compared with ────────────────────────────────────

/// The baseline for a player with this record on the hero.
fn expected(hero: (i64, i64), item_games: i64, field_with: f64, field_without: f64) -> f64 {
    compare_item((item_games / 2, item_games), hero, field_with, field_without).unwrap().baseline
}

#[test]
fn an_item_that_changes_nothing_is_expected_at_the_players_own_rate() {
    assert!(close(expected((120, 200), 50, 0.48, 0.48), 0.6));
}

/// The field wins 60% with the item and 50% without: odds 1.5 against 1. Playing 100 games
/// each way, a player of the field's own level wins 110.
#[test]
fn the_fields_own_record_gets_the_fields_own_rate_back() {
    assert!(close(expected((110, 200), 100, 0.6, 0.5), 0.6));
}

/// Odds 1.5 to 1 again. A player at odds 2 without the item (66.7%) is at 3 with it (75%):
/// over 120 games each way, 80 + 90 wins.
#[test]
fn the_shift_is_the_same_on_the_odds_scale_at_any_level() {
    assert!(close(expected((170, 240), 120, 0.6, 0.5), 0.75));
}

/// 50 games with the item and 150 without, all at 50%: the item's games hold a quarter of
/// the information, so the gap varies 3/4 as much, as if there were 50 * 4/3 = 66.7 games.
#[test]
fn the_items_own_games_are_not_counted_twice() {
    let interval = compare_item((25, 50), (100, 200), 0.5, 0.5).unwrap().interval(Z_CLEAR);
    let (tighter, wider) = (wilson_interval(33, 66, Z_CLEAR), wilson_interval(34, 68, Z_CLEAR));
    assert!(tighter.0 < interval.0 && interval.0 < wider.0, "{interval:?}");
}

/// The audit's example: 198 of 336 games with an item, on a hero with 198 wins in 337. The
/// field wins 48.2% with it. That record is the hero's, not the item's.
#[test]
fn an_item_bought_nearly_every_game_has_nothing_to_compare_with() {
    assert_eq!(compare_item((198, 336), (198, 337), 0.482, 0.45), None);
    assert!(compare_item((190, 332), (198, 337), 0.482, 0.45).is_some());
}

#[test]
fn a_perfect_record_is_no_evidence_for_an_item() {
    let all_won = compare_item((10, 10), (30, 30), 0.6, 0.5).unwrap();
    let all_lost = compare_item((0, 10), (0, 30), 0.6, 0.5).unwrap();
    assert_eq!((all_won.verdict(None), all_lost.verdict(None)), (Verdict::NotEnoughData, Verdict::NotEnoughData));
}

#[test]
fn a_comparison_needs_a_field_with_wins_and_losses_on_both_sides() {
    assert_eq!(compare_item((5, 10), (15, 30), 1.0, 0.5), None);
    assert_eq!(compare_item((5, 10), (15, 30), 0.5, 0.0), None);
    assert_eq!(compare_item((5, 10), (15, 9), 0.5, 0.5), None);
}
