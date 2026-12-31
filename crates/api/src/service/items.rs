//! Items on one hero: the player's record and purchase timing, and the popular items they
//! buy less often. Also what a population buy rate covers, shared with the item page.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde::Serialize;
use stats::items::{
    MIN_GAMES_TO_COMPARE, POPULAR_SHARE, RankStatus, bought_clearly_less, buy_rate, compare_item, coverage_share,
    games_to_compare, is_popular, rank_status,
};
use stats::mix::{BaselineSize, Cell, FieldGames, Mix};
use stats::num::round_to;
use stats::{VERDICT_FLOOR, VerdictReason, Z_CLEAR};
use tracker::time::parse_instant;

use super::common::{StatFields, TIME_DP, empty_reason, round_rate};
use super::ranks::{TierName, seasons_between, seasons_of_eras, tier_names};
use super::scoping::{eras_with_ends, resolved};
use crate::queries::items::{
    BaselineItem, Bracket, BuyCount, BuyRateBrackets, FailedCall, HeroBuyCounts, HeroGames, ItemCell, ListedItem,
    PersonalItem, Played, WithAndWithout,
};
use crate::queries::stored::{ALL_TIME, StoredEras};
use crate::scope::{GAME_MODE_NORMAL, NoComparison, Scope, snap_badge_range};
use crate::{Ctx, Result, queries};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ItemRow {
    pub item_id: i64,
    pub item_name: String,
    pub item_image_url: Option<String>,
    pub games: i64,
    pub wins: i64,
    pub avg_purchase_s: Option<f64>,
    pub global_avg_purchase_s: Option<f64>,
    pub purchase_timing_delta_s: Option<f64>,
    /// The player's own record on the hero, which `stats.global_rate` is worked out from.
    pub hero_games: i64,
    pub hero_winrate: Option<f64>,
    /// The field's win rate on the hero with the item and without it. The verdict compares
    /// what the item adds, not these rates.
    pub field_winrate: Option<f64>,
    pub field_winrate_without: Option<f64>,
    /// `global_rate` here is the rate the player would have if the item helped them exactly
    /// as much as it helps the field (`stats::items::compare_item`).
    #[serde(flatten)]
    pub stats: StatFields,
}

pub fn cached_baseline_item_stats(
    ctx: &Ctx<'_>,
    scope: &Scope,
    hero_id: i64,
    snapshot_id: i64,
) -> Result<Arc<BTreeMap<ItemCell, BaselineItem>>> {
    let eras = StoredEras::of(ctx.conn, scope)?;
    let key = format!("{:?}", ("items", snapshot_id, hero_id, &eras, scope.baseline_badges()));
    ctx.caches.snapshot.get_or_load(ctx.conn, key, || {
        let brackets = cached_buy_rate_brackets(ctx, scope, snapshot_id)?;
        Ok(queries::items::baseline_item_stats(ctx.conn, scope, &brackets.era_ids, hero_id, snapshot_id)?)
    })
}

/// One row per item bought on a hero: confirmed calls first, then by the size of the gap.
/// Thin rows are kept and simply earn no verdict.
pub fn items(ctx: &Ctx<'_>, scope: &Scope, hero_id: i64) -> Result<Vec<ItemRow>> {
    let Some(scope) = resolved(ctx, scope)? else { return Ok(Vec::new()) };
    let baseline = match queries::latest_snapshot_id(ctx.conn)? {
        Some(snapshot) => cached_baseline_item_stats(ctx, &scope, hero_id, snapshot)?,
        None => Arc::default(),
    };
    let names = ItemNames::load(ctx)?;
    let hero = queries::items::personal_hero_games(ctx.conn, &scope, hero_id)?;
    let mut rows: Vec<ItemRow> = queries::items::personal_item_stats(ctx.conn, &scope, hero_id)?
        .iter()
        .map(|item| item_row(&scope, item, hero, &baseline, &names))
        .collect();
    let gap = |row: &ItemRow| row.stats.delta.unwrap_or(0.0).abs();
    rows.sort_by(|a, b| {
        (b.stats.verdict.is_clear().cmp(&a.stats.verdict.is_clear()))
            .then(gap(b).total_cmp(&gap(a)))
            .then(b.games.cmp(&a.games))
            .then(a.item_id.cmp(&b.item_id))
    });
    Ok(rows)
}

