//! Item purchases, personal and baseline.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, Row, params_from_iter};
use serde::Serialize;
use stats::bought_against::PlayerGame;
use stats::mix::Cell;
use tracker::db::{placeholders, query_all};

use super::stored::StoredEras;
use super::{Sql, badge_clause, baseline_badge_clause, baseline_time_clause, time_clause};
use crate::scope::{Scope, is_full_range};

type Rows<T> = rusqlite::Result<T>;

// ── Bought against ───────────────────────────────────────────────────────────

/// When the first and the last of some matches were played.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Played {
    pub first: String,
    pub last: String,
}

/// The input of `stats::bought_against` for one item, and what it covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoughtAgainstPopulation {
    /// One per player. Those with no recorded purchase at all are left out: what they
    /// bought is unknown, not nothing.
    pub games: Vec<PlayerGame>,
    /// Player-games that bought each item, for every item.
    pub purchases_by_item: HashMap<i64, i64>,
    pub matches: i64,
    pub unranked_matches_left_out: i64,
    /// The matches with a rank inside a narrowed range.
    pub ranked: Option<Played>,
}

/// Live from the ingested matches at the baseline eras and ranks. Unlike the other live
/// baselines it includes the scoped account, so nothing here depends on who is asking.
pub fn bought_against_population(conn: &Connection, scope: &Scope, item_id: i64) -> Rows<BoughtAgainstPopulation> {
    let mut in_eras = Sql::new(" WHERE m.game_mode = ? AND m.duration_s > 0", [Value::from(scope.game_mode.clone())]);
    in_eras.push(baseline_time_clause(scope, "m"));
    let lineups = lineups(conn, &in_eras)?;

    let mut in_range = in_eras;
    in_range.push(baseline_badge_clause(scope, "mp.team", "m"));
    let purchases = " FROM match_players mp \
         JOIN matches m ON m.match_id = mp.match_id \
         JOIN match_item_purchases ip ON ip.match_id = mp.match_id AND ip.player_slot = mp.player_slot";

    let mut players = Sql::new(
        format!("SELECT mp.match_id, mp.team, mp.hero_id, m.era_id, MAX(ip.item_id = ?) AS bought{purchases}"),
        [item_id.into()],
    );
    players.push(in_range.clone()).push_text(" GROUP BY mp.match_id, mp.player_slot");
    let games = query_all(conn, &players.text, &players.params, |row| {
        let (match_id, team): (i64, i64) = (row.get(0)?, row.get(1)?);
        Ok(PlayerGame {
            match_id,
            group: (row.get(2)?, row.get(3)?),
            // Team is 0 or 1.
            enemy_heroes: lineups.get(&(match_id, 1 - team)).cloned().unwrap_or_default(),
            bought: row.get(4)?,
        })
    })?;

    let sql = format!("SELECT ip.item_id, COUNT(*) AS n{purchases}{} GROUP BY ip.item_id", in_range.text);
    let purchases_by_item = query_all(conn, &sql, &in_range.params, |row| Ok((row.get(0)?, row.get(1)?)))?;

    Ok(BoughtAgainstPopulation {
        matches: games.iter().map(|game| game.match_id).collect::<HashSet<_>>().len() as i64,
        games,
        purchases_by_item: purchases_by_item.into_iter().collect(),
        unranked_matches_left_out: unranked_matches_left_out(conn, scope)?,
        ranked: ranked_matches_played(conn, scope)?,
    })
}

/// The heroes of each (match, team). The rank range is ignored here: a buyer in range can
/// face a team outside it.
fn lineups(conn: &Connection, in_eras: &Sql) -> Rows<HashMap<(i64, i64), BTreeSet<i64>>> {
    let sql = format!(
        "SELECT mp.match_id, mp.team, mp.hero_id FROM match_players mp \
         JOIN matches m ON m.match_id = mp.match_id{}",
        in_eras.text
    );
    let mut lineups: HashMap<(i64, i64), BTreeSet<i64>> = HashMap::new();
    for (team, hero) in query_all(conn, &sql, &in_eras.params, |row| Ok(((row.get(0)?, row.get(1)?), row.get(2)?)))? {
        lineups.entry(team).or_default().insert(hero);
    }
    Ok(lineups)
}

