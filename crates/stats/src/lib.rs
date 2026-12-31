//! Pure statistics: Wilson interval, Bayesian shrinkage, verdicts.
//!
//! All statistics math for the app lives in this crate (CLAUDE.md hard rule 1). No
//! database and no network. Formulas follow docs/data-model.md, "Statistics layer".

pub mod ability_order;
pub mod bought_against;
pub mod deaths;
pub mod family;
pub mod items;
pub mod laning;
pub mod mix;
pub mod num;
pub mod recurring;
pub mod sessions;
pub mod trends;

use serde::Serialize;

use mix::BaselineSize;
use num::{fmean, stdev};

/// The confidence-aware verdict. A row is only "clear" when the 95% interval excludes
/// the baseline. "Leaning" is a softer signal: only a looser 70% band excludes it.
/// Everything else, including any sample below the floor, is not enough data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    ClearStrength,
    LeaningStrength,
    NotEnoughData,
    LeaningWeakness,
    ClearWeakness,
}

impl Verdict {
    /// A confirmed call, in either direction.
    pub fn is_clear(self) -> bool {
        matches!(self, Verdict::ClearStrength | Verdict::ClearWeakness)
    }

    pub fn is_leaning(self) -> bool {
        matches!(self, Verdict::LeaningStrength | Verdict::LeaningWeakness)
    }

    /// A clear call that didn't hold up among many (`family`).
    pub fn unconfirmed(self) -> Self {
        match self {
            Verdict::ClearStrength => Verdict::LeaningStrength,
            Verdict::ClearWeakness => Verdict::LeaningWeakness,
            other => other,
        }
    }

    /// The same evidence for a metric where lower is better.
    pub fn flipped(self) -> Self {
        match self {
            Verdict::ClearStrength => Verdict::ClearWeakness,
            Verdict::LeaningStrength => Verdict::LeaningWeakness,
            Verdict::NotEnoughData => Verdict::NotEnoughData,
            Verdict::LeaningWeakness => Verdict::LeaningStrength,
            Verdict::ClearWeakness => Verdict::ClearStrength,
        }
    }
}

/// Why a row has no verdict, when the reason isn't the player's own sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VerdictReason {
    ThinBaseline,
    /// The baseline has the games, but one or two players supplied too many of them.
    FewPlayers,
    /// An item has its record in the field, but the hero has none to set it against.
    NoHeroBaseline,
    /// The player buys the item in nearly every game, so there are no games without it to
    /// compare with.
    AlwaysBought,
    /// The chosen comparison group (the bracket above) has no games for the row.
    NoComparison,
}

/// Below this many games a row never earns a verdict, however lopsided the record
/// (presentation-spec honesty contract).
pub const VERDICT_FLOOR: i64 = 5;

/// Below this many games a POPULATION baseline is itself too small a sample to treat
/// as an exact point (docs/data-model.md, "Baseline sample floor"). A mean of N games
/// has uncertainty sigma/sqrt(N); at 30 the baseline's own 95% band is about 0.36
/// sigma either way. 30 rather than a stricter 100: on real data 100 removed nearly
/// every per-hero verdict, while 30 still catches the 1-20-game brackets.
/// Self-baselines (tilt, recurring, hero records) never pass a baseline size.
pub const BASELINE_FLOOR: i64 = 30;

/// 95% band: a "clear" call.
pub const Z_CLEAR: f64 = 1.96;
/// 70% band: a "leaning" call. Looser than the old 80% band, which surfaces more
/// tilts on thin samples for a slightly higher false-positive rate.
pub const Z_LEAN: f64 = 1.0364;

/// The prior strength of `shrunk_rate`, in games.
pub const SHRINKAGE_K: f64 = 10.0;

/// Wilson score interval for a win rate of `wins` out of `n`, as (low, high).
/// With no games there is no information, so it is the whole of [0, 1].
pub fn wilson_interval(wins: i64, n: i64, z: f64) -> (f64, f64) {
    RateComparison::plain(wins, n, 0.0).interval(z)
}

