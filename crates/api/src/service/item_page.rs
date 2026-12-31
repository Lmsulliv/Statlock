//! The item page: what an item does, who buys it, and the player's own use of it.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use stats::BASELINE_FLOOR;
use stats::bought_against::{BoughtAgainst, Reason, Side, bought_more_against};
use stats::items::{RankStatus, rank_status};
use tracker::time::parse_instant;

use super::common::round_rate;
use super::items::{
    BuyRateFields, Coverage, EmptyReason, ItemNames, ItemRow, RankBracket, buy_rate_fields, cached_baseline_item_stats,
    cached_buy_rate_brackets, comparison_reason, coverage, decades, item_row, no_population_reason, population_rate,
    rank_bracket, round_time, tier_names_when,
};
use super::ranks::{seasons_of_eras, tier_names};
use super::scoping::{EraSpan, drop_account_settings, eras_with_ends, resolve_scope, resolved, with_window};
use crate::queries::items::{BuyCount, Component, ItemPopulation, ItemReference, Played};
use crate::queries::stored::StoredEras;
use crate::scope::{GAME_MODE_NORMAL, NoComparison, Scope, is_full_range};
use crate::{Ctx, Error, Result, item_notes, queries};

/// Every live tier-5 item costs this, which is a placeholder and not a price
/// (api-findings, "Descriptive fields").
const PLACEHOLDER_COST: i64 = 9999;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ItemPage {
    pub item: ItemInfo,
    pub population: Buyers,
    pub bought_against: BoughtAgainstSection,
    pub notes: Vec<ShownNote>,
}

/// What an item does, who buys it and when. None for an unknown item.
///
/// Not about any account: `scope.account_id` is read only to resolve the two settings
/// that are relative to one, and is None when there is none the viewer may see.
pub fn item_page(ctx: &Ctx<'_>, scope: &Scope, item_id: i64) -> Result<Option<ItemPage>> {
    let Some(reference) = queries::items::item_reference(ctx.conn, item_id)? else { return Ok(None) };
    let (scope, not_applied) = drop_account_settings(scope);
    let scope = match scope.account_id {
        Some(_) => resolve_scope(ctx, &scope)?,
        // `resolve_scope` would fall back to the default account.
        None => with_window(ctx, scope)?,
    };
    Ok(Some(ItemPage {
        item: item_info(ctx, reference)?,
        population: Buyers { not_applied, ..buyers(ctx, &scope, item_id)? },
        bought_against: bought_against(ctx, &scope, item_id)?,
        notes: shown_notes(ctx, item_id)?,
    }))
}

// ── What it does ─────────────────────────────────────────────────────────────

