//! The digest's third kind of entry: metrics from Performance and Laning that earned a
//! verdict there, grouped by hero.

use std::cmp::Ordering;
use std::collections::HashSet;

use serde::Serialize;
use stats::{VERDICT_FLOOR, Verdict};

use super::digest::{DigestLists, ascending, family};
use crate::queries::metrics::personal_performance;
use crate::scope::Scope;
use crate::service::metrics::{HeroRef, MetricEntry, MetricFields, MetricsRow, laning, performance};
use crate::{Ctx, Result};

/// The screen a habit comes from. Both have a `denies` and a `last_hits`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Report {
    Performance,
    Laning,
}

/// That screen's own metric row, unchanged, with its hero.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename = "habit")]
pub struct HabitEntry {
    #[serde(flatten)]
    pub metric: MetricEntry,
    pub report: Report,
    #[serde(flatten)]
    pub hero: HeroRef,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HabitGroup {
    #[serde(flatten)]
    pub hero: HeroRef,
    /// It has a Performance entry, and some of the hero's matches are only known from a
    /// summary. Laning never reads those.
    pub provisional: bool,
    #[serde(flatten)]
    pub lists: DigestLists<HabitEntry>,
}

/// Highest priority first, unknown last.
pub(super) fn by_priority(a: &HabitEntry, b: &HabitEntry) -> Ordering {
    let (a, b) = (a.metric.fields.priority, b.metric.fields.priority);
    match (a, b) {
        (Some(a), Some(b)) => ascending(b, a),
        _ => a.is_none().cmp(&b.is_none()),
    }
}

/// Heroes with a confirmed weakness first, by their top one; the rest A to Z.
fn by_top_weakness(a: &HabitGroup, b: &HabitGroup) -> Ordering {
    let (top_a, top_b) = (a.lists.confirmed_weaknesses.first(), b.lists.confirmed_weaknesses.first());
    let order = match (top_a, top_b) {
        (Some(a), Some(b)) => by_priority(a, b),
        _ => top_a.is_none().cmp(&top_b.is_none()),
    };
    let name = |group: &HabitGroup| group.hero.hero_name.as_ref().map(|name| name.to_lowercase());
    order.then_with(|| name(a).cmp(&name(b)))
}

fn group_of<'a>(groups: &'a mut Vec<HabitGroup>, hero: &HeroRef) -> &'a mut HabitGroup {
    let found = groups.iter().position(|group| group.hero.hero_id == hero.hero_id);
    let index = found.unwrap_or_else(|| {
        groups.push(HabitGroup { hero: hero.clone(), provisional: false, lists: DigestLists::default() });
        groups.len() - 1
    });
    &mut groups[index]
}

/// One group per hero with at least one entry. The rows pooled over heroes are left out:
/// a habit is always about one hero. Also how many metrics were compared to find them.
pub(super) fn habits(ctx: &Ctx<'_>, scope: &Scope, hero_id: Option<i64>) -> Result<(Vec<HabitGroup>, usize)> {
    let performance = performance(ctx, scope)?;
    let mut summary_heroes: HashSet<i64> = HashSet::new();
    if performance.provisional {
        let matches = personal_performance(ctx.conn, scope)?;
        summary_heroes.extend(matches.iter().filter(|row| row.provisional).map(|row| row.cell.group));
    }

    let mut tested: Vec<HabitEntry> = Vec::new();
    for (report, rows) in [(Report::Performance, performance.rows), (Report::Laning, laning(ctx, scope)?)] {
        let of_hero = |row: &MetricsRow| row.hero.hero_id.is_some_and(|id| hero_id.is_none_or(|wanted| wanted == id));
        for row in rows.into_iter().filter(of_hero) {
            let metrics = row.metrics.into_iter().filter(|metric| is_tested(&metric.fields, scope));
            tested.extend(metrics.map(|metric| HabitEntry { metric, report, hero: row.hero.clone() }));
        }
    }

    let (compared, family) = (tested.len(), family(tested.len()));
    let mut groups: Vec<HabitGroup> = Vec::new();
    for mut habit in tested {
        let fields = &mut habit.metric.fields;
        if !fields.t.is_some_and(|t| family.confirms_mean(t, fields.games)) {
            fields.verdict = fields.verdict.unconfirmed();
        }
        let verdict = fields.verdict;
        if verdict == Verdict::NotEnoughData {
            continue;
        }
        let group = group_of(&mut groups, &habit.hero);
        group.provisional |= habit.report == Report::Performance
            && habit.hero.hero_id.is_some_and(|hero_id| summary_heroes.contains(&hero_id));
        group.lists.add(verdict, habit);
    }

    for group in &mut groups {
        group.lists.confirmed_weaknesses.sort_by(by_priority);
        group.lists.confirmed_strengths.sort_by(by_priority);
        group.lists.watch_list.sort_by(by_priority);
    }
    groups.sort_by(by_top_weakness);
    Ok((groups, compared))
}

/// Whether there was a verdict to be had, in a sample the digest accepts.
fn is_tested(fields: &MetricFields, scope: &Scope) -> bool {
    fields.games >= VERDICT_FLOOR.max(scope.min_games) && fields.t.is_some() && fields.verdict_reason.is_none()
}