pub struct ItemNames {
    names: HashMap<i64, String>,
    images: HashMap<i64, Option<String>>,
}

impl ItemNames {
    pub fn load(ctx: &Ctx<'_>) -> Result<Self> {
        Ok(ItemNames { names: queries::item_names(ctx.conn)?, images: queries::item_images(ctx.conn)? })
    }
}

/// What the field does with one item on one hero, weighted to the eras of the player's own
/// games with it.
struct ItemField {
    rate_with: f64,
    rate_without: f64,
    size: BaselineSize,
}

impl ItemField {
    /// None when the hero's own totals are missing for every era the item has rows in.
    fn matched(mine: &BTreeMap<ItemCell, i64>, baseline: &BTreeMap<ItemCell, BaselineItem>) -> Option<Self> {
        // The rarer side decides how much the pair of rates is worth.
        let cells: BTreeMap<ItemCell, (WithAndWithout, i64)> = of_item(mine, baseline)
            .filter_map(|(cell, item)| Some((*cell, item.without?)))
            .map(|(cell, both)| (cell, (both, both.with.games.min(both.without.games))))
            .collect();
        let field =
            cells.iter().map(|(cell, (_, games))| (*cell, FieldGames { games: *games, players: None })).collect();
        let mix = Mix::new(mine, &field)?;
        let rate = |record: HeroGames| record.wins as f64 / record.games as f64;
        Some(ItemField {
            rate_with: mix.mean(|cell| rate(cells[cell].0.with)),
            rate_without: mix.mean(|cell| rate(cells[cell].0.without)),
            size: mix.size,
        })
    }
}

/// The baseline cells of the one item that `mine` is about.
fn of_item<'a>(
    mine: &BTreeMap<ItemCell, i64>,
    baseline: &'a BTreeMap<ItemCell, BaselineItem>,
) -> impl Iterator<Item = (&'a ItemCell, &'a BaselineItem)> {
    let item_id = mine.keys().next().map(|cell| cell.group);
    item_id
        .into_iter()
        .flat_map(|group| baseline.range(Cell { group, era_id: None }..=Cell { group, era_id: Some(i64::MAX) }))
}

/// The field's mean purchase time, matched the same way.
fn matched_purchase_s(mine: &BTreeMap<ItemCell, i64>, baseline: &BTreeMap<ItemCell, BaselineItem>) -> Option<f64> {
    let times: BTreeMap<ItemCell, (f64, i64)> = of_item(mine, baseline)
        .filter_map(|(cell, item)| Some((*cell, (item.avg_purchase_s?, item.matches))))
        .collect();
    let field = times.iter().map(|(cell, (_, games))| (*cell, FieldGames { games: *games, players: None })).collect();
    Some(Mix::new(mine, &field)?.mean(|cell| times[cell].0))
}

/// One item on one hero, the player's record and timing against the baseline's. Shared by
/// the hero's item table and the item page, so they can't differ.
pub fn item_row(
    scope: &Scope,
    item: &PersonalItem,
    hero: HeroGames,
    baseline: &BTreeMap<ItemCell, BaselineItem>,
    names: &ItemNames,
) -> ItemRow {
    let mine: BTreeMap<ItemCell, i64> = item
        .games_by_era
        .iter()
        .map(|(era_id, games)| (Cell { group: item.item_id, era_id: *era_id }, *games))
        .collect();
    let field = ItemField::matched(&mine, baseline);
    let global_avg = matched_purchase_s(&mine, baseline);
    let avg_purchase_s = item.avg_purchase_s();
    let timing_delta = avg_purchase_s.zip(global_avg).map(|(mine, theirs)| mine - theirs);
    ItemRow {
        item_id: item.item_id,
        item_name: queries::name_or_id(&names.names, item.item_id),
        item_image_url: names.images.get(&item.item_id).cloned().flatten(),
        games: item.games,
        wins: item.wins,
        avg_purchase_s: avg_purchase_s.map(round_time),
        global_avg_purchase_s: global_avg.map(round_time),
        purchase_timing_delta_s: timing_delta.map(round_time),
        hero_games: hero.games,
        hero_winrate: (hero.games > 0).then(|| round_rate(hero.wins as f64 / hero.games as f64)),
        field_winrate: field.as_ref().map(|field| round_rate(field.rate_with)),
        field_winrate_without: field.as_ref().map(|field| round_rate(field.rate_without)),
        stats: item_stats(item, hero, field.as_ref(), || {
            let has_rows = of_item(&mine, baseline).next().is_some();
            if has_rows { Some(VerdictReason::NoHeroBaseline) } else { empty_reason(scope) }
        }),
    }
}

