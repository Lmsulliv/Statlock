//! Performance over time.

use serde::Serialize;
use stats::num::round_to;
use stats::trends::{
    Granularity, TRENDS_WINDOW_DEFAULT, TRENDS_WINDOW_MAX, TrendBucket, bucket_by_calendar, rolling_windows,
};
use stats::{Confidence, VERDICT_FLOOR, Verdict, VerdictReason, Z_CLEAR};
use tracker::modes::reports;

use super::common::{Baseline, METRIC_DP, empty_reason, round_rate, stat_fields};
use super::metrics::{cached_baseline_performance, metric_fields, round_bound};
use super::scoping::resolved;
use crate::queries::metrics::{PERF_METRICS, SeriesRow, performance_series};
use crate::scope::Scope;
use crate::{Ctx, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrendMode {
    /// A moving average over the last `window_games` matches.
    Rolling,
    /// One point per week or month.
    Calendar,
}

/// One point of a series. Below the verdict floor `enough_data` is false.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrendPoint {
    pub label: String,
    pub n: i64,
    pub value: Option<f64>,
    pub ci_low: Option<f64>,
    pub ci_high: Option<f64>,
    pub enough_data: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrendMetric {
    pub key: &'static str,
    pub label: &'static str,
    pub higher_is_better: bool,
    /// False when the game mode never measures the stat, so the page can say so instead
    /// of showing a gap that looks like missing data.
    pub tracked: bool,
    pub baseline: Option<f64>,
    pub baseline_games: i64,
    /// The call on the latest point that has a value, good or bad like Performance's.
    pub verdict: Verdict,
    pub verdict_reason: Option<VerdictReason>,
    pub points: Vec<TrendPoint>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Trends {
    pub mode: TrendMode,
    pub granularity: &'static str,
    pub window_games: i64,
    pub provisional: bool,
    pub metrics: Vec<TrendMetric>,
}

/// (wins, games) of a set of matches.
fn record<'a>(rows: impl IntoIterator<Item = &'a SeriesRow>) -> (i64, i64) {
    rows.into_iter().fold((0, 0), |(wins, n), row| (wins + i64::from(row.won), n + 1))
}

/// The values of one metric in a bucket, without the matches where it is unknown.
fn known_values(bucket: &TrendBucket<'_, SeriesRow>, metric: usize) -> Vec<f64> {
    bucket.items.iter().filter_map(|row| row.values[metric]).collect()
}

fn winrate_point(bucket: &TrendBucket<'_, SeriesRow>) -> TrendPoint {
    let (wins, n) = record(bucket.items.iter().copied());
    let (low, high) = stats::wilson_interval(wins, n, Z_CLEAR);
    TrendPoint {
        label: bucket.label.clone(),
        n,
        value: (n > 0).then(|| round_rate(wins as f64 / n as f64)),
        ci_low: Some(round_rate(low)),
        ci_high: Some(round_rate(high)),
        enough_data: n >= VERDICT_FLOOR,
    }
}

/// `n` counts only the matches where this metric is known.
fn metric_point(bucket: &TrendBucket<'_, SeriesRow>, metric: usize) -> TrendPoint {
    let values = known_values(bucket, metric);
    let interval = stats::mean_interval(&values, Confidence::P95);
    let n = values.len() as i64;
    TrendPoint {
        label: bucket.label.clone(),
        n,
        value: interval.map(|i| round_to(i.mean, METRIC_DP)),
        ci_low: interval.and_then(|i| round_bound(i.low)),
        ci_high: interval.and_then(|i| round_bound(i.high)),
        enough_data: n >= VERDICT_FLOOR,
    }
}

/// Win rate and every performance metric as series, oldest first. Win rate is drawn
/// against the account's own overall rate, the metrics against the live population.
///
/// An unknown mode or granularity, or a window below one game, means the default, and a
/// window above the maximum means the maximum. The response says which was used.
pub fn trends(
    ctx: &Ctx<'_>,
    scope: &Scope,
    mode: &str,
    granularity: &str,
    window_games: i64,
    hero_id: Option<i64>,
) -> Result<Trends> {
    let mode = if mode == "calendar" { TrendMode::Calendar } else { TrendMode::Rolling };
    let granularity = Granularity::parse(granularity).unwrap_or(Granularity::Week);
    let window_games = if window_games < 1 { TRENDS_WINDOW_DEFAULT } else { window_games.min(TRENDS_WINDOW_MAX) };
    let mut out =
        Trends { mode, granularity: granularity.as_str(), window_games, provisional: false, metrics: Vec::new() };

    let Some(scope) = resolved(ctx, scope)? else { return Ok(out) };
    let series = performance_series(ctx.conn, &scope, hero_id)?;
    if series.is_empty() {
        return Ok(out);
    }
    let buckets = match mode {
        TrendMode::Calendar => bucket_by_calendar(&series, granularity),
        TrendMode::Rolling => rolling_windows(&series, usize::try_from(window_games).unwrap_or(usize::MAX)),
    };

    let mut played: Vec<i64> = series.iter().map(|row| row.hero_id).collect();
    played.sort_unstable();
    played.dedup();
    let baseline = cached_baseline_performance(ctx, &scope, &played)?;

    let (wins, games) = record(&series);
    let (latest_wins, latest_games) = buckets.last().map_or((0, 0), |bucket| record(bucket.items.iter().copied()));
    let winrate = stat_fields(latest_wins, latest_games, wins, games, Baseline::Own);
    out.provisional = series.iter().any(|row| row.provisional);
    out.metrics.push(TrendMetric {
        key: "win_rate",
        label: "Win rate",
        higher_is_better: true,
        tracked: true,
        baseline: Some(round_rate(wins as f64 / games as f64)),
        baseline_games: games,
        verdict: winrate.verdict,
        verdict_reason: winrate.verdict_reason,
        points: buckets.iter().map(winrate_point).collect(),
    });
    for (i, metric) in PERF_METRICS.iter().enumerate() {
        let mean = baseline.overall.as_ref().and_then(|overall| overall.means[i].map(|mean| (mean, overall.games)));
        let baseline_games = mean.map_or(0, |(_, games)| games);
        let latest = buckets.iter().rev().map(|bucket| known_values(bucket, i)).find(|values| !values.is_empty());
        let judged = metric_fields(
            &latest.unwrap_or_default(),
            mean.map(|(mean, _)| mean),
            baseline_games,
            metric.higher_is_better,
            empty_reason(&scope),
        );
        out.metrics.push(TrendMetric {
            key: metric.key,
            label: metric.label,
            higher_is_better: metric.higher_is_better,
            tracked: reports(Some(&scope.game_mode), metric.key),
            baseline: mean.map(|(mean, _)| round_to(mean, METRIC_DP)),
            baseline_games,
            verdict: judged.verdict,
            verdict_reason: judged.verdict_reason,
            points: buckets.iter().map(|bucket| metric_point(bucket, i)).collect(),
        });
    }
    Ok(out)
}
