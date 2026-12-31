//! Death timing: put a player's deaths into game-minute bins, with a zero for every
//! game that had none, ready for `mean_interval` and `mean_verdict`. The binning is
//! here so the personal and population sides can't disagree on a minute boundary.

use std::collections::{BTreeMap, HashMap};

use crate::mix::BaselineSize;
use crate::num::fsum;
use crate::{VERDICT_FLOOR, Verdict};

/// Minutes from here on fold into one last bin. Late deaths are sparse, and without a
/// cap the axis trails off into many bins of one or two.
pub const DEATH_TIMELINE_CAP_MIN: i64 = 30;

/// The game-minute bin of a death, capped.
pub fn minute_bin(game_time_s: i64, cap: i64) -> i64 {
    game_time_s.div_euclid(60).min(cap)
}

/// "12-13m", or "30m+" at the cap.
pub fn bin_label(minute: i64, cap: i64) -> String {
    if minute >= cap { format!("{cap}m+") } else { format!("{minute}-{}m", minute + 1) }
}

/// One minute bin.
#[derive(Debug, Clone, PartialEq)]
pub struct TimelineBin {
    pub minute: i64,
    pub label: String,
    pub deaths: i64,
    /// Deaths in this bin for every scoped game, zeros included: without them the mean
    /// would be too high.
    pub per_game_counts: Vec<f64>,
    /// Population deaths per game, or None without a population.
    pub baseline_mean: Option<f64>,
}

/// Bin a player's deaths, given as (match_id, game_time_s), over `game_count` scoped
/// games. `baseline` is the population's deaths per game in each uncapped minute. The bins run from 0 to the last one with
/// a death on either side.
pub fn build_timeline(
    game_count: i64,
    death_times: &[(i64, i64)],
    baseline: Option<&HashMap<i64, f64>>,
    cap: i64,
) -> Vec<TimelineBin> {
    let mut per_match: BTreeMap<(i64, i64), i64> = BTreeMap::new();
    for &(match_id, game_time_s) in death_times {
        *per_match.entry((minute_bin(game_time_s, cap), match_id)).or_default() += 1;
    }
    let mut counts_by_bin: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
    for ((bin, _), deaths) in per_match {
        counts_by_bin.entry(bin).or_default().push(deaths);
    }

    let mut baseline_by_bin: BTreeMap<i64, Vec<f64>> = BTreeMap::new();
    for (&minute, &deaths) in baseline.into_iter().flatten().filter(|(_, deaths)| **deaths > 0.0) {
        baseline_by_bin.entry(minute.min(cap)).or_default().push(deaths);
    }

    let last = |bins: Option<&i64>| bins.copied().unwrap_or(0);
    let max_bin = last(counts_by_bin.keys().last()).max(last(baseline_by_bin.keys().last())).max(0);
    (0..=max_bin)
        .map(|minute| {
            let nonzero = counts_by_bin.get(&minute).map(Vec::as_slice).unwrap_or_default();
            let mut per_game_counts: Vec<f64> = nonzero.iter().map(|n| *n as f64).collect();
            per_game_counts.resize(nonzero.len().max(game_count.max(0) as usize), 0.0);
            let baseline_deaths = baseline_by_bin.get(&minute).map(Vec::as_slice).unwrap_or_default();
            TimelineBin {
                minute,
                label: bin_label(minute, cap),
                deaths: nonzero.iter().sum(),
                per_game_counts,
                baseline_mean: baseline.map(|_| fsum(baseline_deaths.iter().copied())),
            }
        })
        .collect()
}

/// The most deaths per game that a run of games without one still allows, at 95% and 70%.
/// Exact Poisson bounds for a count of 0 (rare events at a steady rate): at a rate of r a
/// game, n games stay clean with chance e^(-r*n). These are the r*n where that chance is
/// 2.5% and 15%, the tail each two-sided band leaves on one side.
const NO_DEATHS_95: f64 = 3.6889;
const NO_DEATHS_70: f64 = 1.8971;

/// The upper 95% bound on deaths per game after `games` games without one in a minute.
pub fn no_deaths_bound(games: i64) -> f64 {
    if games > 0 { NO_DEATHS_95 / games as f64 } else { f64::INFINITY }
}

/// The verdict on a minute in which the player never died. `mean_verdict` can't give one,
/// because equal values have no spread to measure, but the number of clean games is
/// evidence by itself. The direction is `mean_verdict`'s: fewer deaths is a "weakness" until
/// the caller flips it.
///
/// Only for single minutes. The open last bin adds up many minutes that most games never
/// reach, and there a game without a death is likelier than its average suggests.
pub fn no_deaths_verdict(games: i64, baseline_mean: f64, baseline: BaselineSize) -> Verdict {
    if games < VERDICT_FLOOR || !baseline.is_solid() {
        Verdict::NotEnoughData
    } else if baseline_mean > NO_DEATHS_95 / games as f64 {
        Verdict::ClearWeakness
    } else if baseline_mean > NO_DEATHS_70 / games as f64 {
        Verdict::LeaningWeakness
    } else {
        Verdict::NotEnoughData
    }
}