/// The baseline's badge range when it is narrower than the whole ladder.
fn narrowed_badges(scope: &Scope) -> Option<(i64, i64)> {
    scope.baseline_badges().filter(|(badge_min, badge_max)| !is_full_range(*badge_min, *badge_max))
}

/// When the matches with a rank inside a narrowed range were played, so that the range
/// can be named in the ladder of that time.
fn ranked_matches_played(conn: &Connection, scope: &Scope) -> Rows<Option<Played>> {
    let Some((badge_min, badge_max)) = narrowed_badges(scope) else { return Ok(None) };
    let mut sql = Sql::new(
        "SELECT MIN(m.start_time), MAX(m.start_time) \
         FROM match_players mp JOIN matches m ON m.match_id = mp.match_id \
         WHERE m.game_mode = ? AND m.duration_s > 0",
        [scope.game_mode.clone().into()],
    );
    // Badges 0-9 are matches with no recorded rank, whatever their date.
    let ranked = Scope { badge_min: badge_min.max(10), badge_max, ..scope.clone() };
    sql.push(baseline_time_clause(scope, "m")).push(badge_clause(&ranked, "mp.team", "m"));
    let (first, last): (Option<String>, Option<String>) =
        conn.query_row(&sql.text, params_from_iter(&sql.params), |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(first.zip(last).map(|(first, last)| Played { first, last }))
}

/// Matches that the rank range drops only because they carry no rank: badge 0 (every
/// match since August 2026) or NULL. A range starting at 0 keeps the badge-0 ones, and
/// the full range drops nothing.
fn unranked_matches_left_out(conn: &Connection, scope: &Scope) -> Rows<i64> {
    let Some((badge_min, _)) = narrowed_badges(scope) else { return Ok(0) };
    let mut sql = Sql::new(
        "SELECT COUNT(*) FROM matches m WHERE m.game_mode = ? AND m.duration_s > 0 \
         AND COALESCE(m.average_badge_team0, 0) = 0 AND COALESCE(m.average_badge_team1, 0) = 0 \
         AND COALESCE(m.average_badge_team0, -1) < ?",
        [scope.game_mode.clone().into(), badge_min.into()],
    );
    sql.push(baseline_time_clause(scope, "m"));
    conn.query_row(&sql.text, params_from_iter(&sql.params), |row| row.get(0))
}

// ── The player's own purchases ───────────────────────────────────────────────

/// The player's record on one hero in the games they bought an item.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PersonalItem {
    pub item_id: i64,
    pub games: i64,
    pub wins: i64,
    pub games_by_era: BTreeMap<Option<i64>, i64>,
    purchase_s: f64,
    timed: i64,
}

impl PersonalItem {
    pub fn avg_purchase_s(&self) -> Option<f64> {
        (self.timed > 0).then_some(self.purchase_s / self.timed as f64)
    }

    /// Add one era's games, from five columns starting at `first`: the era, the games, the
    /// wins, the summed purchase times and how many there were.
    fn add_era(&mut self, row: &Row<'_>, first: usize) -> Rows<()> {
        let (era_id, games) = (row.get(first)?, row.get::<_, i64>(first + 1)?);
        self.games += games;
        self.wins += row.get::<_, i64>(first + 2)?;
        self.purchase_s += row.get::<_, Option<f64>>(first + 3)?.unwrap_or(0.0);
        self.timed += row.get::<_, i64>(first + 4)?;
        if games > 0 {
            self.games_by_era.insert(era_id, games);
        }
        Ok(())
    }
}

pub fn personal_item_stats(conn: &Connection, scope: &Scope, hero_id: i64) -> Rows<Vec<PersonalItem>> {
    let mut sql = Sql::new(
        "SELECT ip.item_id, m.era_id, COUNT(*), SUM(mp.won), \
         CAST(SUM(ip.purchase_time_s) AS REAL), COUNT(ip.purchase_time_s) \
         FROM match_players mp \
         JOIN match_item_purchases ip ON ip.match_id = mp.match_id AND ip.player_slot = mp.player_slot \
         JOIN matches m ON m.match_id = mp.match_id \
         WHERE mp.account_id = ? AND mp.hero_id = ? AND m.game_mode = ?",
        [scope.account_id.into(), hero_id.into(), scope.game_mode.clone().into()],
    );
    sql.push(time_clause(scope, "m"))
        .push(badge_clause(scope, "mp.team", "m"))
        .push_text(" GROUP BY ip.item_id, m.era_id");
    let mut items: BTreeMap<i64, PersonalItem> = BTreeMap::new();
    let mut statement = conn.prepare(&sql.text)?;
    let mut rows = statement.query(params_from_iter(&sql.params))?;
    while let Some(row) = rows.next()? {
        let item_id = row.get(0)?;
        items.entry(item_id).or_insert(PersonalItem { item_id, ..Default::default() }).add_era(row, 1)?;
    }
    Ok(items.into_values().collect())
}

