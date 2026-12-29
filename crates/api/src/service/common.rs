//! What several screens share: rounding and the win-rate statistics block.

use serde::Serialize;
use stats::num::round_to;
use stats::{SHRINKAGE_K, Verdict, VerdictReason, Z_CLEAR};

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

/// What a personal win rate is measured against.
#[derive(Debug, Clone, Copy)]
pub enum Baseline {
    /// A sample of other players, so its size gates the verdict. The reason is reported
    /// when there are no games in it (see `empty_reason`).
    Population { empty_reason: Option<VerdictReason> },
    /// The account's own record; the sample floor doesn't apply.
    Own,
}

impl Baseline {
    pub fn population(scope: &Scope) -> Self {
        Baseline::Population { empty_reason: empty_reason(scope) }
    }
}

/// Why a population row has no baseline. Named only when the viewer chose the comparison
/// group that turned out empty.
pub fn empty_reason(scope: &Scope) -> Option<VerdictReason> {
    scope.compare_to.map(|_| VerdictReason::NoComparison)
}

pub fn thin_reason(baseline_n: i64) -> Option<VerdictReason> {
    stats::baseline_is_thin(baseline_n).then_some(VerdictReason::ThinBaseline)
}

/// How many more of the player's games before a population row can earn a verdict. None
/// when no number would do it, because the baseline is missing or thin.
pub fn games_needed(games: i64, baseline_n: i64) -> Option<i64> {
    (baseline_n != 0 && !stats::baseline_is_thin(baseline_n)).then(|| stats::games_to_floor(games))
}

/// Win rate, interval, shrinkage and verdict: the same block on every win-rate row.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StatFields {
    pub winrate: Option<f64>,
    pub ci_low: f64,
    pub ci_high: f64,
    pub global_matches: i64,
    pub global_rate: Option<f64>,
    pub adjusted_rate: Option<f64>,
    /// The shrinkage-adjusted gap.
    pub delta: Option<f64>,
    /// The plain personal-minus-global gap.
    pub raw_delta: Option<f64>,
    pub verdict: Verdict,
    pub verdict_reason: Option<VerdictReason>,
}

pub fn stat_fields(wins: i64, games: i64, global_wins: i64, global_matches: i64, baseline: Baseline) -> StatFields {
    let (low, high) = stats::wilson_interval(wins, games, Z_CLEAR);
    let winrate = (games > 0).then_some(wins as f64 / games as f64);
    let mut fields = StatFields {
        winrate: winrate.map(round_rate),
        ci_low: round_rate(low),
        ci_high: round_rate(high),
        global_matches,
        global_rate: None,
        adjusted_rate: None,
        delta: None,
        raw_delta: None,
        verdict: Verdict::NotEnoughData,
        verdict_reason: None,
    };
    if global_matches <= 0 {
        if let Baseline::Population { empty_reason } = baseline {
            fields.verdict_reason = empty_reason;
        }
        return fields;
    }
    let global_rate = global_wins as f64 / global_matches as f64;
    let adjusted = stats::shrunk_rate(wins, games, global_rate, SHRINKAGE_K);
    let population_n = matches!(baseline, Baseline::Population { .. }).then_some(global_matches);
    fields.global_rate = Some(round_rate(global_rate));
    fields.adjusted_rate = Some(round_rate(adjusted));
    fields.delta = Some(round_rate(adjusted - global_rate));
    fields.raw_delta = winrate.map(|rate| round_rate(rate - global_rate));
    fields.verdict = stats::verdict(wins, games, global_rate, population_n);
    fields.verdict_reason = population_n.and_then(thin_reason);
    fields
}
