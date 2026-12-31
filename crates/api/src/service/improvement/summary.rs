//! What the digest leads with: a few things to work on and a few strengths, chosen here
//! so that no screen has to.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use stats::{RateComparison, Verdict, Z_CLEAR};

use super::digest::{Digest, DigestEntry, DigestLists, ItemEntry, MatchupEntry};
use super::habits::{HabitEntry, Report, by_priority};
use super::win_conditions::WinCondition;
use crate::queries::name_or_id;

const WORK_ON_LIMIT: usize = 3;
const STRENGTHS_LIMIT: usize = 2;

/// A digest entry, with the few fields only the summary adds.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum SummaryItem {
    Habit {
        #[serde(flatten)]
        entry: HabitEntry,
        provisional: bool,
    },
    Matchup(MatchupEntry),
    Item {
        #[serde(flatten)]
        entry: ItemEntry,
        hero_name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SummaryEntry {
    #[serde(flatten)]
    pub item: SummaryItem,
    /// The win condition about the same lane-end stat, when meeting it goes with winning
    /// more. An association, never a cause.
    pub association: Option<WinCondition>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SummarySide {
    pub entries: Vec<SummaryEntry>,
    /// These count every digest entry of this direction, not only the ones shown.
    pub confirmed: usize,
    pub leaning: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    pub work_on: SummarySide,
    pub strengths: SummarySide,
}

pub(super) fn summarize(digest: &Digest, hero_names: &HashMap<i64, String>) -> Summary {
    let weak = [Verdict::ClearWeakness, Verdict::LeaningWeakness];
    let strong = [Verdict::ClearStrength, Verdict::LeaningStrength];
    Summary {
        work_on: side(digest, hero_names, weak, WORK_ON_LIMIT),
        strengths: side(digest, hero_names, strong, STRENGTHS_LIMIT),
    }
}

/// The digest entries with one verdict, by kind, each kind in its own order.
struct Tier<'a> {
    /// With whether the entry is provisional.
    habits: Vec<(&'a HabitEntry, bool)>,
    matchups: Vec<&'a MatchupEntry>,
    items: Vec<&'a ItemEntry>,
}

fn all<T>(lists: &DigestLists<T>) -> impl Iterator<Item = &T> {
    lists.confirmed_weaknesses.iter().chain(&lists.confirmed_strengths).chain(&lists.watch_list)
}

impl<'a> Tier<'a> {
    fn new(digest: &'a Digest, verdict: Verdict) -> Self {
        let mut tier = Tier { habits: Vec::new(), matchups: Vec::new(), items: Vec::new() };
        for entry in all(&digest.lists).filter(|entry| entry.stats().verdict == verdict) {
            match entry {
                DigestEntry::Matchup(matchup) => tier.matchups.push(matchup),
                DigestEntry::Item(item) => tier.items.push(item),
            }
        }
        for group in &digest.habits {
            let habits = all(&group.lists).filter(|habit| habit.metric.fields.verdict == verdict);
            tier.habits.extend(habits.map(|h| (h, group.provisional && h.report == Report::Performance)));
        }
        tier.habits.sort_by(|(a, _), (b, _)| by_priority(a, b));
        tier
    }

    fn len(&self) -> usize {
        self.habits.len() + self.matchups.len() + self.items.len()
    }

    /// The best of each kind, then the second of each, and so on. No single number ranks
    /// the kinds fairly (docs/data-model.md, "Digest priority").
    fn take_turns(self, hero_names: &HashMap<i64, String>) -> Vec<SummaryItem> {
        let habits = self
            .habits
            .into_iter()
            .map(|(entry, provisional)| SummaryItem::Habit { entry: entry.clone(), provisional })
            .collect();
        let matchups = self.matchups.into_iter().cloned().map(SummaryItem::Matchup).collect();
        let items = self
            .items
            .into_iter()
            .map(|entry| SummaryItem::Item { entry: entry.clone(), hero_name: name_or_id(hero_names, entry.hero_id) })
            .collect();

        let mut kinds: [std::vec::IntoIter<SummaryItem>; 3] = [habits, matchups, items].map(Vec::into_iter);
        let mut out = Vec::new();
        loop {
            let before = out.len();
            out.extend(kinds.iter_mut().filter_map(Iterator::next));
            if out.len() == before {
                return out;
            }
        }
    }
}

/// The name a lane-end stat has over the full game. Denies and last hits keep theirs.
fn full_game_key(key: &str) -> &str {
    match key {
        "net_worth" => "net_worth_per_min",
        "lane_deaths" => "deaths",
        same => same,
    }
}

/// Whether an unconfirmed entry's own 95% interval still leaves out its baseline. A weaker
/// one turns up in three rows out of ten with nothing behind it: fine on a list that says
/// so, but too weak to lead with.
fn is_clear_alone(comparison: Option<RateComparison>) -> bool {
    comparison.is_some_and(|comparison| comparison.differs(Z_CLEAR))
}

/// One side of the summary: confirmed entries, then the clearest unconfirmed ones.
fn side(
    digest: &Digest,
    hero_names: &HashMap<i64, String>,
    [clear, leaning]: [Verdict; 2],
    limit: usize,
) -> SummarySide {
    let (mut confirmed, mut leaning) = (Tier::new(digest, clear), Tier::new(digest, leaning));
    let counts = (confirmed.len(), leaning.len());
    leaning.matchups.retain(|entry| is_clear_alone(entry.row.stats.comparison));
    leaning.items.retain(|entry| is_clear_alone(entry.row.stats.comparison));
    // A positive priority says the same of a mean (docs/data-model.md, "Digest priority").
    leaning.habits.retain(|(habit, _)| habit.metric.fields.priority.is_some_and(|priority| priority > 0.0));

    // One stat on one hero takes one place, across both tiers: a leaning lane-end stat
    // must not repeat a confirmed full-game one.
    let mut seen = HashSet::new();
    for tier in [&mut confirmed, &mut leaning] {
        tier.habits.retain(|(habit, _)| seen.insert((habit.hero.hero_id, full_game_key(habit.metric.key))));
    }

    let ranked = confirmed.take_turns(hero_names).into_iter().chain(leaning.take_turns(hero_names));
    let entries = ranked
        .take(limit)
        .map(|item| SummaryEntry { association: association(&item, &digest.win_conditions), item })
        .collect();
    SummarySide { entries, confirmed: counts.0, leaning: counts.1 }
}

fn association(item: &SummaryItem, conditions: &[WinCondition]) -> Option<WinCondition> {
    match item {
        SummaryItem::Habit { entry, .. } if entry.report == Report::Laning => {
            conditions.iter().find(|c| c.metric == entry.metric.key && c.gap > 0.0).cloned()
        }
        _ => None,
    }
}