/// A win rate and the rate it is compared with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RateComparison {
    pub rate: f64,
    pub baseline: f64,
    games: i64,
    /// How many games `rate` is worth in this comparison: `games`, unless the baseline
    /// moves with it (`items::compare_item`).
    weight: f64,
}

impl RateComparison {
    /// Against a baseline that has nothing to do with these games.
    pub fn plain(wins: i64, n: i64, baseline: f64) -> Self {
        let rate = if n == 0 { 0.0 } else { wins as f64 / n as f64 };
        RateComparison { rate, baseline, games: n, weight: n as f64 }
    }

    /// The Wilson interval of the rate.
    pub fn interval(&self, z: f64) -> (f64, f64) {
        if self.weight == 0.0 {
            return (0.0, 1.0);
        }
        let (rate, games, z2) = (self.rate, self.weight, z * z);
        let denominator = 1.0 + z2 / games;
        let center = (rate + z2 / (2.0 * games)) / denominator;
        let halfwidth = (z / denominator) * (rate * (1.0 - rate) / games + z2 / (4.0 * games * games)).sqrt();
        // With no wins the exact lower bound is 0, and with only wins the upper is 1, but
        // float rounding lands a hair off. Pin them so callers can trust them.
        let low = if rate == 0.0 { 0.0 } else { (center - halfwidth).max(0.0) };
        let high = if rate == 1.0 { 1.0 } else { (center + halfwidth).min(1.0) };
        (low, high)
    }

    /// Which side of the baseline the whole interval lies on: 1 above, -1 below, 0 neither.
    fn side(&self, z: f64) -> i8 {
        let (low, high) = self.interval(z);
        i8::from(low > self.baseline) - i8::from(high < self.baseline)
    }

    /// Whether the rate differs from its baseline at confidence level `z`.
    pub fn differs(&self, z: f64) -> bool {
        self.side(z) != 0
    }

    /// Confidence-aware call. `population` is None when the baseline is not a sample of
    /// other players, so its floor does not apply.
    ///
    /// - Below `VERDICT_FLOOR` games, or a population baseline that isn't solid
    ///   (`BaselineSize`): not enough data.
    /// - Clear when the 95% interval excludes the baseline.
    /// - Leaning when only the 70% band excludes it.
    ///
    /// The shrunk rate needs no separate look: it lies between the rate and the baseline, so
    /// it always agrees on the direction.
    pub fn verdict(&self, population: Option<BaselineSize>) -> Verdict {
        if self.games < VERDICT_FLOOR || baseline_too_small(population) {
            return Verdict::NotEnoughData;
        }
        verdict_of(self.side(Z_CLEAR), self.side(Z_LEAN))
    }
}

/// The verdict, given the side of the baseline that the 95% and the 70% interval lie on.
fn verdict_of(clear: i8, leaning: i8) -> Verdict {
    match (clear, leaning) {
        (1, _) => Verdict::ClearStrength,
        (-1, _) => Verdict::ClearWeakness,
        (_, 1) => Verdict::LeaningStrength,
        (_, -1) => Verdict::LeaningWeakness,
        _ => Verdict::NotEnoughData,
    }
}

/// Win rate shrunk toward the global rate: a Beta prior worth `k` games. The spec's
/// (wins + k*g) / (n + k*g + k*(1-g)) simplifies to this.
pub fn shrunk_rate(wins: i64, n: i64, global_rate: f64, k: f64) -> f64 {
    (wins as f64 + k * global_rate) / (n as f64 + k)
}

/// How many more games a sample of `n` needs before a verdict is possible. Possible,
/// not certain: at the floor the interval can still include the baseline.
pub fn games_to_floor(n: i64) -> i64 {
    (VERDICT_FLOOR - n).max(0)
}

/// The floor check all verdicts share. None means the baseline is not a population
/// sample, so the floor does not apply.
fn baseline_too_small(baseline: Option<BaselineSize>) -> bool {
    baseline.is_some_and(|size| !size.is_solid())
}

/// `RateComparison::verdict` for a plain win rate.
pub fn verdict(wins: i64, n: i64, global_rate: f64, population: Option<BaselineSize>) -> Verdict {
    RateComparison::plain(wins, n, global_rate).verdict(population)
}