fn item_stats(
    item: &PersonalItem,
    hero: HeroGames,
    field: Option<&ItemField>,
    no_field_reason: impl Fn() -> Option<VerdictReason>,
) -> StatFields {
    let Some(field) = field else { return StatFields::alone(item.wins, item.games, no_field_reason()) };
    let compared = compare_item((item.wins, item.games), (hero.wins, hero.games), field.rate_with, field.rate_without);
    match compared {
        Some(compared) => StatFields::against_population(item.wins, item.games, compared, field.size),
        // With enough games with it, what is missing is games without it.
        None => {
            let reason = (item.games >= VERDICT_FLOOR).then_some(VerdictReason::AlwaysBought);
            StatFields { global_matches: field.size.games, ..StatFields::alone(item.wins, item.games, reason) }
        }
    }
}

pub fn round_time(seconds: f64) -> f64 {
    round_to(seconds, TIME_DP)
}

/// The Items tab: reference data only, so it takes no scope.
pub fn item_list(ctx: &Ctx<'_>) -> Result<Vec<ListedItem>> {
    Ok(queries::items::item_list(ctx.conn)?)
}

// ── What a population covers ─────────────────────────────────────────────────

/// Why a section that compares with a population has nothing to list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EmptyReason {
    // The scope selects no population at all.
    StreetBrawl,
    NoComparison,
    NoEras,
    // The stored baselines have nothing usable.
    NoBaseline,
    ThinBaseline,
    NoPurchases,
    // Too small a sample.
    TooFewGames,
    TooFewMatches,
    TooFewPurchases,
    TooFewPlayers,
    // There was enough data, and nothing qualified.
    NoneFound,
    NothingPopular,
    NoneBelow,
}

/// Why a resolved scope selects no stored population, or None when it does. The stored
/// baselines are Normal-only.
pub fn no_population_reason(scope: &Scope) -> Option<EmptyReason> {
    if scope.game_mode != GAME_MODE_NORMAL {
        Some(EmptyReason::StreetBrawl)
    } else if scope.baseline_badges().is_none() {
        Some(EmptyReason::NoComparison)
    } else if scope.baseline_era_ids().is_some_and(<[i64]>::is_empty) {
        Some(EmptyReason::NoEras)
    } else {
        None
    }
}

/// Why there is no bracket to compare with, once the scope is resolved.
pub fn comparison_reason(scope: &Scope) -> Option<NoComparison> {
    scope.resolved_comparison.and_then(|comparison| comparison.badges.err())
}

/// One decade of ranks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RankBracket {
    pub badge_min: i64,
    pub badge_max: i64,
    #[serde(flatten)]
    pub name: TierName,
}

/// Badges 0-9 are games with no recorded rank, so that bracket has no name.
pub fn rank_bracket(names: &BTreeMap<i64, TierName>, badge_min: i64, badge_max: i64) -> RankBracket {
    let name = names.get(&(badge_min / 10)).filter(|_| badge_min >= 10).cloned().unwrap_or_default();
    RankBracket { badge_min, badge_max, name }
}

/// The tier names for games played between two dates.
pub fn tier_names_when(ctx: &Ctx<'_>, played: &Played) -> Result<BTreeMap<i64, TierName>> {
    let seasons = queries::list_ranked_seasons(ctx.conn)?;
    let (first, last) = (parse_instant(&played.first)?, parse_instant(&played.last)?);
    tier_names(ctx, seasons_between(&seasons, Some(first), last)?)
}

/// The decade brackets a badge range covers.
pub fn decades((badge_min, badge_max): (i64, i64)) -> impl Iterator<Item = (i64, i64)> {
    (badge_min..=badge_max).step_by(10).map(|low| snap_badge_range(low, low))
}