/// The account's games and wins on a hero.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeroGames {
    pub games: i64,
    pub wins: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HeroItemUse {
    pub hero_id: i64,
    /// Analyzed games on the hero. A discovery summary has no purchases, and counting it
    /// would read as "didn't buy".
    pub hero: HeroGames,
    /// Equal to `personal_item_stats`' row, except that `games` can be 0 here.
    pub item: PersonalItem,
}

/// One item across every hero the account played, most games first.
pub fn personal_item_use(conn: &Connection, scope: &Scope, item_id: i64) -> Rows<Vec<HeroItemUse>> {
    let mut sql = Sql::new(
        "SELECT mp.hero_id, COUNT(*), SUM(mp.won), \
         m.era_id, COUNT(ip.item_id), COALESCE(SUM(CASE WHEN ip.item_id IS NOT NULL THEN mp.won END), 0), \
         CAST(SUM(ip.purchase_time_s) AS REAL), COUNT(ip.purchase_time_s) \
         FROM match_players mp \
         JOIN matches m ON m.match_id = mp.match_id \
         LEFT JOIN match_item_purchases ip \
           ON ip.match_id = mp.match_id AND ip.player_slot = mp.player_slot AND ip.item_id = ? \
         WHERE mp.account_id = ? AND m.game_mode = ?",
        [item_id.into(), scope.account_id.into(), scope.game_mode.clone().into()],
    );
    sql.push(time_clause(scope, "m"))
        .push(badge_clause(scope, "mp.team", "m"))
        .push_text(" GROUP BY mp.hero_id, m.era_id");
    let mut heroes: BTreeMap<i64, HeroItemUse> = BTreeMap::new();
    let mut statement = conn.prepare(&sql.text)?;
    let mut rows = statement.query(params_from_iter(&sql.params))?;
    while let Some(row) = rows.next()? {
        let hero_id = row.get(0)?;
        let item = PersonalItem { item_id, ..Default::default() };
        let used = heroes.entry(hero_id).or_insert(HeroItemUse { hero_id, hero: HeroGames::default(), item });
        used.hero.games += row.get::<_, i64>(1)?;
        used.hero.wins += row.get::<_, i64>(2)?;
        used.item.add_era(row, 3)?;
    }
    let mut heroes: Vec<_> = heroes.into_values().collect();
    heroes.sort_by_key(|used| std::cmp::Reverse(used.hero.games));
    Ok(heroes)
}

/// The account's analyzed games on one hero: `HeroItemUse::hero` without an item.
pub fn personal_hero_games(conn: &Connection, scope: &Scope, hero_id: i64) -> Rows<HeroGames> {
    let mut sql = Sql::new(
        "SELECT COUNT(*), COALESCE(SUM(mp.won), 0) FROM match_players mp JOIN matches m ON m.match_id = mp.match_id \
         WHERE mp.account_id = ? AND mp.hero_id = ? AND m.game_mode = ?",
        [scope.account_id.into(), hero_id.into(), scope.game_mode.clone().into()],
    );
    sql.push(time_clause(scope, "m")).push(badge_clause(scope, "mp.team", "m"));
    conn.query_row(&sql.text, params_from_iter(&sql.params), |row| {
        Ok(HeroGames { games: row.get(0)?, wins: row.get(1)? })
    })
}

// ── Stored baselines ─────────────────────────────────────────────────────────

/// An item in one era. Its group is the item.
pub type ItemCell = Cell<i64>;

