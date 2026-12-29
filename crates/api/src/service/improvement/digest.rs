//! The digest itself: every entry with a verdict, sorted into three lists.

use std::cmp::Ordering;

use serde::Serialize;
use stats::Verdict;

use super::habits::{HabitGroup, habits};
use super::win_conditions::{WinCondition, win_conditions};
use crate::queries::results::played_hero_ids;
use crate::scope::Scope;
use crate::service::common::StatFields;
use crate::service::items::{ItemRow, items};
use crate::service::matchups::{MatchupRow, matchups};
use crate::service::scoping::resolved;
use crate::{Ctx, Result};

/// Where entries go by verdict. Only a clear one is confirmed; a leaning one never
/// leaves the watch list.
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

    fn delta(&self) -> f64 {
        self.stats().delta.unwrap_or(0.0)
    }

    /// The size of the unshrunk gap, from the rates as displayed.
    fn raw_gap(&self) -> f64 {
        let stats = self.stats();
        stats.winrate.zip(stats.global_rate).map_or(0.0, |(mine, field)| (mine - field).abs())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Digest {
    #[serde(flatten)]
    pub lists: DigestLists<DigestEntry>,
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

    let mut lists = DigestLists::default();
    // The tables show thin rows too; here min_games really filters.
    for entry in entries.into_iter().filter(|entry| entry.games() >= scope.min_games) {
        lists.add(entry.stats().verdict, entry);
    }
    lists.confirmed_weaknesses.sort_by(|a, b| ascending(a.delta(), b.delta()));
    lists.confirmed_strengths.sort_by(|a, b| ascending(b.delta(), a.delta()));
    lists.watch_list.sort_by(|a, b| ascending(b.raw_gap(), a.raw_gap()));

    Ok(Digest { lists, win_conditions: win_conditions(ctx, &scope, hero_id)?, habits: habits(ctx, &scope, hero_id)? })
}