/// Why a bracket is not in the numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MissingReason {
    /// The call failed and will be retried.
    FetchFailed,
    /// The era has not been fetched yet.
    NotFetched,
    /// The call worked and returned no item rows.
    NotReported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MissingBracket {
    #[serde(flatten)]
    pub bracket: RankBracket,
    pub reason: MissingReason,
}

/// An era with its brackets. The era fields are all None for all-time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CoveredEra {
    pub era_id: Option<i64>,
    pub label: Option<String>,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub used: Vec<RankBracket>,
    pub missing: Vec<MissingBracket>,
}

/// Which eras and rank brackets a buy rate rests on, which are missing and why, and the
/// share of the scope's games that leaves.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Coverage {
    pub all_time: bool,
    pub games_used: i64,
    pub games_in_scope: i64,
    pub share: Option<f64>,
    pub eras: Vec<CoveredEra>,
}

pub fn coverage(ctx: &Ctx<'_>, scope: &Scope, snapshot: i64, brackets: &BuyRateBrackets) -> Result<Coverage> {
    let games = queries::items::baseline_bracket_games(ctx.conn, scope, &brackets.era_ids, snapshot)?;
    // `brackets` is cached, so a refresh can land between the two reads and a used bracket
    // can be absent here.
    let games_used = brackets.used.iter().filter_map(|bracket| games.get(bracket)).sum();
    let games_in_scope = games.values().sum();
    let missing = missing_brackets(ctx, scope, brackets)?;

    let mut eras = Vec::new();
    match brackets.era_ids.as_slice() {
        [ALL_TIME] => {
            let (used, missing) = brackets_of_era(ctx, None, brackets, &missing)?;
            eras.push(CoveredEra { era_id: None, label: None, started_at: None, ended_at: None, used, missing });
        }
        era_ids => {
            for era in eras_with_ends(ctx, era_ids)? {
                let (used, missing) = brackets_of_era(ctx, Some(era.era_id), brackets, &missing)?;
                eras.push(CoveredEra {
                    era_id: Some(era.era_id),
                    label: Some(era.label),
                    started_at: Some(era.started_at),
                    ended_at: era.ended_at,
                    used,
                    missing,
                });
            }
        }
    }
    Ok(Coverage {
        all_time: scope.baseline_era_ids().is_none(),
        games_used,
        games_in_scope,
        share: coverage_share(games_used, games_in_scope).map(round_rate),
        eras,
    })
}

/// One era's used and missing brackets, named for that era; None is all-time.
fn brackets_of_era(
    ctx: &Ctx<'_>,
    era_id: Option<i64>,
    brackets: &BuyRateBrackets,
    missing: &BTreeMap<Bracket, MissingReason>,
) -> Result<(Vec<RankBracket>, Vec<MissingBracket>)> {
    let era_ids = era_id.map(|id| [id]);
    let names = tier_names(ctx, &seasons_of_eras(ctx, era_ids.as_ref().map(<[i64; 1]>::as_slice))?)?;
    let stored_era = era_id.unwrap_or(0);
    let named = |b: &Bracket| rank_bracket(&names, b.badge_min, b.badge_max);
    let used = brackets.used.iter().filter(|b| b.era_id == stored_era).map(named).collect();
    let missing = missing
        .iter()
        .filter(|(b, _)| b.era_id == stored_era)
        .map(|(b, reason)| MissingBracket { bracket: named(b), reason: *reason })
        .collect();
    Ok((used, missing))
}

