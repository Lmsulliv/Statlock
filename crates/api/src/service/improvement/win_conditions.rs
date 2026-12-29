//! "What wins your games": conditions at the end of laning that split the matches in two,
//! kept when the two win rates separate.
//!
//! Only lane-phase conditions, on purpose. Full-game totals are partly a result of
//! winning, so splitting on them would mostly measure the outcome again.

use serde::Serialize;
use stats::{SplitTier, Z_CLEAR};

use super::digest::ascending;
use crate::queries::metrics::{LANING_METRICS, LaningOutcome, MetricMeans, personal_laning_outcomes};
use crate::scope::Scope;
use crate::service::common::round_rate;
use crate::service::metrics::cached_baseline_laning;
use crate::{Ctx, Result};

/// The most lane deaths that still count as a clean lane.
const CLEAN_LANE_MAX_DEATHS: u32 = 1;

struct Condition {
    key: &'static str,
    /// The `LANING_METRICS` key it splits on.
    metric: &'static str,
    label: &'static str,
    description: String,
    /// Whether my value meets it, given the field's mean on that hero. None when it can't
    /// be told, and then the match is left out of the split.
    met: fn(f64, Option<f64>) -> Option<bool>,
}

fn conditions() -> [Condition; 3] {
    [
        Condition {
            key: "won_lane",
            metric: "net_worth",
            label: "Won the lane",
            description: "Net worth at lane end at or above the field baseline".to_string(),
            met: |mine, field| field.map(|field| mine >= field),
        },
        Condition {
            key: "clean_laning",
            metric: "lane_deaths",
            label: "Clean laning",
            description: format!("At most {CLEAN_LANE_MAX_DEATHS} lane death(s) before lane end"),
            met: |mine, _| Some(mine <= f64::from(CLEAN_LANE_MAX_DEATHS)),
        },
        Condition {
            key: "last_hit_lead",
            metric: "last_hits",
            label: "Last-hit lead",
            description: "Last hits at lane end above the field baseline".to_string(),
            met: |mine, field| field.map(|field| mine > field),
        },
    ]
}

impl Condition {
    fn is_met(&self, row: &LaningOutcome, baseline: Option<&MetricMeans>) -> Option<bool> {
        let column = LANING_METRICS.iter().position(|metric| metric.key == self.metric)?;
        (self.met)(row.values[column]?, baseline.and_then(|b| b.means[column]))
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
    pub tier: SplitTier,
}

/// The conditions whose two sides separate, largest gap first.
///
/// The comparison group is ignored. The field is only a dividing line here, and moving it
/// would change both win rates, which are personal numbers.
pub fn win_conditions(ctx: &Ctx<'_>, scope: &Scope, hero_id: Option<i64>) -> Result<Vec<WinCondition>> {
    let scope = Scope { compare_to: None, resolved_comparison: None, ..scope.clone() };
    let mut rows = personal_laning_outcomes(ctx.conn, &scope)?;
    rows.retain(|row| hero_id.is_none_or(|wanted| wanted == row.hero_id));
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let mut heroes: Vec<i64> = rows.iter().map(|row| row.hero_id).collect();
    heroes.sort_unstable();
    heroes.dedup();
    let baselines = cached_baseline_laning(ctx, &scope, &heroes)?;

    let mut found = Vec::new();
    for condition in conditions() {
        let record = |side: bool| {
            let on_side = rows.iter().filter(|r| condition.is_met(r, baselines.by_hero.get(&r.hero_id)) == Some(side));
            on_side.fold((0, 0), |(wins, n), row| (wins + i64::from(row.won), n + 1))
        };
        let ((wins_met, n_met), (wins_not, n_not)) = (record(true), record(false));
        let Some(tier) = stats::split_tier(wins_met, n_met, wins_not, n_not) else { continue };
        let (met, not_met) = (ConditionSide::new(wins_met, n_met), ConditionSide::new(wins_not, n_not));
        found.push(WinCondition {
            key: condition.key,
            metric: condition.metric,
            label: condition.label,
            description: condition.description,
            // Both sides have games, or there would be no tier.
            gap: round_rate(met.rate.unwrap_or(0.0) - not_met.rate.unwrap_or(0.0)),
            met,
            not_met,
            tier,
        });
    }
    found.sort_by(|a, b| ascending(b.gap, a.gap));
    Ok(found)
}