/// One section of an item's description, as stored in `items.details_json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Detail {
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub text: Vec<String>,
    pub stats: Vec<DetailStat>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetailStat {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ItemInfo {
    pub item_id: i64,
    pub name: String,
    pub image_url: Option<String>,
    pub tier: Option<i64>,
    pub slot_type: Option<String>,
    pub cost: Option<i64>,
    pub is_active: Option<bool>,
    pub is_disabled: Option<bool>,
    pub details: Vec<Detail>,
    pub components: Vec<Component>,
}

fn item_info(ctx: &Ctx<'_>, item: ItemReference) -> Result<ItemInfo> {
    let details = match item.details_json.as_deref() {
        None | Some("") => Vec::new(),
        Some(json) => serde_json::from_str(json)
            .map_err(|e| Error::Internal(format!("details_json of item {}: {e}", item.item_id)))?,
    };
    Ok(ItemInfo {
        item_id: item.item_id,
        name: item.name,
        image_url: item.image_url,
        tier: item.tier,
        slot_type: item.slot_type,
        cost: item.cost.filter(|cost| *cost != PLACEHOLDER_COST),
        is_active: item.is_active,
        is_disabled: item.is_disabled,
        details,
        components: queries::items::item_components(ctx.conn, item.item_id)?,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hero {
    pub hero_id: i64,
    pub hero_name: String,
    pub hero_image_url: Option<String>,
}

struct Heroes {
    names: HashMap<i64, String>,
    images: HashMap<i64, Option<String>>,
}

impl Heroes {
    fn load(ctx: &Ctx<'_>) -> Result<Self> {
        Ok(Heroes { names: queries::hero_names(ctx.conn)?, images: queries::hero_images(ctx.conn)? })
    }

    fn get(&self, hero_id: i64) -> Hero {
        Hero {
            hero_id,
            hero_name: queries::name_or_id(&self.names, hero_id),
            hero_image_url: self.images.get(&hero_id).cloned().flatten(),
        }
    }
}

// ── Who buys it, and when ────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BuyerRow {
    #[serde(flatten)]
    pub hero: Hero,
    pub games: i64,
    pub buyers: Option<i64>,
    pub buy_rate: Option<f64>,
    pub avg_purchase_s: Option<f64>,
    pub rank_status: RankStatus,
}

/// Heroes by buy rate with their purchase times, and what those numbers cover.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Buyers {
    pub reason: Option<EmptyReason>,
    pub comparison_reason: Option<NoComparison>,
    pub floor: i64,
    pub coverage: Option<Coverage>,
    pub heroes: Vec<BuyerRow>,
    /// Scope settings that need an account, when there is none.
    pub not_applied: Vec<&'static str>,
}

pub fn cached_baseline_item_population(
    ctx: &Ctx<'_>,
    scope: &Scope,
    snapshot_id: i64,
    item_id: i64,
) -> Result<Arc<ItemPopulation>> {
    let eras = StoredEras::of(ctx.conn, scope)?;
    let key = format!("{:?}", ("item_population", snapshot_id, item_id, &eras, scope.baseline_badges()));
    ctx.caches.snapshot.get_or_load(ctx.conn, key, || {
        let brackets = (*cached_buy_rate_brackets(ctx, scope, snapshot_id)?).clone();
        Ok(queries::items::baseline_item_population(ctx.conn, brackets, snapshot_id, item_id)?)
    })
}

fn buyers(ctx: &Ctx<'_>, scope: &Scope, item_id: i64) -> Result<Buyers> {
    let mut out = Buyers {
        reason: no_population_reason(scope),
        comparison_reason: None,
        floor: BASELINE_FLOOR,
        coverage: None,
        heroes: Vec::new(),
        not_applied: Vec::new(),
    };
    if out.reason == Some(EmptyReason::NoComparison) {
        out.comparison_reason = comparison_reason(scope);
    }
    if out.reason.is_some() {
        return Ok(out);
    }

    // Snapshot ids start at 1, so 0 has no rows.
    let snapshot = queries::latest_snapshot_id(ctx.conn)?.unwrap_or(0);
    let population = cached_baseline_item_population(ctx, scope, snapshot, item_id)?;
    let counts = &population.counts;
    out.coverage = Some(coverage(ctx, scope, snapshot, &counts.brackets)?);
    if counts.brackets.used.is_empty() {
        out.reason = Some(EmptyReason::NoBaseline);
    } else if counts.heroes.values().all(|count| count.buyers.is_none()) {
        out.reason = Some(EmptyReason::NoPurchases);
    } else {
        out.heroes = ranked_buyers(&Heroes::load(ctx)?, &population);
    }
    Ok(out)
}

/// By buy rate, then games, then name. Heroes that can't be ranked come last.
fn ranked_buyers(heroes: &Heroes, population: &ItemPopulation) -> Vec<BuyerRow> {
    let mut rows: Vec<BuyerRow> = population
        .counts
        .heroes
        .iter()
        .map(|(hero_id, count)| BuyerRow {
            hero: heroes.get(*hero_id),
            games: count.games,
            buyers: count.buyers,
            buy_rate: population_rate(*count).map(round_rate),
            avg_purchase_s: population.purchase_times.get(hero_id).copied().flatten().map(round_time),
            rank_status: rank_status(count.buyers, count.games),
        })
        .collect();
    rows.sort_by(|a, b| {
        let last = |row: &BuyerRow| row.rank_status != RankStatus::Ranked;
        let rate = |row: &BuyerRow| row.buy_rate.unwrap_or(0.0);
        (last(a).cmp(&last(b)))
            .then(rate(b).total_cmp(&rate(a)))
            .then(b.games.cmp(&a.games))
            .then_with(|| a.hero.hero_name.to_lowercase().cmp(&b.hero.hero_name.to_lowercase()))
    });
    rows
}

// ── Bought more often against ────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EnemyRow {
    #[serde(flatten)]
    pub hero: Hero,
    pub difference: f64,
    pub ci_low: f64,
    pub ci_high: f64,
    pub facing: Side,
    pub not_facing: Side,
}

/// The enemy heroes the item is bought more often against, among the matches analyzed
/// here, and which matches those are. The counts are None when the scope selects none.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BoughtAgainstSection {
    pub reason: Option<EmptyReason>,
    pub floor: i64,
    pub all_time: bool,
    pub eras: Vec<EraSpan>,
    /// None for all ranks.
    pub brackets: Option<Vec<RankBracket>>,
    pub matches: Option<i64>,
    pub unranked_matches_left_out: Option<i64>,
    pub purchases: Option<i64>,
    pub heroes_tested: Option<i64>,
    pub pairs_tested: Option<i64>,
    pub heroes: Vec<EnemyRow>,
}