/// The gap between two win rates, with its interval.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RateGap {
    pub gap: f64,
    pub low: f64,
    pub high: f64,
}

impl RateGap {
    /// Whether the two rates differ, whichever is higher.
    pub fn is_clear(&self) -> bool {
        self.low > 0.0 || self.high < 0.0
    }
}

/// Win rate a minus win rate b, in two separate groups of games. None when either is below
/// the floor.
///
/// The interval is Newcombe's: each side contributes the distance from its rate to the
/// Wilson bound facing the other, and the two are added as squares, as independent errors
/// are. Asking instead that the two Wilson intervals don't touch adds them plainly, which
/// is far too strict at 95% (it fires on 0.5% of splits with nothing behind them) and says
/// nothing definite at 70%.
pub fn rate_gap(wins_a: i64, n_a: i64, wins_b: i64, n_b: i64, z: f64) -> Option<RateGap> {
    if n_a.min(n_b) < VERDICT_FLOOR {
        return None;
    }
    let (rate_a, rate_b) = (wins_a as f64 / n_a as f64, wins_b as f64 / n_b as f64);
    let (low_a, high_a) = wilson_interval(wins_a, n_a, z);
    let (low_b, high_b) = wilson_interval(wins_b, n_b, z);
    let gap = rate_a - rate_b;
    Some(RateGap {
        gap,
        low: gap - (rate_a - low_a).hypot(high_b - rate_b),
        high: gap + (high_a - rate_a).hypot(rate_b - low_b),
    })
}

// ── Continuous metrics ───────────────────────────────────────────────────────
// Win rate is a proportion, so Wilson and Beta shrinkage fit it. Net worth, damage,
// KDA and the rest are continuous, where the spread is not fixed by the mean. They
// get a Student-t interval on the sample mean instead.

/// The two confidence levels the verdicts use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confidence {
    P95,
    P70,
}

// Two-sided Student-t critical values for 1 to 30 degrees of freedom (n - 1, the
// number of values free to vary once the mean is fixed). Beyond 30 they are computed.
const T_95: [f64; 30] = [
    12.706, 4.303, 3.182, 2.776, 2.571, 2.447, 2.365, 2.306, 2.262, 2.228, 2.201, 2.179, 2.160, 2.145, 2.131, 2.120,
    2.110, 2.101, 2.093, 2.086, 2.080, 2.074, 2.069, 2.064, 2.060, 2.056, 2.052, 2.048, 2.045, 2.042,
];
const T_70: [f64; 30] = [
    1.963, 1.386, 1.250, 1.190, 1.156, 1.134, 1.119, 1.108, 1.100, 1.093, 1.088, 1.083, 1.079, 1.076, 1.074, 1.071,
    1.069, 1.067, 1.066, 1.064, 1.063, 1.061, 1.060, 1.059, 1.058, 1.058, 1.057, 1.056, 1.055, 1.055,
];

fn t_critical(degrees: usize, confidence: Confidence) -> f64 {
    let (table, z) = match confidence {
        Confidence::P95 => (&T_95, Z_CLEAR),
        Confidence::P70 => (&T_70, Z_LEAN),
    };
    table.get(degrees - 1).copied().unwrap_or_else(|| t_from_z(z, degrees as f64))
}

/// The Student-t critical value from the normal one: the first two correction terms of
/// the standard series (Abramowitz & Stegun 26.7.5). Good to 0.001 above 30 degrees of
/// freedom, where plain z would still be up to 4% too small.
fn t_from_z(z: f64, degrees: f64) -> f64 {
    let first = (z.powi(3) + z) / 4.0;
    let second = (5.0 * z.powi(5) + 16.0 * z.powi(3) + 3.0 * z) / 96.0;
    z + first / degrees + second / degrees.powi(2)
}

/// A sample mean with its confidence interval.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeanInterval {
    pub mean: f64,
    pub low: f64,
    pub high: f64,
}

