//! Item statistics (docs/data-model.md, "Buy rate: the denominator").

use serde::Serialize;

use crate::{BASELINE_FLOOR, Z_CLEAR, wilson_interval};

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