impl From<Reason> for EmptyReason {
    fn from(reason: Reason) -> Self {
        match reason {
            Reason::TooFewMatches => EmptyReason::TooFewMatches,
            Reason::TooFewPurchases => EmptyReason::TooFewPurchases,
            Reason::NoneFound => EmptyReason::NoneFound,
        }
    }
}

/// The statistics for one item and the size of the population behind them.
#[derive(Debug, Clone, PartialEq)]
pub struct BoughtAgainstResult {
    pub found: BoughtAgainst,
    pub matches: i64,
    pub unranked_matches_left_out: i64,
    pub ranked: Option<Played>,
}

/// The result is cached instead of the population, which is thousands of rows per item.
/// The key has no account, unlike the other live baselines: this population leaves nobody
/// out, so every account shares one entry.
pub fn cached_bought_against(ctx: &Ctx<'_>, scope: &Scope, item_id: i64) -> Result<Arc<BoughtAgainstResult>> {
    let key = format!(
        "{:?}",
        ("bought_against", item_id, &scope.game_mode, scope.baseline_era_ids(), scope.baseline_badges())
    );
    ctx.caches.live.get_or_load(ctx.conn, key, || {
        let population = queries::items::bought_against_population(ctx.conn, scope, item_id)?;
        Ok(BoughtAgainstResult {
            found: bought_more_against(&population.games, &population.purchases_by_item, item_id),
            matches: population.matches,
            unranked_matches_left_out: population.unranked_matches_left_out,
            ranked: population.ranked,
        })
    })
}

fn bought_against(ctx: &Ctx<'_>, scope: &Scope, item_id: i64) -> Result<BoughtAgainstSection> {
    let mut out = BoughtAgainstSection {
        reason: no_population_reason(scope),
        floor: BASELINE_FLOOR,
        all_time: scope.baseline_era_ids().is_none(),
        eras: Vec::new(),
        brackets: None,
        matches: None,
        unranked_matches_left_out: None,
        purchases: None,
        heroes_tested: None,
        pairs_tested: None,
        heroes: Vec::new(),
    };
    if out.reason.is_some() {
        return Ok(out);
    }

    let result = cached_bought_against(ctx, scope, item_id)?;
    let found = &result.found;
    let heroes = Heroes::load(ctx)?;
    out.reason = found.reason.map(EmptyReason::from);
    out.eras = eras_with_ends(ctx, scope.baseline_era_ids().unwrap_or_default())?;
    out.brackets = brackets_in_range(ctx, scope, result.ranked.as_ref())?;
    out.matches = Some(result.matches);
    out.unranked_matches_left_out = Some(result.unranked_matches_left_out);
    out.purchases = Some(found.purchases);
    out.heroes_tested = Some(found.heroes_tested);
    out.pairs_tested = Some(found.pairs_tested);
    out.heroes = found
        .heroes
        .iter()
        .map(|row| EnemyRow {
            hero: heroes.get(row.enemy_hero_id),
            difference: round_rate(row.difference.difference),
            ci_low: round_rate(row.difference.ci_low),
            ci_high: round_rate(row.difference.ci_high),
            facing: row.difference.facing,
            not_facing: row.difference.not_facing,
        })
        .collect();
    Ok(out)
}

/// The decade brackets a narrowed range covers; None for all ranks. They are named for
/// the dates of the ranked matches counted, or for the eras when there are none.
fn brackets_in_range(ctx: &Ctx<'_>, scope: &Scope, ranked: Option<&Played>) -> Result<Option<Vec<RankBracket>>> {
    let Some(badges) = scope.baseline_badges().filter(|(low, high)| !is_full_range(*low, *high)) else {
        return Ok(None);
    };
    let names = match ranked {
        Some(played) => tier_names_when(ctx, played)?,
        None => tier_names(ctx, &seasons_of_eras(ctx, scope.baseline_era_ids())?)?,
    };
    Ok(Some(decades(badges).map(|(low, high)| rank_bracket(&names, low, high)).collect()))
}