/// The field's record with an item on one hero in one era.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BaselineItem {
    pub wins: i64,
    pub matches: i64,
    /// Weighted by matches across brackets.
    pub avg_purchase_s: Option<f64>,
    /// The hero's games without the item, in the brackets where both counts are known. None
    /// when the hero's own totals are missing there, or don't fit because the two calls were
    /// made on different days.
    pub without: Option<WithAndWithout>,
}

/// Wins and games on a hero, with an item and without it, over the same brackets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WithAndWithout {
    pub with: HeroGames,
    pub without: HeroGames,
}

/// The population's record per item and era on one hero, summed over every stored bracket
/// inside the badge range. `era_ids` are those of `buy_rate_brackets`, so that a hero whose
/// rows happen to be complete isn't read differently from the rest.
pub fn baseline_item_stats(
    conn: &Connection,
    scope: &Scope,
    era_ids: &[i64],
    hero_id: i64,
    snapshot_id: i64,
) -> Rows<BTreeMap<ItemCell, BaselineItem>> {
    let Some(badges) = scope.baseline_badges() else { return Ok(BTreeMap::new()) };
    let of_hero = |select: &str| -> Sql {
        let mut sql = Sql::new(
            format!("{select} WHERE snapshot_id = ? AND hero_id = ?"),
            [snapshot_id, hero_id].map(Value::from),
        );
        sql.push(stored_in(era_ids, badges));
        sql
    };
    let totals = of_hero("SELECT era_id, badge_min, badge_max, wins, matches FROM baseline_hero_totals");
    let totals: HashMap<Bracket, HeroGames> = query_all(conn, &totals.text, &totals.params, |row| {
        Ok((read_bracket(row)?, HeroGames { wins: row.get(3)?, games: row.get(4)? }))
    })?
    .into_iter()
    .collect();
    let items = of_hero(
        "SELECT era_id, badge_min, badge_max, item_id, wins, matches, avg_purchase_s FROM baseline_hero_item_stats",
    );
    let items = query_all(conn, &items.text, &items.params, |row| {
        let record = HeroGames { wins: row.get(4)?, games: row.get(5)? };
        Ok((read_bracket(row)?, row.get::<_, i64>(3)?, record, row.get::<_, Option<f64>>(6)?))
    })?;

    let mut sums: BTreeMap<ItemCell, ItemSum> = BTreeMap::new();
    for (bracket, item_id, record, purchase_s) in items {
        let sum = sums.entry(Cell { group: item_id, era_id: Some(bracket.era_id) }).or_default();
        sum.add(record, purchase_s, totals.get(&bracket).copied());
    }
    Ok(sums.into_iter().map(|(cell, sum)| (cell, sum.into())).collect())
}

#[derive(Default)]
struct ItemSum {
    all: HeroGames,
    purchase_s: f64,
    timed: i64,
    /// Over the brackets that have the hero's totals: the item's record, and the hero's.
    matched: HeroGames,
    hero: HeroGames,
}

impl ItemSum {
    fn add(&mut self, record: HeroGames, purchase_s: Option<f64>, hero: Option<HeroGames>) {
        self.all.add(record);
        if let Some(seconds) = purchase_s {
            self.purchase_s += seconds * record.games as f64;
            self.timed += record.games;
        }
        if let Some(hero) = hero {
            self.matched.add(record);
            self.hero.add(hero);
        }
    }
}

impl HeroGames {
    fn add(&mut self, other: HeroGames) {
        self.games += other.games;
        self.wins += other.wins;
    }
}

impl From<ItemSum> for BaselineItem {
    fn from(sum: ItemSum) -> Self {
        let without = HeroGames { games: sum.hero.games - sum.matched.games, wins: sum.hero.wins - sum.matched.wins };
        let fits = without.games > 0 && (0..=without.games).contains(&without.wins);
        BaselineItem {
            wins: sum.all.wins,
            matches: sum.all.games,
            avg_purchase_s: (sum.timed > 0).then_some(sum.purchase_s / sum.timed as f64),
            without: fits.then_some(WithAndWithout { with: sum.matched, without }),
        }
    }
}

/// Keeps the rows of these eras inside the badge range.
fn stored_in(era_ids: &[i64], (badge_min, badge_max): (i64, i64)) -> Sql {
    let text = format!(" AND era_id IN ({}) AND badge_min >= ? AND badge_max <= ?", placeholders(era_ids.len()));
    Sql::new(text, era_ids.iter().copied().chain([badge_min, badge_max]).map(Value::from))
}

