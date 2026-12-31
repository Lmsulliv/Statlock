//! Continuous metrics per hero and overall: Performance and Laning.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde::Serialize;
use stats::mix::BaselineSize;
use stats::num::round_to;
use stats::{Confidence, Verdict, VerdictReason};

use super::common::{METRIC_DP, empty_reason, games_needed, round_rate};
use super::scoping::resolved;
use crate::queries::field::{HeroCell, Matched, MetricBaseline, MetricField, count_cells};
use crate::queries::metrics::{LANING_METRICS, MetricDef, MetricRow, PERF_METRICS};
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
    /// The field's mean, weighted to the player's own heroes and eras (`stats::mix`).
    pub baseline_mean: Option<f64>,
    /// What that baseline is worth in games, and in equal players.
    pub baseline_games: i64,
    pub baseline_players: Option<i64>,
    pub delta: Option<f64>,
    /// Good or bad, not above or below: it already accounts for the direction.
    pub verdict: Verdict,
    pub verdict_reason: Option<VerdictReason>,
    /// The improvement digest's sort key.
    pub priority: Option<f64>,
    pub games_needed: Option<i64>,
    /// Games on heroes that nobody else played here. They have nothing to be compared with,
    /// so they are in neither mean.
    pub left_out_games: i64,
    /// For judging the metric again among many others (`stats::family`).
    #[serde(skip)]
    pub t: Option<f64>,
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

/// The continuous counterpart of `StatFields`. The baseline is always a population sample,
/// so a thin one withholds the verdict. Without one the fields are personal-only, with
/// `empty_reason` saying why.
pub fn metric_fields(
    values: &[f64],
    baseline: Option<(f64, BaselineSize)>,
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
        baseline_players: None,
        delta: None,
        verdict: Verdict::NotEnoughData,
        verdict_reason: empty_reason,
        priority: None,
        games_needed: None,
        left_out_games: 0,
        t: None,
    };
    let Some((baseline_mean, size)) = baseline else { return fields };

    let verdict = stats::mean_verdict(values, baseline_mean, Some(size));
    fields.baseline_mean = Some(round_to(baseline_mean, METRIC_DP));
    fields.baseline_games = size.games;
    fields.baseline_players = size.players;
    fields.delta = interval.map(|i| round_to(i.mean - baseline_mean, METRIC_DP));
    fields.verdict = if higher_is_better { verdict } else { verdict.flipped() };
    fields.verdict_reason = size.thin_reason();
    fields.priority = stats::mean_priority(values, baseline_mean).map(round_rate);
    fields.games_needed = games_needed(fields.games, size);
    fields.t = stats::mean_t(values, baseline_mean);
    fields
}

/// The games on both sides of one comparison: the player's values and the baseline matched
/// to them. Values on heroes without a baseline are dropped, unless that is all of them.
pub struct MatchedSample {
    pub values: Vec<f64>,
    pub matched: Option<Matched>,
    pub left_out: i64,
}

impl MatchedSample {
    pub fn new(known: &[(HeroCell, f64)], field: &MetricField<'_>) -> Self {
        let matched = field.matched(&count_cells(known.iter().map(|(cell, _)| *cell)));
        let compared = |cell: &HeroCell| matched.as_ref().is_none_or(|matched| matched.covers(cell.group));
        let values: Vec<f64> = known.iter().filter(|(cell, _)| compared(cell)).map(|(_, value)| *value).collect();
        MatchedSample { left_out: (known.len() - values.len()) as i64, values, matched }
    }

    pub fn fields(&self, higher_is_better: bool, empty_reason: Option<VerdictReason>) -> MetricFields {
        let baseline = self.matched.as_ref().map(|matched| (matched.mean, matched.size));
        let fields = metric_fields(&self.values, baseline, higher_is_better, empty_reason);
        MetricFields { left_out_games: self.left_out, ..fields }
    }
}

/// The matches of one row: how many, and each metric's known values.
struct Sample {
    games: i64,
    values: Vec<Vec<(HeroCell, f64)>>,
}

impl Sample {
    fn new(metrics: usize) -> Self {
        Sample { games: 0, values: vec![Vec::new(); metrics] }
    }

