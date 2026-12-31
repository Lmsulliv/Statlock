//! "What wins your games": conditions at the end of laning that split the matches in two,
//! kept when the two win rates differ by more than chance explains.
//!
//! Only lane-phase conditions, on purpose. Full-game totals are partly a result of
//! winning, so splitting on them would mostly measure the outcome again.

use std::collections::BTreeMap;

use serde::Serialize;
use stats::family::Family;
use stats::laning::{CLEAN_LANE_MAX_DEATHS, clean_lane, last_hit_lead, won_lane};
use stats::{RateGap, Z_CLEAR, rate_gap};

use super::digest::ascending;
use crate::queries::field::{HeroCell, MetricBaseline};
use crate::queries::metrics::{LANING_METRICS, LaningOutcome, personal_laning_outcomes};
use crate::scope::Scope;
use crate::service::common::round_rate;
use crate::service::metrics::cached_baseline_laning;
use crate::{Ctx, Result};

struct Condition {
    key: &'static str,
    /// The `LANING_METRICS` key it splits on.
    metric: &'static str,
    label: &'static str,
    description: String,
    /// Whether my value meets it, given the field's mean on that hero (`stats::laning`).
    met: fn(f64, Option<f64>) -> Option<bool>,
}

fn conditions() -> [Condition; 3] {
    [
        Condition {
            key: "won_lane",
            metric: "net_worth",
            label: "Won the lane",
            description: "Net worth at lane end at or above the field baseline".to_string(),
            met: won_lane,
        },
        Condition {
            key: "clean_laning",
            metric: "lane_deaths",
            label: "Clean laning",
            description: format!("At most {CLEAN_LANE_MAX_DEATHS} lane death(s) before lane end"),
            met: clean_lane,
        },
        Condition {
            key: "last_hit_lead",
            metric: "last_hits",
            label: "Last-hit lead",
            description: "Last hits at lane end above the field baseline".to_string(),
            met: last_hit_lead,
        },
    ]
}

impl Condition {
    /// The record in the matches where it is met, and in those where it isn't. A match with
    /// no solid field to measure it by is in neither.
    fn records(&self, rows: &[LaningOutcome], baseline: &MetricBaseline) -> [(i64, i64); 2] {
        let mut records = [(0, 0); 2];
        let Some(column) = LANING_METRICS.iter().position(|metric| metric.key == self.metric) else { return records };
        let field = baseline.metric(column);
        let mut dividing_lines: BTreeMap<HeroCell, Option<f64>> = BTreeMap::new();
        for row in rows {
            let line = *dividing_lines.entry(row.cell).or_insert_with(|| {
                let matched = field.matched(&BTreeMap::from([(row.cell, 1)]))?;
                matched.size.is_solid().then_some(matched.mean)
            });
            if let Some(met) = row.values[column].and_then(|value| (self.met)(value, line)) {
                let (wins, games) = &mut records[usize::from(!met)];
                *wins += i64::from(row.won);
                *games += 1;
            }
        }
        records
    }
}

/// The record in the matches on one side of a split.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ConditionSide {
    pub n: i64,
    pub wins: i64,
    pub rate: Option<f64>,
    pub ci_low: f64,
    pub ci_high: f64,
}

impl ConditionSide {
    fn new(wins: i64, n: i64) -> Self {
        let (low, high) = stats::wilson_interval(wins, n, Z_CLEAR);
        ConditionSide {
            n,
            wins,
            rate: (n > 0).then(|| round_rate(wins as f64 / n as f64)),
            ci_low: round_rate(low),
            ci_high: round_rate(high),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WinCondition {
    pub key: &'static str,
    /// The lane-end metric it is about, for matching it to a habit.
    #[serde(skip)]
    pub metric: &'static str,
    pub label: &'static str,
    pub description: String,
    pub met: ConditionSide,
    pub not_met: ConditionSide,
    /// Win rate when met minus when not; negative when the condition goes with losing.
    pub gap: f64,
    /// The interval of the gap, corrected for the number of conditions tried. It never
    /// includes 0: otherwise the condition isn't listed.
    pub gap_low: f64,
    pub gap_high: f64,
}

/// The conditions whose two sides differ, largest gap first, so those that go with losing
/// come last.
///
/// They are tried together, so they share one error: at most one player in 20 with no real
/// condition sees any.
///
/// The comparison group is ignored. The field is only a dividing line here, and moving it
/// would change both win rates, which are personal numbers.
pub fn win_conditions(ctx: &Ctx<'_>, scope: &Scope, hero_id: Option<i64>) -> Result<Vec<WinCondition>> {
    let scope = Scope { compare_to: None, resolved_comparison: None, ..scope.clone() };
    let mut rows = personal_laning_outcomes(ctx.conn, &scope)?;
    rows.retain(|row| hero_id.is_none_or(|wanted| wanted == row.cell.group));
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let baseline = cached_baseline_laning(ctx, &scope)?;

    let conditions = conditions();
    let z = Family::new(conditions.len() as i64).z();
    let mut found = Vec::new();
    for condition in conditions {
        let [(wins_met, n_met), (wins_not, n_not)] = condition.records(&rows, &baseline);
        let Some(gap) = rate_gap(wins_met, n_met, wins_not, n_not, z).filter(RateGap::is_clear) else { continue };
        found.push(WinCondition {
            key: condition.key,
            metric: condition.metric,
            label: condition.label,
            description: condition.description,
            gap: round_rate(gap.gap),
            gap_low: round_rate(gap.low),
            gap_high: round_rate(gap.high),
            met: ConditionSide::new(wins_met, n_met),
            not_met: ConditionSide::new(wins_not, n_not),
        });
    }
    found.sort_by(|a, b| ascending(b.gap, a.gap));
    Ok(found)
}