/// Why each bracket that should be in the numbers isn't.
///
/// A bracket with data on one side is in `skipped`. One with neither shows up only
/// through a failed call or an era never fetched. When its calls worked, nobody played
/// there and it is not missing.
pub fn missing_brackets(
    ctx: &Ctx<'_>,
    scope: &Scope,
    brackets: &BuyRateBrackets,
) -> Result<BTreeMap<Bracket, MissingReason>> {
    let failed = queries::items::failed_baseline_calls(ctx.conn)?;
    let fetched = queries::items::fetched_baseline_eras(ctx.conn)?;
    let call_failed = |era_id: i64, endpoint: &str, badge_min: i64| {
        failed.contains(&FailedCall { era_id, endpoint: endpoint.to_string(), badge_min })
    };
    let reason = |bracket: &Bracket| {
        let Bracket { era_id, badge_min, .. } = *bracket;
        let skipped = brackets.skipped.contains(bracket);
        // Item stats never cover games with no recorded rank, so a retry of a failed
        // call would not fill this bracket.
        let unranked = badge_min < 10;
        if !unranked && (call_failed(era_id, "item-stats", badge_min) || call_failed(era_id, "hero-stats", 0)) {
            Some(MissingReason::FetchFailed)
        } else if skipped {
            Some(MissingReason::NotReported)
        } else {
            (!unranked && !fetched.contains(&era_id)).then_some(MissingReason::NotFetched)
        }
    };

    let Some(badges) = scope.baseline_badges() else { return Ok(BTreeMap::new()) };
    let expected = brackets.era_ids.iter().flat_map(|era_id| {
        decades(badges).map(|(badge_min, badge_max)| Bracket { era_id: *era_id, badge_min, badge_max })
    });
    Ok(expected
        .chain(brackets.skipped.iter().copied())
        .filter(|bracket| !brackets.used.contains(bracket))
        .filter_map(|bracket| Some((bracket, reason(&bracket)?)))
        .collect())
}

/// A hero's population buy rate, or None when it isn't solid enough to rank.
pub fn population_rate(count: BuyCount) -> Option<f64> {
    if rank_status(count.buyers, count.games) != RankStatus::Ranked {
        return None;
    }
    buy_rate(count.buyers, count.games)
}

/// A player's own buy rate with its interval: one yes or no per game, so Wilson.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct BuyRateFields {
    pub buyers: i64,
    pub buy_rate: Option<f64>,
    pub ci_low: f64,
    pub ci_high: f64,
}

pub fn buy_rate_fields(buyers: i64, games: i64) -> BuyRateFields {
    let (low, high) = stats::wilson_interval(buyers, games, Z_CLEAR);
    BuyRateFields {
        buyers,
        buy_rate: buy_rate(Some(buyers), games).map(round_rate),
        ci_low: round_rate(low),
        ci_high: round_rate(high),
    }
}

// ── Popular items bought less often ──────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PopularItem {
    pub item_id: i64,
    pub name: String,
    pub image_url: Option<String>,
    pub games: i64,
    #[serde(flatten)]
    pub mine: BuyRateFields,
    pub population_buy_rate: f64,
    pub population_games: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PopularItems {
    pub reason: Option<EmptyReason>,
    pub comparison_reason: Option<NoComparison>,
    pub games: i64,
    pub games_minimum: i64,
    pub games_needed: Option<i64>,
    pub popular_share: f64,
    /// How many popular items were compared; None when none were.
    pub popular_count: Option<i64>,
    pub population_games: Option<i64>,
    pub coverage: Option<Coverage>,
    pub items: Vec<PopularItem>,
}

impl PopularItems {
    fn empty(games: i64) -> Self {
        PopularItems {
            reason: None,
            comparison_reason: None,
            games,
            games_minimum: MIN_GAMES_TO_COMPARE,
            games_needed: None,
            popular_share: POPULAR_SHARE,
            popular_count: None,
            population_games: None,
            coverage: None,
            items: Vec::new(),
        }
    }

    fn because(self, reason: EmptyReason) -> Self {
        PopularItems { reason: Some(reason), ..self }
    }
}

/// Finding them reads the whole item table, and every hero and item needs the same ones.
pub fn cached_buy_rate_brackets(ctx: &Ctx<'_>, scope: &Scope, snapshot_id: i64) -> Result<Arc<BuyRateBrackets>> {
    let eras = StoredEras::of(ctx.conn, scope)?;
    let key = format!("{:?}", ("buy_rate_brackets", snapshot_id, &eras, scope.baseline_badges()));
    ctx.caches
        .snapshot
        .get_or_load(ctx.conn, key, || Ok(queries::items::buy_rate_brackets(ctx.conn, scope, &eras, snapshot_id)?))
}