/// One stored piece of the baseline. Era 0 is all-time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Bracket {
    pub era_id: i64,
    pub badge_min: i64,
    pub badge_max: i64,
}

fn era_badges<'a>(brackets: impl IntoIterator<Item = &'a Bracket>) -> BTreeSet<(i64, i64)> {
    brackets.into_iter().map(|bracket| (bracket.era_id, bracket.badge_min)).collect()
}

fn read_bracket(row: &Row<'_>) -> Rows<Bracket> {
    Ok(Bracket { era_id: row.get(0)?, badge_min: row.get(1)?, badge_max: row.get(2)? })
}

/// The brackets of a scope that a buy rate can rest on. A bracket needs item rows AND
/// hero totals: counting its games but not its purchases, or the reverse, would bend the
/// rate. One with neither is in neither list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuyRateBrackets {
    /// The eras to add up: `[0]` when all-time has rows of its own.
    pub era_ids: Vec<i64>,
    pub used: Vec<Bracket>,
    /// Only one of the two sides has rows.
    pub skipped: Vec<Bracket>,
}

pub fn buy_rate_brackets(
    conn: &Connection,
    scope: &Scope,
    eras: &StoredEras,
    snapshot_id: i64,
) -> Rows<BuyRateBrackets> {
    let Some(badges) = scope.baseline_badges() else { return Ok(BuyRateBrackets::default()) };
    let brackets = |table: &str| -> Rows<BTreeSet<Bracket>> {
        let mut sql = Sql::new(
            format!("SELECT DISTINCT era_id, badge_min, badge_max FROM {table} WHERE snapshot_id = ?"),
            [snapshot_id.into()],
        );
        sql.push(stored_in(&eras.candidates(), badges));
        Ok(query_all(conn, &sql.text, &sql.params, read_bracket)?.into_iter().collect())
    };
    let mut items = brackets("baseline_hero_item_stats")?;
    let mut totals = brackets("baseline_hero_totals")?;
    let era_ids = eras.choose(&[&era_badges(&items), &era_badges(&totals)]);
    items.retain(|bracket| era_ids.contains(&bracket.era_id));
    totals.retain(|bracket| era_ids.contains(&bracket.era_id));
    Ok(BuyRateBrackets {
        used: items.intersection(&totals).copied().collect(),
        skipped: items.symmetric_difference(&totals).copied().collect(),
        era_ids,
    })
}

/// Keeps only the given brackets, of which there must be at least one.
fn in_brackets(brackets: &[Bracket]) -> Sql {
    let rows = vec!["(?, ?, ?)"; brackets.len()].join(",");
    Sql::new(
        format!(" AND (era_id, badge_min, badge_max) IN (VALUES {rows})"),
        brackets.iter().flat_map(|b| [b.era_id, b.badge_min, b.badge_max]).map(Value::from),
    )
}

/// `select` (which ends in a WHERE), limited to the brackets and grouped by `group_by`,
/// as one value per id.
fn by_id_in_brackets<T: rusqlite::types::FromSql>(
    conn: &Connection,
    select: Sql,
    brackets: &[Bracket],
    group_by: &str,
) -> Rows<BTreeMap<i64, T>> {
    let mut sql = select;
    sql.push(in_brackets(brackets)).push_text(&format!(" GROUP BY {group_by}"));
    Ok(query_all(conn, &sql.text, &sql.params, |row| Ok((row.get(0)?, row.get(1)?)))?.into_iter().collect())
}

/// How many of a hero's baseline games included an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuyCount {
    /// None when the API reported no row: it leaves out pairs under 20 matches, which is
    /// not zero (data-model.md, "Buy rate").
    pub buyers: Option<i64>,
    pub games: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemBuyCounts {
    pub heroes: BTreeMap<i64, BuyCount>,
    pub brackets: BuyRateBrackets,
}

