//! Death timing: put a player's deaths into game-minute bins, with a zero for every
//! game that had none, ready for `mean_interval` and `mean_verdict`. The binning is
//! here so the personal and population sides can't disagree on a minute boundary.

use std::collections::{BTreeMap, HashMap};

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
    pub baseline_games: i64,
}

/// Bin a player's deaths, given as (match_id, game_time_s), over `game_count` scoped
/// games. `baseline_deaths_by_minute` is the population's death total per uncapped
/// minute over `baseline_games` player-games. The bins run from 0 to the last one with
/// a death on either side.
pub fn build_timeline(
    game_count: i64,
    death_times: &[(i64, i64)],
    baseline_deaths_by_minute: &HashMap<i64, i64>,
    baseline_games: i64,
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

    let mut baseline_by_bin: BTreeMap<i64, i64> = BTreeMap::new();
    for (&minute, &deaths) in baseline_deaths_by_minute {
        *baseline_by_bin.entry(minute.min(cap)).or_default() += deaths;
    }

    let last = |bins: Option<&i64>| bins.copied().unwrap_or(0);
    let max_bin = last(counts_by_bin.keys().last()).max(last(baseline_by_bin.keys().last())).max(0);
    (0..=max_bin)
        .map(|minute| {
            let nonzero = counts_by_bin.get(&minute).map(Vec::as_slice).unwrap_or_default();
            let mut per_game_counts: Vec<f64> = nonzero.iter().map(|n| *n as f64).collect();
            per_game_counts.resize(nonzero.len().max(game_count.max(0) as usize), 0.0);
            let baseline_deaths = baseline_by_bin.get(&minute).copied().unwrap_or(0);
            TimelineBin {
                minute,
                label: bin_label(minute, cap),
                deaths: nonzero.iter().sum(),
                per_game_counts,
                baseline_mean: (baseline_games != 0).then_some(baseline_deaths as f64 / baseline_games as f64),
                baseline_games,
            }
        })
        .collect()
}
