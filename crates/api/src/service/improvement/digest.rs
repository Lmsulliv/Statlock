//! The digest itself: every entry with a verdict, sorted into three lists.

use std::cmp::Ordering;

use serde::Serialize;
use stats::family::{Family, expected_by_chance};
use stats::{VERDICT_FLOOR, Verdict};

use super::habits::{HabitGroup, habits};
use super::win_conditions::{WinCondition, win_conditions};
use crate::queries::results::played_hero_ids;
use crate::scope::Scope;
use crate::service::common::StatFields;
use crate::service::items::{ItemRow, items};
use crate::service::matchups::{MatchupRow, matchups};
use crate::service::scoping::resolved;
use crate::{Ctx, Result};

/// Where entries go by verdict. In a digest a clear verdict has held up against every other
/// comparison of its kind; a leaning one never leaves the watch list.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DigestLists<T> {
    pub confirmed_weaknesses: Vec<T>,
    pub confirmed_strengths: Vec<T>,
    pub watch_list: Vec<T>,
}

impl<T> Default for DigestLists<T> {
    fn default() -> Self {
        DigestLists { confirmed_weaknesses: Vec::new(), confirmed_strengths: Vec::new(), watch_list: Vec::new() }
    }
}

impl<T> DigestLists<T> {
    /// Add an entry to the list its verdict belongs in. Without enough data, that is none.
    pub fn add(&mut self, verdict: Verdict, entry: T) {
        match verdict {
            Verdict::ClearWeakness => self.confirmed_weaknesses.push(entry),
            Verdict::ClearStrength => self.confirmed_strengths.push(entry),
            Verdict::LeaningWeakness | Verdict::LeaningStrength => self.watch_list.push(entry),
            Verdict::NotEnoughData => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename = "matchup")]
pub struct MatchupEntry {
    #[serde(flatten)]
    pub row: MatchupRow,
    /// The enemy hero's name.
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename = "item")]
pub struct ItemEntry {
    #[serde(flatten)]
    pub row: ItemRow,
    /// The item's name.
    pub subject: String,
    /// The hero it was bought on.
    pub hero_id: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum DigestEntry {
    Matchup(MatchupEntry),
    Item(ItemEntry),
}

impl DigestEntry {
    pub fn stats(&self) -> &StatFields {
        match self {
            DigestEntry::Matchup(entry) => &entry.row.stats,
            DigestEntry::Item(entry) => &entry.row.stats,
        }
    }

    pub fn games(&self) -> i64 {
        match self {
            DigestEntry::Matchup(entry) => entry.row.games,
            DigestEntry::Item(entry) => entry.row.games,
        }
    }

    fn stats_mut(&mut self) -> &mut StatFields {
        match self {
            DigestEntry::Matchup(entry) => &mut entry.row.stats,
            DigestEntry::Item(entry) => &mut entry.row.stats,
        }
    }

    /// Whether there was a verdict to be had.
    fn is_tested(&self) -> bool {
        let stats = self.stats();
        self.games() >= VERDICT_FLOOR && stats.comparison.is_some() && stats.verdict_reason.is_none()
    }

    fn delta(&self) -> f64 {
        self.stats().delta.unwrap_or(0.0)
    }

    /// The size of the unshrunk gap, from the rates as displayed.
    fn raw_gap(&self) -> f64 {
        let stats = self.stats();
        stats.winrate.zip(stats.global_rate).map_or(0.0, |(mine, field)| (mine - field).abs())
    }
}

/// The kinds of entry, which share the digest's error.
const KINDS: i64 = 3;

/// The correction for one kind of entry, of which `tested` were compared.
pub(super) fn family(tested: usize) -> Family {
    Family::one_of(KINDS, tested as i64)
}

/// How many comparisons the digest looked at to find its entries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Comparisons {
    pub total: i64,
    /// About how many of the watch list's entries chance alone would put there, if nothing
    /// at all were behind them.
    pub watch_by_chance: i64,
}

impl Comparisons {
    fn new(total: usize) -> Self {
        Comparisons { total: total as i64, watch_by_chance: expected_by_chance(total as i64) }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Digest {
    #[serde(flatten)]
    pub lists: DigestLists<DigestEntry>,
    pub comparisons: Comparisons,
    pub win_conditions: Vec<WinCondition>,
    pub habits: Vec<HabitGroup>,
}

/// Order for finite numbers, where 0 and -0 are equal.
pub(super) fn ascending(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b).unwrap_or(Ordering::Equal)
}

/// The full digest over every hero played, or over `hero_id` alone.
pub fn improvement(ctx: &Ctx<'_>, scope: &Scope, hero_id: Option<i64>) -> Result<Digest> {
    let Some(scope) = resolved(ctx, scope)? else { return Ok(Digest::default()) };

    let mut entries: Vec<DigestEntry> = matchups(ctx, &scope, hero_id)?
        .into_iter()
        .map(|row| DigestEntry::Matchup(MatchupEntry { subject: row.enemy_hero_name.clone(), row }))
        .collect();
    let item_heroes = match hero_id {
        Some(hero_id) => vec![hero_id],
        None => played_hero_ids(ctx.conn, &scope)?,
    };
    for hero_id in item_heroes {
        entries.extend(
            items(ctx, &scope, hero_id)?
                .into_iter()
                .map(|row| DigestEntry::Item(ItemEntry { subject: row.item_name.clone(), row, hero_id })),
        );
    }

    // The tables show thin rows too; here min_games really filters.
    entries.retain(|entry| entry.games() >= scope.min_games && entry.is_tested());
    let matchup_count = entries.iter().filter(|entry| matches!(entry, DigestEntry::Matchup(_))).count();
    let (of_matchups, of_items) = (family(matchup_count), family(entries.len() - matchup_count));
    let mut lists = DigestLists::default();
    let compared = entries.len();
    for mut entry in entries {
        let family = if matches!(entry, DigestEntry::Matchup(_)) { of_matchups } else { of_items };
        let stats = entry.stats_mut();
        if !stats.comparison.is_some_and(|comparison| family.confirms_rate(&comparison)) {
            stats.verdict = stats.verdict.unconfirmed();
        }
        lists.add(entry.stats().verdict, entry);
    }
    lists.confirmed_weaknesses.sort_by(|a, b| ascending(a.delta(), b.delta()));
    lists.confirmed_strengths.sort_by(|a, b| ascending(b.delta(), a.delta()));
    lists.watch_list.sort_by(|a, b| ascending(b.raw_gap(), a.raw_gap()));

    let (habits, habits_compared) = habits(ctx, &scope, hero_id)?;
    Ok(Digest {
        lists,
        comparisons: Comparisons::new(compared + habits_compared),
        win_conditions: win_conditions(ctx, &scope, hero_id)?,
        habits,
    })
}
