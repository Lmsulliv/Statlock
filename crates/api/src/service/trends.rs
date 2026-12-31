//! Performance over time.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use stats::num::{fmean, round_to};
use stats::trends::{
    Granularity, TRENDS_WINDOW_DEFAULT, TRENDS_WINDOW_MAX, TrendBucket, bucket_by_calendar, rolling_windows,
};
use stats::{Confidence, VERDICT_FLOOR, Verdict, VerdictReason, Z_CLEAR};
use tracker::modes::reports;

use super::common::{METRIC_DP, StatFields, empty_reason, round_rate};
use super::metrics::{MatchedSample, cached_baseline_performance, round_bound};
use super::scoping::resolved;
use crate::queries::field::{HeroCell, MetricField};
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
    /// What the field averages on the heroes and in the eras of this point's games, so the
    /// line moves when the player's heroes or the game change.
    pub baseline: Option<f64>,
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
    /// The latest point's own baseline, and its size.
    pub baseline: Option<f64>,
    pub baseline_games: i64,
    pub baseline_players: Option<i64>,
    /// Games on heroes that nobody else played here, which are in neither line.
    pub left_out_games: i64,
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

/// The known values of one metric, and what each game is compared with.
struct Compared<'a> {
    metric: usize,
    /// The field's mean in each cell the player has, for those that have one.
    expected: BTreeMap<HeroCell, f64>,
    field: MetricField<'a>,
}

impl<'a> Compared<'a> {
    fn new(series: &[SeriesRow], field: MetricField<'a>, metric: usize) -> Self {
        let cells: BTreeSet<HeroCell> =
            series.iter().filter(|row| row.values[metric].is_some()).map(|row| row.cell).collect();
        let mean = |cell| Some((cell, field.matched(&BTreeMap::from([(cell, 1)]))?.mean));
        Compared { metric, expected: cells.into_iter().filter_map(mean).collect(), field }
    }

    /// The bucket's games that count. Those on a hero without a baseline don't, unless no
    /// hero has one.
    fn known(&self, bucket: &TrendBucket<'_, SeriesRow>) -> Vec<(HeroCell, f64)> {
        let counts = |cell: &HeroCell| self.expected.is_empty() || self.expected.contains_key(cell);
        let known = bucket.items.iter().filter_map(|row| Some((row.cell, row.values[self.metric]?)));
        known.filter(|(cell, _)| counts(cell)).collect()
    }

    fn point(&self, bucket: &TrendBucket<'_, SeriesRow>) -> TrendPoint {
        let known = self.known(bucket);
        let values: Vec<f64> = known.iter().map(|(_, value)| *value).collect();
        // The mean of what each game is compared with is the bucket's matched baseline.
        let expected: Option<Vec<f64>> = known.iter().map(|(cell, _)| self.expected.get(cell).copied()).collect();
        let interval = stats::mean_interval(&values, Confidence::P95);
        let n = values.len() as i64;
        TrendPoint {
            label: bucket.label.clone(),
            n,
            value: interval.map(|i| round_to(i.mean, METRIC_DP)),
            ci_low: interval.and_then(|i| round_bound(i.low)),
            ci_high: interval.and_then(|i| round_bound(i.high)),
            baseline: expected.and_then(|expected| fmean(&expected)).map(|mean| round_to(mean, METRIC_DP)),
            enough_data: n >= VERDICT_FLOOR,
        }
    }
}

fn winrate_point(bucket: &TrendBucket<'_, SeriesRow>, own_rate: f64) -> TrendPoint {
    let (wins, n) = record(bucket.items.iter().copied());
    let (low, high) = stats::wilson_interval(wins, n, Z_CLEAR);
    TrendPoint {
        label: bucket.label.clone(),
        n,
        value: (n > 0).then(|| round_rate(wins as f64 / n as f64)),
        ci_low: Some(round_rate(low)),
        ci_high: Some(round_rate(high)),
        baseline: Some(round_rate(own_rate)),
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

    let baseline = cached_baseline_performance(ctx, &scope)?;

    let (wins, games) = record(&series);
    let (latest_wins, latest_games) = buckets.last().map_or((0, 0), |bucket| record(bucket.items.iter().copied()));
    let winrate = StatFields::against_own(latest_wins, latest_games, wins, games);
    let own_rate = wins as f64 / games as f64;
    out.provisional = series.iter().any(|row| row.provisional);
    out.metrics.push(TrendMetric {
        key: "win_rate",
        label: "Win rate",
        higher_is_better: true,
        tracked: true,
        baseline: Some(round_rate(own_rate)),
        baseline_games: games,
        baseline_players: None,
        left_out_games: 0,
        verdict: winrate.verdict,
        verdict_reason: winrate.verdict_reason,
        points: buckets.iter().map(|bucket| winrate_point(bucket, own_rate)).collect(),
    });
    for (i, metric) in PERF_METRICS.iter().enumerate() {
        let compared = Compared::new(&series, baseline.metric(i), i);
        let latest = buckets.iter().rev().map(|bucket| compared.known(bucket)).find(|known| !known.is_empty());
        let judged = MatchedSample::new(&latest.unwrap_or_default(), &compared.field)
            .fields(metric.higher_is_better, empty_reason(&scope));
        let known = series.iter().filter(|row| row.values[i].is_some());
        let without = known.filter(|row| !compared.expected.contains_key(&row.cell)).count() as i64;
        out.metrics.push(TrendMetric {
            key: metric.key,
            label: metric.label,
            higher_is_better: metric.higher_is_better,
            tracked: reports(Some(&scope.game_mode), metric.key),
            baseline: judged.baseline_mean,
            baseline_games: judged.baseline_games,
            baseline_players: judged.baseline_players,
            left_out_games: if compared.expected.is_empty() { 0 } else { without },
            verdict: judged.verdict,
            verdict_reason: judged.verdict_reason,
            points: buckets.iter().map(|bucket| compared.point(bucket)).collect(),
        });
    }
    Ok(out)
}
