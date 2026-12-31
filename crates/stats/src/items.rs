//! Item statistics (docs/data-model.md, "Buy rate: the denominator").

use serde::Serialize;

use crate::{BASELINE_FLOOR, RateComparison, VERDICT_FLOOR, Z_CLEAR, wilson_interval};

/// Whether a hero can be placed in an item's buy-rate ranking, and if not, why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RankStatus {
    Ranked,
    TooFewGames,
    FewPurchases,
}

/// The popular-items rule (docs/data-model.md, "Popular items bought less often"):
/// bought in at least this share of the hero's baseline games.
pub const POPULAR_SHARE: f64 = 0.4;
/// The player's rate is at most this share of the population's.
pub const CLEARLY_LESS_RATIO: f64 = 0.5;
/// Below 6 games even a never-bought item at POPULAR_SHARE has a 95% interval reaching
/// past it, so nothing could be listed and an empty list would mean nothing.
pub const MIN_GAMES_TO_COMPARE: i64 = 10;

/// Share of a hero's games in which an item was bought.
///
/// None when it can't be known: no games, or unknown buyers (the API leaves out pairs
/// under 20 matches, which is not the same as zero). Capped at 1 because the two
/// counts come from separate calls that may have been made on different days.
pub fn buy_rate(buyers: Option<i64>, games: i64) -> Option<f64> {
    let buyers = buyers.filter(|_| games > 0)?;
    Some((buyers as f64 / games as f64).min(1.0))
}

/// Whether a hero's population buy rate is solid enough to rank. The game count comes
/// first: under the floor the rate is mostly noise, whatever the number of buyers.
/// Unknown buyers mean "too rare to be reported" and must never be ranked as 0%.
pub fn rank_status(buyers: Option<i64>, games: i64) -> RankStatus {
    if games < BASELINE_FLOOR {
        RankStatus::TooFewGames
    } else if buyers.is_none() {
        RankStatus::FewPurchases
    } else {
        RankStatus::Ranked
    }
}

/// A player's win rate with an item, against the rate it would have if the item helped them
/// exactly as much as it helps the field. Records are (wins, games).
///
/// Good players win more with every item, so comparing with the field's item rate mostly
/// repeats their record on the hero. How much an item helps is the ratio between the odds of
/// winning with it and without it (odds = p / (1 - p)). The baseline here keeps the field's
/// ratio and the player's own record on the hero, split over the games with and without the
/// item.
///
/// That record is an estimate too, and includes the item's own games: a lucky run with the
/// item also lifts its baseline. So the gap between the two varies less than the rate does,
/// by the share of the information that lies in the games WITHOUT the item (a game's
/// information about odds is p * (1 - p)). The rate counts as worth that many more games.
///
/// None when either side has fewer than `VERDICT_FLOOR` games, because an item bought in
/// nearly every game can't be told apart from the hero, or when a rate of the field is 0 or 1.
pub fn compare_item(item: (i64, i64), hero: (i64, i64), field_with: f64, field_without: f64) -> Option<RateComparison> {
    let ((item_wins, item_games), (hero_wins, hero_games)) = (item, hero);
    let inside = |rate: f64| rate > 0.0 && rate < 1.0;
    if item_games.min(hero_games - item_games) < VERDICT_FLOOR || !inside(field_with) || !inside(field_without) {
        return None;
    }
    let comparison = RateComparison::plain(item_wins, item_games, item_wins as f64 / item_games as f64);
    // Nothing but wins, or nothing but losses, is what every item shows.
    if hero_wins <= 0 || hero_wins >= hero_games {
        return Some(comparison);
    }

    let odds = |rate: f64| rate / (1.0 - rate);
    let odds_ratio = odds(field_with) / odds(field_without);
    let rate_without = |with: f64| with / (with + odds_ratio * (1.0 - with));
    let (n_with, n_without) = (item_games as f64, (hero_games - item_games) as f64);
    // The total rises with the rate, so halving the range finds the rate that gives the
    // player's own number of wins.
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..60 {
        let middle = f64::midpoint(low, high);
        let wins = n_with * middle + n_without * rate_without(middle);
        if wins < hero_wins as f64 { low = middle } else { high = middle }
    }
    let baseline = f64::midpoint(low, high);

    let information = |n: f64, rate: f64| n * rate * (1.0 - rate);
    let (with, without) = (information(n_with, baseline), information(n_without, rate_without(baseline)));
    Some(RateComparison { baseline, weight: n_with * (with + without) / without, ..comparison })
}

/// Share of the scope's games that a population figure rests on; None with none.
pub fn coverage_share(games_used: i64, games_in_scope: i64) -> Option<f64> {
    (games_in_scope > 0).then_some(games_used as f64 / games_in_scope as f64)
}

/// Whether a hero's players buy an item often enough to call it popular.
pub fn is_popular(population_rate: Option<f64>) -> bool {
    population_rate.is_some_and(|rate| rate >= POPULAR_SHARE)
}

/// How many more games on a hero before its popular items can be compared.
pub fn games_to_compare(games: i64) -> i64 {
    (MIN_GAMES_TO_COMPARE - games).max(0)
}

/// Whether a player buys an item clearly less often than the population does.
///
/// The 95% interval must lie wholly below the population rate, so chance doesn't
/// explain the gap. The player's own rate must also be at most CLEARLY_LESS_RATIO of
/// it, so that with many games a small but certain gap isn't listed.
pub fn bought_clearly_less(buyers: i64, games: i64, population_rate: f64) -> bool {
    if games_to_compare(games) > 0 {
        return false;
    }
    let (_, high) = wilson_interval(buyers, games, Z_CLEAR);
    high < population_rate && buyers as f64 / games as f64 <= CLEARLY_LESS_RATIO * population_rate
}
