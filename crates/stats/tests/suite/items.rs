//! Buy rates and the popular-items rule (data-model.md, "Popular items bought less often").

use stats::items::{
    CLEARLY_LESS_RATIO, MIN_GAMES_TO_COMPARE, POPULAR_SHARE, RankStatus, bought_clearly_less, buy_rate, coverage_share,
    games_to_compare, is_popular, rank_status,
};
use stats::{BASELINE_FLOOR, Z_CLEAR, wilson_interval};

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