/// One item's buy count on every hero. Both numbers cover exactly the `used` brackets.
pub fn baseline_buy_counts(
    conn: &Connection,
    brackets: BuyRateBrackets,
    snapshot_id: i64,
    item_id: i64,
) -> Rows<ItemBuyCounts> {
    if brackets.used.is_empty() {
        return Ok(ItemBuyCounts { heroes: BTreeMap::new(), brackets });
    }
    let buyers = Sql::new(
        "SELECT hero_id, SUM(matches) AS buyers FROM baseline_hero_item_stats WHERE snapshot_id = ? AND item_id = ?",
        [snapshot_id.into(), item_id.into()],
    );
    let buyers: BTreeMap<i64, i64> = by_id_in_brackets(conn, buyers, &brackets.used, "hero_id")?;
    let games = Sql::new(
        "SELECT hero_id, SUM(matches) AS games FROM baseline_hero_totals WHERE snapshot_id = ?",
        [snapshot_id.into()],
    );
    let heroes = by_id_in_brackets(conn, games, &brackets.used, "hero_id")?
        .into_iter()
        .map(|(hero_id, games)| (hero_id, BuyCount { buyers: buyers.get(&hero_id).copied(), games }))
        .collect();
    Ok(ItemBuyCounts { heroes, brackets })
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ItemPopulation {
    pub counts: ItemBuyCounts,
    /// Mean purchase time by hero, weighted by buyers over the same brackets.
    pub purchase_times: BTreeMap<i64, Option<f64>>,
}

pub fn baseline_item_population(
    conn: &Connection,
    brackets: BuyRateBrackets,
    snapshot_id: i64,
    item_id: i64,
) -> Rows<ItemPopulation> {
    let counts = baseline_buy_counts(conn, brackets, snapshot_id, item_id)?;
    if counts.brackets.used.is_empty() {
        return Ok(ItemPopulation { counts, purchase_times: BTreeMap::new() });
    }
    // A row without a time carries no weight.
    let times = Sql::new(
        "SELECT hero_id, SUM(avg_purchase_s * matches) \
           / NULLIF(SUM(CASE WHEN avg_purchase_s IS NOT NULL THEN matches END), 0) AS avg_purchase_s \
         FROM baseline_hero_item_stats WHERE snapshot_id = ? AND item_id = ?",
        [snapshot_id.into(), item_id.into()],
    );
    let purchase_times = by_id_in_brackets(conn, times, &counts.brackets.used, "hero_id")?;
    Ok(ItemPopulation { counts, purchase_times })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeroBuyCounts {
    pub games: i64,
    /// By item. One the API reported no row for is absent, not 0.
    pub buyers: BTreeMap<i64, i64>,
    pub brackets: BuyRateBrackets,
}

/// `baseline_buy_counts` turned around: every item's buy count on one hero.
pub fn baseline_hero_buy_counts(
    conn: &Connection,
    brackets: BuyRateBrackets,
    snapshot_id: i64,
    hero_id: i64,
) -> Rows<HeroBuyCounts> {
    if brackets.used.is_empty() {
        return Ok(HeroBuyCounts { brackets, ..Default::default() });
    }
    let mut games = Sql::new(
        "SELECT COALESCE(SUM(matches), 0) FROM baseline_hero_totals WHERE snapshot_id = ? AND hero_id = ?",
        [snapshot_id.into(), hero_id.into()],
    );
    games.push(in_brackets(&brackets.used));
    let games = conn.query_row(&games.text, params_from_iter(&games.params), |row| row.get(0))?;
    let buyers = Sql::new(
        "SELECT item_id, SUM(matches) AS buyers FROM baseline_hero_item_stats WHERE snapshot_id = ? AND hero_id = ?",
        [snapshot_id.into(), hero_id.into()],
    );
    let buyers = by_id_in_brackets(conn, buyers, &brackets.used, "item_id")?;
    Ok(HeroBuyCounts { games, buyers, brackets })
}

/// Player-games in every bracket the scope's baseline asks for, whether or not its item
/// call worked.
pub fn baseline_bracket_games(
    conn: &Connection,
    scope: &Scope,
    era_ids: &[i64],
    snapshot_id: i64,
) -> Rows<BTreeMap<Bracket, i64>> {
    let Some(badges) = scope.baseline_badges() else { return Ok(BTreeMap::new()) };
    let mut sql = Sql::new(
        "SELECT era_id, badge_min, badge_max, SUM(matches) AS games FROM baseline_hero_totals WHERE snapshot_id = ?",
        [snapshot_id.into()],
    );
    sql.push(stored_in(era_ids, badges)).push_text(" GROUP BY era_id, badge_min, badge_max");
    Ok(query_all(conn, &sql.text, &sql.params, |row| Ok((read_bracket(row)?, row.get(3)?)))?.into_iter().collect())
}

/// A baseline call waiting for a retry.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FailedCall {
    pub era_id: i64,
    pub endpoint: String,
    pub badge_min: i64,
}

pub fn failed_baseline_calls(conn: &Connection) -> Rows<HashSet<FailedCall>> {
    let rows = query_all(conn, "SELECT era_id, endpoint, badge_min FROM baseline_fetch_failures", &[], |row| {
        Ok(FailedCall { era_id: row.get(0)?, endpoint: row.get(1)?, badge_min: row.get(2)? })
    })?;
    Ok(rows.into_iter().collect())
}

/// The (era, lower badge) of the matchup calls waiting for a retry.
pub fn failed_matchup_calls(conn: &Connection, same_lane: bool) -> Rows<BTreeSet<(i64, i64)>> {
    let sql = "SELECT era_id, badge_min FROM baseline_fetch_failures \
               WHERE endpoint = 'hero-counter-stats' AND same_lane = ?";
    let rows = query_all(conn, sql, &[same_lane.into()], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.into_iter().collect())
}

/// The eras (0 is all-time) whose baseline calls have all been made at least once.
pub fn fetched_baseline_eras(conn: &Connection) -> Rows<HashSet<i64>> {
    Ok(query_all(conn, "SELECT era_id FROM baseline_refresh_state", &[], |row| row.get(0))?.into_iter().collect())
}

// ── Reference data ───────────────────────────────────────────────────────────

/// An item's stored reference fields. Those not loaded yet are None.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemReference {
    pub item_id: i64,
    pub name: String,
    pub image_url: Option<String>,
    pub tier: Option<i64>,
    pub slot_type: Option<String>,
    pub cost: Option<i64>,
    pub is_active: Option<bool>,
    pub is_disabled: Option<bool>,
    pub details_json: Option<String>,
}