    fn add(&mut self, row: &MetricRow) {
        self.games += 1;
        for (known, value) in self.values.iter_mut().zip(&row.values) {
            known.extend(value.map(|value| (row.cell, value)));
        }
    }

    fn into_row(
        self,
        metrics: &[MetricDef],
        fields: &[MetricField<'_>],
        scope: RowScope,
        hero: HeroRef,
        empty_reason: Option<VerdictReason>,
    ) -> MetricsRow {
        let entries = metrics.iter().zip(fields).zip(&self.values).map(|((metric, field), known)| MetricEntry {
            key: metric.key,
            label: metric.label,
            higher_is_better: metric.higher_is_better,
            fields: MatchedSample::new(known, field).fields(metric.higher_is_better, empty_reason),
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
    baseline: &MetricBaseline,
) -> Result<Vec<MetricsRow>> {
    let mut overall = Sample::new(metrics.len());
    let mut by_hero: BTreeMap<i64, Sample> = BTreeMap::new();
    for row in personal {
        overall.add(row);
        by_hero.entry(row.cell.group).or_insert_with(|| Sample::new(metrics.len())).add(row);
    }
    let fields: Vec<MetricField<'_>> = (0..metrics.len()).map(|metric| baseline.metric(metric)).collect();
    let empty = empty_reason(scope);

    let mut rows = Vec::new();
    if overall.games > 0 {
        rows.push(overall.into_row(metrics, &fields, RowScope::Overall, HeroRef::default(), empty));
    }
    let names = queries::hero_names(ctx.conn)?;
    let images = queries::hero_images(ctx.conn)?;
    let mut heroes: Vec<(String, i64, Sample)> =
        by_hero.into_iter().map(|(id, sample)| (queries::name_or_id(&names, id), id, sample)).collect();
    heroes.sort_by_cached_key(|(name, ..)| name.to_lowercase());
    for (name, id, sample) in heroes {
        let hero = HeroRef { hero_id: Some(id), hero_name: Some(name), hero_image_url: image_of(&images, id) };
        rows.push(sample.into_row(metrics, &fields, RowScope::Hero, hero, empty));
    }
    Ok(rows)
}

pub fn image_of(images: &HashMap<i64, Option<String>>, id: i64) -> Option<String> {
    images.get(&id).cloned().flatten()
}

// ── Cached population baselines ──────────────────────────────────────────────

/// The key of a live baseline: every scope field its query filters on. The account is
/// one of them, because the baseline excludes it. The heroes are not: each baseline holds
/// them all, one by one.
pub fn live_baseline_key(kind: &str, scope: &Scope) -> String {
    format!(
        "{kind} {:?} {:?} {:?} {:?}",
        scope.account_id,
        scope.game_mode,
        scope.baseline_era_ids(),
        scope.baseline_badges()
    )
}

pub fn cached_baseline_performance(ctx: &Ctx<'_>, scope: &Scope) -> Result<Arc<MetricBaseline>> {
    ctx.caches.live.get_or_load(ctx.conn, live_baseline_key("perf", scope), || {
        Ok(queries::metrics::baseline_performance(ctx.conn, scope)?)
    })
}

pub fn cached_baseline_laning(ctx: &Ctx<'_>, scope: &Scope) -> Result<Arc<MetricBaseline>> {
    ctx.caches.live.get_or_load(ctx.conn, live_baseline_key("laning", scope), || {
        Ok(queries::metrics::baseline_laning(ctx.conn, scope)?)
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
    let baseline = cached_baseline_performance(ctx, &scope)?;
    let rows = continuous_rows(ctx, &scope, &PERF_METRICS, &personal, &baseline)?;
    Ok(Performance { provisional: personal.iter().any(|row| row.provisional), rows })
}

/// The same report for the lane-end mark.
pub fn laning(ctx: &Ctx<'_>, scope: &Scope) -> Result<Vec<MetricsRow>> {
    let Some(scope) = resolved(ctx, scope)? else { return Ok(Vec::new()) };
    let personal = queries::metrics::personal_laning(ctx.conn, &scope)?;
    let baseline = cached_baseline_laning(ctx, &scope)?;
    continuous_rows(ctx, &scope, &*LANING_METRICS, &personal, &baseline)
}