pub fn cached_baseline_hero_buy_counts(
    ctx: &Ctx<'_>,
    scope: &Scope,
    snapshot_id: i64,
    hero_id: i64,
) -> Result<Arc<HeroBuyCounts>> {
    let eras = StoredEras::of(ctx.conn, scope)?;
    let key = format!("{:?}", ("hero_buy_counts", snapshot_id, hero_id, &eras, scope.baseline_badges()));
    ctx.caches.snapshot.get_or_load(ctx.conn, key, || {
        let brackets = (*cached_buy_rate_brackets(ctx, scope, snapshot_id)?).clone();
        Ok(queries::items::baseline_hero_buy_counts(ctx.conn, brackets, snapshot_id, hero_id)?)
    })
}

/// Items popular on a hero in the baseline population that the player buys clearly less
/// often, or the reason there are none. It describes a difference and gives no verdict.
pub fn popular_items(ctx: &Ctx<'_>, scope: &Scope, hero_id: i64) -> Result<PopularItems> {
    let Some(scope) = resolved(ctx, scope)? else {
        let out = PopularItems { games_needed: Some(games_to_compare(0)), ..PopularItems::empty(0) };
        return Ok(out.because(EmptyReason::TooFewGames));
    };
    let games = queries::items::personal_hero_games(ctx.conn, &scope, hero_id)?.games;
    let mut out = PopularItems::empty(games);
    if let Some(reason) = no_population_reason(&scope) {
        if reason == EmptyReason::NoComparison {
            out.comparison_reason = comparison_reason(&scope);
        }
        return Ok(out.because(reason));
    }

    // Snapshot ids start at 1, so 0 has no rows.
    let snapshot = queries::latest_snapshot_id(ctx.conn)?.unwrap_or(0);
    let population = cached_baseline_hero_buy_counts(ctx, &scope, snapshot, hero_id)?;
    out.population_games = Some(population.games);
    out.coverage = Some(coverage(ctx, &scope, snapshot, &population.brackets)?);
    // A baseline problem is named first: more games would not fix it.
    if population.games == 0 {
        return Ok(out.because(EmptyReason::NoBaseline));
    }
    if BaselineSize::from(population.games).thin_reason().is_some() {
        return Ok(out.because(EmptyReason::ThinBaseline));
    }
    let games_needed = games_to_compare(games);
    out.games_needed = Some(games_needed);
    if games_needed > 0 {
        return Ok(out.because(EmptyReason::TooFewGames));
    }

    let popular = popular_on_hero(ctx, &population)?;
    let bought: HashMap<i64, i64> = queries::items::personal_item_stats(ctx.conn, &scope, hero_id)?
        .into_iter()
        .map(|item| (item.item_id, item.games))
        .collect();
    out.popular_count = Some(popular.len() as i64);
    for (item, rate) in popular {
        let buyers = bought.get(&item.item_id).copied().unwrap_or(0);
        if bought_clearly_less(buyers, games, rate) {
            out.items.push(PopularItem {
                item_id: item.item_id,
                name: item.name,
                image_url: item.image_url,
                games,
                mine: buy_rate_fields(buyers, games),
                population_buy_rate: round_rate(rate),
                population_games: population.games,
            });
        }
    }
    if !out.items.is_empty() {
        return Ok(out);
    }
    let nothing_popular = out.popular_count == Some(0);
    Ok(out.because(if nothing_popular { EmptyReason::NothingPopular } else { EmptyReason::NoneBelow }))
}

/// Every popular item still in the shop with its population buy rate, most popular first.
/// `item_list` already leaves out the items with only an internal name.
fn popular_on_hero(ctx: &Ctx<'_>, population: &HeroBuyCounts) -> Result<Vec<(ListedItem, f64)>> {
    let mut popular: Vec<(ListedItem, f64)> = queries::items::item_list(ctx.conn)?
        .into_iter()
        .filter(|item| item.is_disabled != Some(true))
        .filter_map(|item| {
            let rate = buy_rate(population.buyers.get(&item.item_id).copied(), population.games);
            rate.filter(|_| is_popular(rate)).map(|rate| (item, rate))
        })
        .collect();
    popular.sort_by(|(a, rate_a), (b, rate_b)| {
        rate_b.total_cmp(rate_a).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(popular)
}