pub fn item_reference(conn: &Connection, item_id: i64) -> Rows<Option<ItemReference>> {
    conn.query_row(
        "SELECT item_id, name, image_url, tier, slot_type, cost, is_active, is_disabled, details_json \
         FROM items WHERE item_id = ?",
        [item_id],
        |row| {
            Ok(ItemReference {
                item_id: row.get(0)?,
                name: row.get(1)?,
                image_url: row.get(2)?,
                tier: row.get(3)?,
                slot_type: row.get(4)?,
                cost: row.get(5)?,
                is_active: row.get(6)?,
                is_disabled: row.get(7)?,
                details_json: row.get(8)?,
            })
        },
    )
    .optional()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ListedItem {
    pub item_id: i64,
    pub name: String,
    pub image_url: Option<String>,
    pub tier: Option<i64>,
    pub slot_type: Option<String>,
    pub is_disabled: Option<bool>,
}

/// Every shop item with a readable name, by tier then name. Some items have only an
/// internal `upgrade_...` id as their name (docs/api-findings.md).
pub fn item_list(conn: &Connection) -> Rows<Vec<ListedItem>> {
    query_all(
        conn,
        "SELECT item_id, name, image_url, tier, slot_type, is_disabled FROM items \
         WHERE name NOT GLOB 'upgrade_*' ORDER BY tier, name",
        &[],
        |row| {
            Ok(ListedItem {
                item_id: row.get(0)?,
                name: row.get(1)?,
                image_url: row.get(2)?,
                tier: row.get(3)?,
                slot_type: row.get(4)?,
                is_disabled: row.get(5)?,
            })
        },
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Component {
    pub item_id: i64,
    pub name: String,
    pub image_url: Option<String>,
}

/// The items an item is built from, cheapest first.
pub fn item_components(conn: &Connection, item_id: i64) -> Rows<Vec<Component>> {
    query_all(
        conn,
        "SELECT i.item_id, i.name, i.image_url FROM item_components c \
         JOIN items i ON i.item_id = c.component_item_id WHERE c.item_id = ? ORDER BY i.cost, i.name",
        &[item_id.into()],
        |row| Ok(Component { item_id: row.get(0)?, name: row.get(1)?, image_url: row.get(2)? }),
    )
}
