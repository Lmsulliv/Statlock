//! What several screens share: rounding and the win-rate statistics block.

use serde::Serialize;
use stats::mix::BaselineSize;
use stats::num::round_to;
use stats::{RateComparison, SHRINKAGE_K, Verdict, VerdictReason, Z_CLEAR};

use crate::scope::Scope;

/// Decimal places for rates.
pub const RATE_DP: usize = 4;
/// Decimal places for purchase times, in seconds.
pub const TIME_DP: usize = 1;
/// Decimal places for continuous metrics.
pub const METRIC_DP: usize = 2;

pub fn round_rate(x: f64) -> f64 {
    round_to(x, RATE_DP)
}

/// Whether a player row comes from full metadata or only from a discovery summary. A
/// screen with any summary row is `provisional`: it will improve once metadata arrives.
pub const SOURCE_SUMMARY: &str = "summary";

/// Why a population row has no baseline. Named only when the viewer chose the comparison
/// group that turned out empty.
pub fn empty_reason(scope: &Scope) -> Option<VerdictReason> {
    scope.compare_to.map(|_| VerdictReason::NoComparison)
}

/// How many more of the player's games before a population row can earn a verdict. None
/// when no number would do it, because the baseline is missing or thin.
pub fn games_needed(games: i64, baseline: BaselineSize) -> Option<i64> {
    baseline.is_solid().then(|| stats::games_to_floor(games))
}

/// Win rate, interval, shrinkage and verdict: the same block on every win-rate row.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StatFields {
    pub winrate: Option<f64>,
    /// The interval behind the verdict: clear exactly when it leaves out `global_rate`.
    pub ci_low: f64,
    pub ci_high: f64,
    /// What the baseline is worth in games: its plain count, or less when the player's mix
    /// puts much weight on few of them (`stats::mix`).
    pub global_matches: i64,
    /// The rate it is compared with.
    pub global_rate: Option<f64>,
    pub adjusted_rate: Option<f64>,
    /// The shrinkage-adjusted gap.
    pub delta: Option<f64>,
    /// The plain personal-minus-global gap.
    pub raw_delta: Option<f64>,
    pub verdict: Verdict,
    pub verdict_reason: Option<VerdictReason>,
    /// For judging the row again among many others (`stats::family`).
    #[serde(skip)]
    pub comparison: Option<RateComparison>,
}

impl StatFields {
    /// Without a baseline: the record alone, and why nothing is compared.
    pub fn alone(wins: i64, games: i64, reason: Option<VerdictReason>) -> Self {
        let (low, high) = stats::wilson_interval(wins, games, Z_CLEAR);
        StatFields {
            winrate: (games > 0).then(|| round_rate(wins as f64 / games as f64)),
            ci_low: round_rate(low),
            ci_high: round_rate(high),
            global_matches: 0,
            global_rate: None,
            adjusted_rate: None,
            delta: None,
            raw_delta: None,
            verdict: Verdict::NotEnoughData,
            verdict_reason: reason,
            comparison: None,
        }
    }

    /// Against the account's own record over all its games; the sample floor doesn't apply.
    pub fn against_own(wins: i64, games: i64, own_wins: i64, own_games: i64) -> Self {
        if own_games <= 0 {
            return StatFields::alone(wins, games, None);
        }
        let compared = RateComparison::plain(wins, games, own_wins as f64 / own_games as f64);
        StatFields { global_matches: own_games, ..StatFields::compared(wins, games, compared, None) }
    }

    /// Against a sample of other players, whose size gates the verdict.
    pub fn against_population(wins: i64, games: i64, compared: RateComparison, size: BaselineSize) -> Self {
        let fields = StatFields::compared(wins, games, compared, Some(size));
        StatFields { global_matches: size.games, verdict_reason: size.thin_reason(), ..fields }
    }

    fn compared(wins: i64, games: i64, compared: RateComparison, population: Option<BaselineSize>) -> Self {
        let adjusted = stats::shrunk_rate(wins, games, compared.baseline, SHRINKAGE_K);
        let (low, high) = compared.interval(Z_CLEAR);
        let alone = StatFields::alone(wins, games, None);
        StatFields {
            ci_low: round_rate(low),
            ci_high: round_rate(high),
            global_rate: Some(round_rate(compared.baseline)),
            adjusted_rate: Some(round_rate(adjusted)),
            delta: Some(round_rate(adjusted - compared.baseline)),
            raw_delta: alone.winrate.map(|_| round_rate(compared.rate - compared.baseline)),
            verdict: compared.verdict(population),
            comparison: Some(compared),
            ..alone
        }
    }
}
