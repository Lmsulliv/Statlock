//! Continuous metrics per hero and overall: Performance and Laning.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde::Serialize;
use stats::num::round_to;
use stats::{Confidence, Verdict, VerdictReason};

use super::common::{METRIC_DP, empty_reason, games_needed, round_rate, thin_reason};
use super::scoping::resolved;
use crate::queries::metrics::{LANING_METRICS, MetricBaseline, MetricDef, MetricMeans, MetricRow, PERF_METRICS};
use crate::scope::Scope;
use crate::{Ctx, Result, queries};

/// A hero with its name and icon. All three are None on a row pooled over heroes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct HeroRef {
    pub hero_id: Option<i64>,
    pub hero_name: Option<String>,
    pub hero_image_url: Option<String>,
}

/// One metric's sample, its 95% interval and its comparison with the population.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MetricFields {
    /// The metric's own sample: matches where its value is known.
    pub games: i64,
    pub mean: Option<f64>,
    /// None as well when the interval is infinite, with a single game.
    pub ci_low: Option<f64>,
    pub ci_high: Option<f64>,
    pub baseline_mean: Option<f64>,
    pub baseline_games: i64,
    pub delta: Option<f64>,
    /// Good or bad, not above or below: it already accounts for the direction.
    pub verdict: Verdict,
    pub verdict_reason: Option<VerdictReason>,
    /// The improvement digest's sort key.
    pub priority: Option<f64>,
    pub games_needed: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MetricEntry {
    pub key: &'static str,
    pub label: &'static str,
    pub higher_is_better: bool,
    #[serde(flatten)]
    pub fields: MetricFields,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RowScope {
    Overall,
    Hero,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MetricsRow {
    pub scope: RowScope,
    #[serde(flatten)]
    pub hero: HeroRef,
    /// Matches, whichever metrics they know.
    pub games: i64,
    pub metrics: Vec<MetricEntry>,
}

/// JSON can't carry the infinite bounds of a one-game interval, so they become None.
pub fn round_bound(bound: f64) -> Option<f64> {
    bound.is_finite().then(|| round_to(bound, METRIC_DP))
}

/// The continuous counterpart of `stat_fields`. `baseline_mean` over `baseline_games` is
/// always a population sample, so a thin one withholds the verdict. Without one the
/// fields are personal-only, with `empty_reason` saying why.
pub fn metric_fields(
    values: &[f64],
    baseline_mean: Option<f64>,
    baseline_games: i64,
    higher_is_better: bool,
    empty_reason: Option<VerdictReason>,
) -> MetricFields {
    let interval = stats::mean_interval(values, Confidence::P95);
    let mut fields = MetricFields {
        games: values.len() as i64,
        mean: interval.map(|i| round_to(i.mean, METRIC_DP)),
        ci_low: interval.and_then(|i| round_bound(i.low)),
        ci_high: interval.and_then(|i| round_bound(i.high)),
        baseline_mean: None,
        baseline_games: 0,
        delta: None,
        verdict: Verdict::NotEnoughData,
        verdict_reason: empty_reason,
        priority: None,
        games_needed: None,
    };
    let Some(baseline_mean) = baseline_mean.filter(|_| baseline_games > 0) else { return fields };

    let verdict = stats::mean_verdict(values, baseline_mean, Some(baseline_games));
    fields.baseline_mean = Some(round_to(baseline_mean, METRIC_DP));
    fields.baseline_games = baseline_games;
    fields.delta = interval.map(|i| round_to(i.mean - baseline_mean, METRIC_DP));
    fields.verdict = if higher_is_better { verdict } else { verdict.flipped() };
    fields.verdict_reason = thin_reason(baseline_games);
    fields.priority = stats::mean_priority(values, baseline_mean).map(round_rate);
    fields.games_needed = games_needed(fields.games, baseline_games);
    fields
}

/// The matches of one row: how many, and each metric's known values.
struct Sample {
    games: i64,
    values: Vec<Vec<f64>>,
}

impl Sample {
    fn new(metrics: usize) -> Self {
        Sample { games: 0, values: vec![Vec::new(); metrics] }
    }

    fn add(&mut self, row: &MetricRow) {
        self.games += 1;
        for (known, value) in self.values.iter_mut().zip(&row.values) {
            known.extend(value);
        }
    }

    fn into_row(
        self,
        metrics: &[MetricDef],
        scope: RowScope,
        hero: HeroRef,
        baseline: Option<&MetricMeans>,
        empty_reason: Option<VerdictReason>,
    ) -> MetricsRow {
        let entries = metrics.iter().zip(&self.values).enumerate().map(|(i, (metric, values))| {
            let mean = baseline.and_then(|b| b.means[i]);
            let games = baseline.map_or(0, |b| b.games);
            MetricEntry {
                key: metric.key,
                label: metric.label,
                higher_is_better: metric.higher_is_better,
                fields: metric_fields(values, mean, games, metric.higher_is_better, empty_reason),
            }
        });
        MetricsRow { scope, hero, games: self.games, metrics: entries.collect() }
    }
}

/// The rows of a continuous-metric screen: the overall one, then the heroes A to Z. The
/// screens differ only in their metrics and their baseline.
fn continuous_rows(
    ctx: &Ctx<'_>,
    scope: &Scope,
    metrics: &[MetricDef],
    personal: &[MetricRow],
    load_baseline: impl FnOnce(&[i64]) -> Result<Arc<MetricBaseline>>,
) -> Result<Vec<MetricsRow>> {
    let mut overall = Sample::new(metrics.len());
    let mut by_hero: BTreeMap<i64, Sample> = BTreeMap::new();
    for row in personal {
        overall.add(row);
        by_hero.entry(row.hero_id).or_insert_with(|| Sample::new(metrics.len())).add(row);
    }
    let played: Vec<i64> = by_hero.keys().copied().collect();
    let baseline = load_baseline(&played)?;
    let empty = empty_reason(scope);

    let mut rows = Vec::new();
    if overall.games > 0 {
        rows.push(overall.into_row(metrics, RowScope::Overall, HeroRef::default(), baseline.overall.as_ref(), empty));
    }
    let names = queries::hero_names(ctx.conn)?;
    let images = queries::hero_images(ctx.conn)?;
    let mut heroes: Vec<(String, i64, Sample)> =
        by_hero.into_iter().map(|(id, sample)| (queries::name_or_id(&names, id), id, sample)).collect();
    heroes.sort_by_cached_key(|(name, ..)| name.to_lowercase());
    for (name, id, sample) in heroes {
        let hero = HeroRef { hero_id: Some(id), hero_name: Some(name), hero_image_url: image_of(&images, id) };
        rows.push(sample.into_row(metrics, RowScope::Hero, hero, baseline.by_hero.get(&id), empty));
    }
    Ok(rows)
}

pub fn image_of(images: &HashMap<i64, Option<String>>, id: i64) -> Option<String> {
    images.get(&id).cloned().flatten()
}

// ── Cached population baselines ──────────────────────────────────────────────

/// The key of a live baseline: every scope field its query filters on. The account is
/// one of them, because the baseline excludes it.
pub fn live_baseline_key(kind: &str, scope: &Scope, my_hero_ids: &[i64]) -> String {
    format!(
        "{kind} {:?} {:?} {:?} {:?} {my_hero_ids:?}",
        scope.account_id,
        scope.game_mode,
        scope.baseline_era_ids(),
        scope.baseline_badges()
    )
}

pub fn cached_baseline_performance(ctx: &Ctx<'_>, scope: &Scope, my_hero_ids: &[i64]) -> Result<Arc<MetricBaseline>> {
    ctx.caches.live.get_or_load(ctx.conn, live_baseline_key("perf", scope, my_hero_ids), || {
        Ok(queries::metrics::baseline_performance(ctx.conn, scope, my_hero_ids)?)
    })
}

pub fn cached_baseline_laning(ctx: &Ctx<'_>, scope: &Scope, my_hero_ids: &[i64]) -> Result<Arc<MetricBaseline>> {
    ctx.caches.live.get_or_load(ctx.conn, live_baseline_key("laning", scope, my_hero_ids), || {
        Ok(queries::metrics::baseline_laning(ctx.conn, scope, my_hero_ids)?)
    })
}

// ── The two screens ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Performance {
    /// Some of the matches are only known from a summary.
    pub provisional: bool,
    pub rows: Vec<MetricsRow>,
}

/// Every performance metric per hero and overall, against the live population.
pub fn performance(ctx: &Ctx<'_>, scope: &Scope) -> Result<Performance> {
    let Some(scope) = resolved(ctx, scope)? else { return Ok(Performance::default()) };
    let personal = queries::metrics::personal_performance(ctx.conn, &scope)?;
    let rows = continuous_rows(ctx, &scope, &PERF_METRICS, &personal, |played| {
        cached_baseline_performance(ctx, &scope, played)
    })?;
    Ok(Performance { provisional: personal.iter().any(|row| row.provisional), rows })
}

/// The same report for the lane-end mark.
pub fn laning(ctx: &Ctx<'_>, scope: &Scope) -> Result<Vec<MetricsRow>> {
    let Some(scope) = resolved(ctx, scope)? else { return Ok(Vec::new()) };
    let personal = queries::metrics::personal_laning(ctx.conn, &scope)?;
    continuous_rows(ctx, &scope, &*LANING_METRICS, &personal, |played| cached_baseline_laning(ctx, &scope, played))
}
