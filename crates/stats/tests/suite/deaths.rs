//! Death binning, labels and the zero-filled samples per game.

use stats::Verdict;
use stats::deaths::{
    DEATH_TIMELINE_CAP_MIN as CAP, TimelineBin, bin_label, build_timeline, minute_bin, no_deaths_bound,
    no_deaths_verdict,
};

fn timeline(games: i64, deaths: &[(i64, i64)], baseline: &[(i64, i64)], baseline_games: i64) -> Vec<TimelineBin> {
    let per_game = baseline.iter().map(|(minute, deaths)| (*minute, *deaths as f64 / baseline_games as f64)).collect();
    build_timeline(games, deaths, (baseline_games > 0).then_some(&per_game), CAP)
}

fn sorted_counts(bin: &TimelineBin) -> Vec<f64> {
    let mut counts = bin.per_game_counts.clone();
    counts.sort_by(f64::total_cmp);
    counts
}

#[test]
fn seconds_floor_into_minutes_up_to_the_cap() {
    let cases = [(0, 0), (59, 0), (60, 1), (125, 2), (CAP * 60 - 1, CAP - 1), (CAP * 60, CAP), (CAP * 60 + 5000, CAP)];
    for (seconds, minute) in cases {
        assert_eq!(minute_bin(seconds, CAP), minute, "{seconds} s");
    }
}

#[test]
fn labels_read_as_a_minute_range_and_an_open_tail() {
    assert_eq!(bin_label(0, CAP), "0-1m");
    assert_eq!(bin_label(12, CAP), "12-13m");
    assert_eq!(bin_label(CAP, CAP), "30m+");
}

#[test]
fn every_game_without_a_death_counts_as_a_zero() {
    // Four games; the player died twice in minute 2 of the same one.
    let bins = timeline(4, &[(10, 130), (10, 140)], &[], 0);
    assert_eq!(bins[2].deaths, 2);
    assert_eq!(sorted_counts(&bins[2]), [0.0, 0.0, 0.0, 2.0]);
    assert_eq!(sorted_counts(&bins[0]), [0.0; 4]);
}

#[test]
fn deaths_in_different_games_stay_separate() {
    let bins = timeline(3, &[(1, 130), (2, 130)], &[], 0);
    assert_eq!(sorted_counts(&bins[2]), [0.0, 1.0, 1.0]);
}

#[test]
fn the_axis_runs_to_the_last_bin_either_side_has() {
    let minutes = |bins: Vec<TimelineBin>| bins.iter().map(|b| b.minute).collect::<Vec<_>>();
    assert_eq!(minutes(timeline(2, &[(1, 130)], &[(5, 4)], 8)), [0, 1, 2, 3, 4, 5]);
    assert_eq!(minutes(timeline(2, &[(1, 330)], &[(1, 4)], 8)), [0, 1, 2, 3, 4, 5]);
}

#[test]
fn nobody_dying_leaves_one_empty_bin() {
    let bins = timeline(2, &[], &[], 0);
    assert_eq!((bins.len(), bins[0].deaths, sorted_counts(&bins[0])), (1, 0, vec![0.0; 2]));
    assert!(timeline(0, &[], &[], 0)[0].per_game_counts.is_empty());
}

#[test]
fn the_baseline_mean_is_population_deaths_per_game() {
    let bins = timeline(2, &[(1, 130)], &[(2, 6)], 4);
    assert_eq!(bins[2].baseline_mean, Some(1.5));
    // Nobody in the population died here, which is a real 0 and not "no population".
    assert_eq!(bins[0].baseline_mean, Some(0.0));
}

#[test]
fn no_population_means_no_baseline() {
    assert!(timeline(2, &[(1, 130)], &[], 0).iter().all(|b| b.baseline_mean.is_none()));
}

#[test]
fn the_population_tail_folds_into_the_capped_bin() {
    let bins = timeline(1, &[], &[(CAP, 2), (CAP + 4, 3), (CAP + 50, 5)], 10);
    let last = bins.last().unwrap();
    assert_eq!((last.minute, last.baseline_mean), (CAP, Some(1.0)));
}

/// 0.975 = 1 - e^(-r * n) gives r = 3.689 / n: 0.0738 deaths a game after 50 clean ones.
#[test]
fn clean_games_are_evidence_in_proportion_to_their_number() {
    assert!(crate::within(no_deaths_bound(50), 0.0738, 1e-4));
    assert_eq!(no_deaths_bound(0), f64::INFINITY);
    let call = |games, baseline| no_deaths_verdict(games, baseline, 1_000.into());
    assert_eq!(call(50, 0.08), Verdict::ClearWeakness);
    assert_eq!(call(50, 0.05), Verdict::LeaningWeakness); // 1.897 / 50 = 0.038
    assert_eq!(call(50, 0.03), Verdict::NotEnoughData);
    assert_eq!(call(50, 0.0), Verdict::NotEnoughData);
    // The audit's case: 7 clean games said "clear strength" about 14 minutes.
    assert_eq!(call(7, 0.2), Verdict::NotEnoughData);
}

#[test]
fn clean_games_need_both_floors() {
    assert_eq!(no_deaths_verdict(4, 5.0, 1_000.into()), Verdict::NotEnoughData);
    assert_eq!(no_deaths_verdict(500, 0.5, 29.into()), Verdict::NotEnoughData);
}
