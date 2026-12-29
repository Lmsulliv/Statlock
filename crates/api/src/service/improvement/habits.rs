//! The digest's third kind of entry: metrics from Performance and Laning that earned a
//! verdict there, grouped by hero.

use std::cmp::Ordering;
use std::collections::HashSet;

use serde::Serialize;
use stats::Verdict;

use super::digest::{DigestLists, ascending};
use crate::queries::metrics::personal_performance;
use crate::scope::Scope;
use crate::service::metrics::{HeroRef, MetricEntry, MetricsRow, laning, performance};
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
/// a habit is always about one hero.
pub(super) fn habits(ctx: &Ctx<'_>, scope: &Scope, hero_id: Option<i64>) -> Result<Vec<HabitGroup>> {
    let performance = performance(ctx, scope)?;
    let mut summary_heroes: HashSet<i64> = HashSet::new();
    if performance.provisional {
        let matches = personal_performance(ctx.conn, scope)?;
        summary_heroes.extend(matches.iter().filter(|row| row.provisional).map(|row| row.hero_id));
    }

    let mut groups: Vec<HabitGroup> = Vec::new();
    let mut collect = |report: Report, rows: Vec<MetricsRow>| {
        for row in rows {
            let Some(row_hero) = row.hero.hero_id.filter(|id| hero_id.is_none_or(|wanted| wanted == *id)) else {
                continue;
            };
            for metric in row.metrics {
                let verdict = metric.fields.verdict;
                if verdict == Verdict::NotEnoughData || metric.fields.games < scope.min_games {
                    continue;
                }
                let group = group_of(&mut groups, &row.hero);
                group.provisional |= report == Report::Performance && summary_heroes.contains(&row_hero);
                group.lists.add(verdict, HabitEntry { metric, report, hero: row.hero.clone() });
            }
        }
    };
    collect(Report::Performance, performance.rows);
    collect(Report::Laning, laning(ctx, scope)?);

    for group in &mut groups {
        group.lists.confirmed_weaknesses.sort_by(by_priority);
        group.lists.confirmed_strengths.sort_by(by_priority);
        group.lists.watch_list.sort_by(by_priority);
    }
    groups.sort_by(by_top_weakness);
    Ok(groups)
}