// ── Notes ────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NoteEra {
    /// None when no confirmed era starts then.
    pub label: Option<String>,
    pub started_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShownNote {
    pub text: String,
    pub written_on: String,
    pub enemy_hero: Option<Hero>,
    pub era: NoteEra,
    /// The note's era is not the newest confirmed one.
    pub is_stale: bool,
}

/// The author's notes on the item. Eras are matched by the instant they start, because
/// ids differ between databases and one instant has several spellings.
fn shown_notes(ctx: &Ctx<'_>, item_id: i64) -> Result<Vec<ShownNote>> {
    let mut eras = BTreeMap::new();
    for era in queries::list_eras(ctx.conn)? {
        eras.insert(parse_instant(&era.started_at)?, era.label);
    }
    let newest = eras.last_key_value().map(|(start, _)| *start);
    let heroes = Heroes::load(ctx)?;
    let mut shown = Vec::new();
    for note in item_notes::notes_for(&ctx.config.item_notes_path, item_id) {
        let started = parse_instant(&note.era_started_at)?;
        shown.push(ShownNote {
            text: note.text,
            written_on: note.written_on,
            enemy_hero: note.enemy_hero_id.map(|hero_id| heroes.get(hero_id)),
            era: NoteEra { label: eras.get(&started).cloned(), started_at: note.era_started_at },
            is_stale: newest != Some(started),
        });
    }
    Ok(shown)
}

// ── Your use ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HeroUse {
    #[serde(flatten)]
    pub hero: Hero,
    pub hero_games: i64,
    #[serde(flatten)]
    pub mine: BuyRateFields,
    pub population_buy_rate: Option<f64>,
    pub population_games: i64,
    /// The hero's item-table row, or None when the item was never bought.
    pub item: Option<ItemRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ItemUse {
    pub reason: Option<EmptyReason>,
    #[serde(flatten)]
    pub mine: BuyRateFields,
    pub games: i64,
    /// Most games first.
    pub heroes: Vec<HeroUse>,
}

/// The account's own use of one item, per hero it plays: how often it buys the item
/// beside the population's rate, and the hero item table's row for it. None for an
/// unknown item.
pub fn item_use(ctx: &Ctx<'_>, scope: &Scope, item_id: i64) -> Result<Option<ItemUse>> {
    if queries::items::item_reference(ctx.conn, item_id)?.is_none() {
        return Ok(None);
    }
    let empty = |reason| ItemUse { reason, mine: buy_rate_fields(0, 0), games: 0, heroes: Vec::new() };
    let Some(scope) = resolved(ctx, scope)? else { return Ok(Some(empty(None))) };
    // There is no population to compare Street Brawl games with.
    if scope.game_mode != GAME_MODE_NORMAL {
        return Ok(Some(empty(Some(EmptyReason::StreetBrawl))));
    }

    let personal = queries::items::personal_item_use(ctx.conn, &scope, item_id)?;
    let snapshot = queries::latest_snapshot_id(ctx.conn)?.unwrap_or(0);
    let population = cached_baseline_item_population(ctx, &scope, snapshot, item_id)?;
    let (heroes, names) = (Heroes::load(ctx)?, ItemNames::load(ctx)?);

    let mut rows = Vec::new();
    for played in &personal {
        let unknown = BuyCount { buyers: None, games: 0 };
        let count = population.counts.heroes.get(&played.hero_id).copied().unwrap_or(unknown);
        let item = if played.item.games > 0 {
            let baseline = cached_baseline_item_stats(ctx, &scope, played.hero_id, snapshot)?;
            Some(item_row(&scope, &played.item, played.hero, &baseline, &names))
        } else {
            None
        };
        rows.push(HeroUse {
            hero: heroes.get(played.hero_id),
            hero_games: played.hero.games,
            mine: buy_rate_fields(played.item.games, played.hero.games),
            population_buy_rate: population_rate(count).map(round_rate),
            population_games: count.games,
            item,
        });
    }
    let games = personal.iter().map(|played| played.hero.games).sum();
    let buyers = personal.iter().map(|played| played.item.games).sum();
    Ok(Some(ItemUse { reason: None, mine: buy_rate_fields(buyers, games), games, heroes: rows }))
}