/// Student-t interval on a sample mean: mean +/- t(n-1) * s / sqrt(n).
///
/// It assumes the MEAN is roughly normally distributed, which the Central Limit
/// Theorem gives for these per-match metrics at the sample sizes shown. Not for win
/// rate: a 0/1 outcome is binomial, so use `wilson_interval`.
///
/// One value says nothing about spread, so its interval is all of (-inf, inf). Neither do
/// equal values: five games without a death would otherwise give a zero-width interval,
/// certainty from the least informative sample. An empty sample has no mean and gives None.
pub fn mean_interval(values: &[f64], confidence: Confidence) -> Option<MeanInterval> {
    let mean = fmean(values)?;
    let Some(spread) = stdev(values).filter(|_| values.iter().any(|value| *value != values[0])) else {
        return Some(MeanInterval { mean, low: f64::NEG_INFINITY, high: f64::INFINITY });
    };
    let n = values.len();
    let halfwidth = t_critical(n - 1, confidence) * spread / (n as f64).sqrt();
    Some(MeanInterval { mean, low: mean - halfwidth, high: mean + halfwidth })
}

/// Confidence-aware call for a continuous mean against a baseline mean: `verdict`'s
/// tiers with t-intervals. "Strength" means ABOVE the baseline; whether higher is good
/// is the caller's call (`Verdict::flipped`). A sample without any spread has an unbounded
/// interval, so it never earns one.
///
/// There is no shrinkage check: pulling a mean toward the baseline always leaves it on
/// the same side, so "shrinkage agrees on the direction" would change no verdict.
pub fn mean_verdict(values: &[f64], baseline_mean: f64, baseline: Option<BaselineSize>) -> Verdict {
    if (values.len() as i64) < VERDICT_FLOOR || baseline_too_small(baseline) {
        return Verdict::NotEnoughData;
    }
    let side = |confidence| {
        mean_interval(values, confidence).map_or(0, |i| {
            if i.low > baseline_mean {
                1
            } else if i.high < baseline_mean {
                -1
            } else {
                0
            }
        })
    };
    verdict_of(side(Confidence::P95), side(Confidence::P70))
}

/// How many standard errors a sample mean lies from its baseline. None without any spread.
pub fn mean_t(values: &[f64], baseline_mean: f64) -> Option<f64> {
    let spread = stdev(values).filter(|s| *s > 0.0)?;
    Some((fmean(values)? - baseline_mean) * (values.len() as f64).sqrt() / spread)
}

// ── Digest priority ──────────────────────────────────────────────────────────
// The improvement digest ranks gaps measured in different units. Both functions give
// the same unit-free number: how far the baseline sits from the nearest edge of the
// 95% interval, in spreads of a single game. Above 0 the interval clears the baseline.
// It only orders entries, it never makes a verdict. It is no fair contest BETWEEN
// kinds: win rates are far noisier per game, so habits outrank them almost everywhere.
// Limits: docs/data-model.md, "Digest priority".

/// Signed distance from the baseline to the interval edge facing it: positive when
/// the interval excludes the baseline, whichever side it lies on.
fn near_edge_gap(estimate: f64, low: f64, high: f64, baseline: f64) -> f64 {
    if estimate >= baseline { low - baseline } else { baseline - high }
}

/// Digest priority of a continuous metric. None without any spread to divide by.
pub fn mean_priority(values: &[f64], baseline_mean: f64) -> Option<f64> {
    let spread = stdev(values).filter(|s| *s > 0.0)?;
    let i = mean_interval(values, Confidence::P95)?;
    Some(near_edge_gap(i.mean, i.low, i.high, baseline_mean) / spread)
}

/// Digest priority of a win rate, over the spread of one game at the baseline rate.
/// None with no games, or with a baseline of exactly 0 or 1.
pub fn rate_priority(wins: i64, n: i64, global_rate: f64) -> Option<f64> {
    let spread = (global_rate * (1.0 - global_rate)).sqrt();
    if n == 0 || spread == 0.0 {
        return None;
    }
    let (low, high) = wilson_interval(wins, n, Z_CLEAR);
    Some(near_edge_gap(wins as f64 / n as f64, low, high, global_rate) / spread)
}
