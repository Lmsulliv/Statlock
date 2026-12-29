//! Match metadata JSON to database rows.
//!
//! The rules (docs/ingestion-spec.md, "Parsing notes"):
//! - a missing stat is NULL, never 0, and so is a stat the match's mode does not
//!   report (`tracker::modes`);
//! - `items[]` mixes shop purchases with ability points, and only the reference tables
//!   say which is which;
//! - the body itself is kept untouched in matches.raw_json, so a later feature can
//!   backfill from it without fetching again.

use std::collections::{BTreeMap, HashSet};

use chrono::{Datelike, TimeZone, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use stats::laning::laning_mark;
use tracker::modes::reports;
use tracker::rawstore;
use tracker::time::to_iso;

use crate::{Error, Result};

// ── Reading JSON ─────────────────────────────────────────────────────────────

/// An integer field. Missing, null and non-integer values are all "unknown".
pub(crate) fn int(object: &Value, key: &str) -> Option<i64> {
    object.get(key)?.as_i64()
}

/// An integer the row is meaningless without.
fn required(object: &Value, key: &str) -> Result<i64> {
    int(object, key).ok_or_else(|| Error::Shape(format!("no integer {key:?}")))
}

/// A list field; missing and null are an empty one.
fn list<'v>(object: &'v Value, key: &str) -> &'v [Value] {
    object.get(key).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// `game_mode` as the text the database stores.
pub(crate) fn mode_text(object: &Value) -> Option<String> {
    match object.get("game_mode")? {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

/// `start_time` as a stored timestamp, or None if it is not a time that sorts correctly
/// as text (years 1 to 9999).
pub(crate) fn start_time_iso(object: &Value) -> Option<String> {
    let at = Utc.timestamp_opt(int(object, "start_time")?, 0).single()?;
    (1..=9999).contains(&at.year()).then(|| to_iso(at))
}

pub(crate) fn parse_json(body: &str) -> Result<Value> {
    serde_json::from_str(body).map_err(|e| Error::Shape(format!("invalid JSON: {e}")))
}

/// The players of a metadata body, or none if it has no match_info.
pub(crate) fn roster(meta: &Value) -> &[Value] {
    meta.get("match_info").map_or(&[], |info| list(info, "players"))
}

/// The slots real players hold. Any other slot is a tower, a creep or a boss.
fn roster_slots(meta: &Value) -> HashSet<i64> {
    roster(meta).iter().filter_map(|player| int(player, "player_slot")).collect()
}

// ── Reference ids ────────────────────────────────────────────────────────────

/// The ids that tell a shop purchase from an ability point.
#[derive(Debug, Clone, Default)]
pub struct KnownIds {
    pub shop_items: HashSet<i64>,
    pub abilities: HashSet<i64>,
}

impl KnownIds {
    pub fn load(conn: &Connection) -> Result<Self> {
        let ids = |sql: &str| -> rusqlite::Result<HashSet<i64>> {
            conn.prepare_cached(sql)?.query_map([], |row| row.get(0))?.collect()
        };
        Ok(KnownIds {
            shop_items: ids("SELECT item_id FROM items")?,
            abilities: ids("SELECT ability_id FROM abilities")?,
        })
    }
}

// ── Rows ─────────────────────────────────────────────────────────────────────

/// One match, ready for `insert_match`. It borrows the body it was parsed from.
#[derive(Debug, Clone)]
pub struct ParsedMatch<'a> {
    pub match_row: MatchRow<'a>,
    pub players: Vec<PlayerRow>,
    pub purchases: Vec<Purchase>,
    pub derived: Derived,
}

#[derive(Debug, Clone)]
pub struct MatchRow<'a> {
    pub match_id: i64,
    pub start_time: String,
    pub duration_s: i64,
    pub game_mode: Option<String>,
    pub winning_team: i64,
    pub era_id: Option<i64>,
    pub average_badge_team0: Option<i64>,
    pub average_badge_team1: Option<i64>,
    pub raw_json: &'a str,
    pub ingested_at: &'a str,
}

#[derive(Debug, Clone)]
pub struct PlayerRow {
    pub player_slot: i64,
    pub account_id: i64,
    pub hero_id: i64,
    pub team: i64,
    pub lane: Option<i64>,
    pub kills: Option<i64>,
    pub deaths: Option<i64>,
    pub assists: Option<i64>,
    pub net_worth: Option<i64>,
    pub last_hits: Option<i64>,
    pub denies: Option<i64>,
    pub finals: Finals,
    pub won: bool,
}

/// The totals only the `stats[]` series carries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Finals {
    pub player_damage: Option<i64>,
    pub obj_damage: Option<i64>,
    pub healing: Option<i64>,
    /// Net damage, after mitigation (docs/api-findings.md, "Damage taken").
    pub player_damage_taken: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Purchase {
    pub player_slot: i64,
    pub account_id: i64,
    pub item_id: i64,
    pub purchase_time_s: Option<i64>,
    /// 0 means never sold.
    pub sold_time_s: Option<i64>,
}

/// The rows computed from a body that `reprocess-archive` can rebuild at any time.
#[derive(Debug, Clone, Default)]
pub struct Derived {
    pub kill_events: Vec<KillEvent>,
    pub laning_stats: Vec<LaningRow>,
    pub damage_taken_sources: Vec<DamageSource>,
    pub ability_events: Vec<AbilityEvent>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KillEvent {
    pub game_time_s: Option<i64>,
    pub victim_slot: i64,
    /// None when a tower or creep made the kill.
    pub killer_slot: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaningRow {
    pub player_slot: i64,
    pub net_worth: Option<i64>,
    pub last_hits: Option<i64>,
    pub denies: Option<i64>,
    pub sampled_at_s: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DamageSource {
    pub victim_slot: i64,
    /// None for the environment: creeps, towers, bosses.
    pub source_slot: Option<i64>,
    pub damage_taken: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbilityEvent {
    pub player_slot: i64,
    pub account_id: i64,
    pub hero_id: Option<i64>,
    pub ability_id: i64,
    pub point_number: i64,
    pub game_time_s: Option<i64>,
}

// ── Parsing ──────────────────────────────────────────────────────────────────

/// A player's totals: the last entry of their `stats[]`, or all unknown without one.
pub fn finals_from_stats(player: &Value) -> Finals {
    let Some(last) = list(player, "stats").last() else { return Finals::default() };
    Finals {
        player_damage: int(last, "player_damage"),
        obj_damage: int(last, "boss_damage"),
        healing: int(last, "player_healing"),
        player_damage_taken: int(last, "player_damage_taken"),
    }
}

/// One row per death, by game time with unknown times last. Each player's
/// `death_details` are their own deaths.
pub fn derive_kill_events(meta: &Value) -> Result<Vec<KillEvent>> {
    let slots = roster_slots(meta);
    let mut events = Vec::new();
    for player in roster(meta) {
        for death in list(player, "death_details") {
            events.push(KillEvent {
                game_time_s: int(death, "game_time_s"),
                victim_slot: required(player, "player_slot")?,
                killer_slot: int(death, "killer_player_slot").filter(|slot| slots.contains(slot)),
            });
        }
    }
    events.sort_by_key(|event| (event.game_time_s.is_none(), event.game_time_s));
    Ok(events)
}

/// Every player's ability points, numbered 1..N in game-time order. The payload only
/// guarantees the time, so points banked in the same second keep their list order.
pub fn derive_ability_events(meta: &Value, ability_ids: &HashSet<i64>) -> Result<Vec<AbilityEvent>> {
    let mut events = Vec::new();
    for player in roster(meta) {
        let mut points: Vec<(i64, Option<i64>)> = list(player, "items")
            .iter()
            .filter_map(|entry| Some((int(entry, "item_id")?, int(entry, "game_time_s"))))
            .filter(|(id, _)| ability_ids.contains(id))
            .collect();
        points.sort_by_key(|(_, time_s)| (time_s.is_none(), *time_s));
        for (point_number, (ability_id, game_time_s)) in (1..).zip(points) {
            events.push(AbilityEvent {
                player_slot: required(player, "player_slot")?,
                account_id: required(player, "account_id")?,
                hero_id: int(player, "hero_id"),
                ability_id,
                point_number,
                game_time_s,
            });
        }
    }
    Ok(events)
}

/// Each player's snapshot at the end of laning. A player without one is left out: a row
/// of zeros would claim something nobody measured.
pub fn derive_laning_stats(meta: &Value) -> Result<Vec<LaningRow>> {
    let mode = meta.get("match_info").and_then(mode_text);
    let denies_reported = reports(mode.as_deref(), "denies");
    let mut rows = Vec::new();
    for player in roster(meta) {
        let Some(mark) = laning_mark(list(player, "stats")) else { continue };
        rows.push(LaningRow {
            player_slot: required(player, "player_slot")?,
            net_worth: int(mark, "net_worth"),
            // A snapshot's own last_hits is always null; creep_kills is what it counts.
            last_hits: int(mark, "creep_kills"),
            denies: int(mark, "denies").filter(|_| denies_reported),
            sampled_at_s: int(mark, "time_stamp_s"),
        });
    }
    Ok(rows)
}

/// Gross damage per (victim, source) from `damage_matrix`, by victim and then source,
/// the environment last. Each `damage` list is a running total, so its last value is
/// the sum so far, and those are added up over a dealer's many sources.
///
/// Gross means before mitigation: these do not add up to `player_damage_taken`, so they
/// only support a ranking of who hurt you most (docs/api-findings.md, "Damage taken").
pub fn derive_damage_taken_sources(meta: &Value) -> Result<Vec<DamageSource>> {
    let slots = roster_slots(meta);
    let matrix = meta.get("match_info").and_then(|info| info.get("damage_matrix")).unwrap_or(&Value::Null);
    // The key's bool puts the environment after every real slot.
    let mut totals: BTreeMap<(i64, bool, Option<i64>), i64> = BTreeMap::new();
    for dealer in list(matrix, "damage_dealers") {
        let source_slot = int(dealer, "dealer_player_slot").filter(|slot| slots.contains(slot));
        for target in list(dealer, "damage_sources").iter().flat_map(|source| list(source, "damage_to_players")) {
            let Some(last) = list(target, "damage").last() else { continue };
            let damage = last.as_i64().ok_or_else(|| Error::Shape("damage total is not an integer".into()))?;
            let victim_slot = required(target, "target_player_slot")?;
            *totals.entry((victim_slot, source_slot.is_none(), source_slot)).or_default() += damage;
        }
    }
    Ok(totals
        .into_iter()
        .map(|((victim_slot, _, source_slot), damage_taken)| DamageSource { victim_slot, source_slot, damage_taken })
        .collect())
}

/// Everything derived from one body.
pub fn derive(meta: &Value, ability_ids: &HashSet<i64>) -> Result<Derived> {
    Ok(Derived {
        kill_events: derive_kill_events(meta)?,
        laning_stats: derive_laning_stats(meta)?,
        damage_taken_sources: derive_damage_taken_sources(meta)?,
        ability_events: derive_ability_events(meta, ability_ids)?,
    })
}

/// One player's shop purchases in buying order. The table holds an item once per
/// player, so for one sold and bought again only the first purchase is kept.
fn purchases(player: &Value, shop_items: &HashSet<i64>) -> Result<Vec<Purchase>> {
    if player.get("items").is_some_and(|items| !items.is_array()) {
        return Err(Error::Shape("items is not a list".into()));
    }
    let mut entries: Vec<&Value> = list(player, "items").iter().collect();
    entries.sort_by_key(|entry| int(entry, "game_time_s").unwrap_or(0));
    let mut seen = HashSet::new();
    let mut bought = Vec::new();
    for entry in entries {
        let Some(item_id) = int(entry, "item_id").filter(|id| shop_items.contains(id)) else { continue };
        if !seen.insert(item_id) {
            continue;
        }
        bought.push(Purchase {
            player_slot: required(player, "player_slot")?,
            account_id: required(player, "account_id")?,
            item_id,
            purchase_time_s: int(entry, "game_time_s"),
            sold_time_s: if entry.get("sold_time_s").is_none() { Some(0) } else { int(entry, "sold_time_s") },
        });
    }
    Ok(bought)
}

fn player_row(player: &Value, game_mode: Option<&str>, winning_team: i64) -> Result<PlayerRow> {
    let stat = |key: &str| int(player, key).filter(|_| reports(game_mode, key));
    let team = required(player, "team")?;
    Ok(PlayerRow {
        player_slot: required(player, "player_slot")?,
        account_id: required(player, "account_id")?,
        hero_id: required(player, "hero_id")?,
        team,
        lane: int(player, "assigned_lane"),
        kills: stat("kills"),
        deaths: stat("deaths"),
        assists: stat("assists"),
        net_worth: stat("net_worth"),
        last_hits: stat("last_hits"),
        denies: stat("denies"),
        finals: finals_from_stats(player),
        won: team == winning_team,
    })
}

/// Turn a parsed body into rows. `raw_body` is the exact text `meta` was read from.
/// An `Error::Shape` means the body lacks something a match cannot do without.
pub fn parse_metadata<'a>(
    meta: &Value,
    raw_body: &'a str,
    known: &KnownIds,
    era_id: Option<i64>,
    ingested_at: &'a str,
) -> Result<ParsedMatch<'a>> {
    let info = meta.get("match_info").ok_or_else(|| Error::Shape("no match_info".into()))?;
    let roster = info.get("players").and_then(Value::as_array).ok_or_else(|| Error::Shape("no players".into()))?;
    let game_mode = mode_text(info);
    let winning_team = required(info, "winning_team")?;
    let match_row = MatchRow {
        match_id: required(info, "match_id")?,
        start_time: match_start(meta)?,
        duration_s: required(info, "duration_s")?,
        game_mode: game_mode.clone(),
        winning_team,
        era_id,
        average_badge_team0: int(info, "average_badge_team0"),
        average_badge_team1: int(info, "average_badge_team1"),
        raw_json: raw_body,
        ingested_at,
    };
    let mut players = Vec::with_capacity(roster.len());
    let mut bought = Vec::new();
    for player in roster {
        players.push(player_row(player, game_mode.as_deref(), winning_team)?);
        bought.extend(purchases(player, &known.shop_items)?);
    }
    Ok(ParsedMatch { match_row, players, purchases: bought, derived: derive(meta, &known.abilities)? })
}

fn match_start(meta: &Value) -> Result<String> {
    meta.get("match_info").and_then(start_time_iso).ok_or_else(|| Error::Shape("no usable start_time".into()))
}

/// From a fetched body to rows, looking up its era and the reference ids.
pub fn parse_body<'a>(conn: &Connection, body: &'a str, ingested_at: &'a str) -> Result<ParsedMatch<'a>> {
    let meta = parse_json(body)?;
    let era_id = era_id_for(conn, &match_start(&meta)?)?;
    parse_metadata(&meta, body, &KnownIds::load(conn)?, era_id, ingested_at)
}

/// The era a match belongs to: the latest one started at or before it.
pub fn era_id_for(conn: &Connection, start_time: &str) -> Result<Option<i64>> {
    let era_id = conn
        .prepare_cached("SELECT era_id FROM patch_eras WHERE started_at <= ? ORDER BY started_at DESC LIMIT 1")?
        .query_row([start_time], |row| row.get(0))
        .optional()?;
    Ok(era_id)
}

// ── Writing ──────────────────────────────────────────────────────────────────

/// Insert all of a match's rows. The caller owns the transaction, because the match's
/// queue status has to change in the same one (hard rule 4).
pub fn insert_match(conn: &Connection, parsed: &ParsedMatch<'_>) -> Result<()> {
    let m = &parsed.match_row;
    conn.execute(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team,
                             era_id, average_badge_team0, average_badge_team1, raw_json, ingested_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        params![
            m.match_id,
            m.start_time,
            m.duration_s,
            m.game_mode,
            m.winning_team,
            m.era_id,
            m.average_badge_team0,
            m.average_badge_team1,
            rawstore::dump(m.raw_json),
            m.ingested_at,
        ],
    )?;
    insert_players(conn, m.match_id, &parsed.players)?;
    insert_purchases(conn, m.match_id, &parsed.purchases)?;
    replace_derived(conn, m.match_id, &parsed.derived)
}

fn insert_players(conn: &Connection, match_id: i64, players: &[PlayerRow]) -> Result<()> {
    let mut insert = conn.prepare_cached(
        "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team, lane,
                                   kills, deaths, assists, net_worth, last_hits, denies, player_damage,
                                   obj_damage, healing, player_damage_taken, won)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )?;
    for p in players {
        insert.execute(params![
            match_id,
            p.player_slot,
            p.account_id,
            p.hero_id,
            p.team,
            p.lane,
            p.kills,
            p.deaths,
            p.assists,
            p.net_worth,
            p.last_hits,
            p.denies,
            p.finals.player_damage,
            p.finals.obj_damage,
            p.finals.healing,
            p.finals.player_damage_taken,
            p.won,
        ])?;
    }
    Ok(())
}

fn insert_purchases(conn: &Connection, match_id: i64, purchases: &[Purchase]) -> Result<()> {
    let mut insert = conn.prepare_cached(
        "INSERT INTO match_item_purchases(match_id, player_slot, account_id, item_id,
                                          purchase_time_s, sold_time_s)
         VALUES (?, ?, ?, ?, ?, ?)",
    )?;
    for p in purchases {
        insert.execute((match_id, p.player_slot, p.account_id, p.item_id, p.purchase_time_s, p.sold_time_s))?;
    }
    Ok(())
}

/// Write a match's derived rows in place of any it had. Deleting first makes this safe
/// to repeat, and drops rows the body no longer supports. The caller owns the transaction.
pub fn replace_derived(conn: &Connection, match_id: i64, derived: &Derived) -> Result<()> {
    for table in ["kill_events", "laning_stats", "damage_taken_sources", "ability_events"] {
        conn.prepare_cached(&format!("DELETE FROM {table} WHERE match_id = ?"))?.execute([match_id])?;
    }
    let mut insert = conn.prepare_cached(
        "INSERT INTO kill_events(match_id, game_time_s, victim_slot, killer_slot) VALUES (?, ?, ?, ?)",
    )?;
    for e in &derived.kill_events {
        insert.execute((match_id, e.game_time_s, e.victim_slot, e.killer_slot))?;
    }
    let mut insert = conn.prepare_cached(
        "INSERT INTO laning_stats(match_id, player_slot, net_worth, last_hits, denies, sampled_at_s)
         VALUES (?, ?, ?, ?, ?, ?)",
    )?;
    for r in &derived.laning_stats {
        insert.execute((match_id, r.player_slot, r.net_worth, r.last_hits, r.denies, r.sampled_at_s))?;
    }
    let mut insert = conn.prepare_cached(
        "INSERT INTO damage_taken_sources(match_id, victim_slot, source_slot, damage_taken) VALUES (?, ?, ?, ?)",
    )?;
    for s in &derived.damage_taken_sources {
        insert.execute((match_id, s.victim_slot, s.source_slot, s.damage_taken))?;
    }
    let mut insert = conn.prepare_cached(
        "INSERT INTO ability_events(match_id, player_slot, account_id, hero_id, ability_id, point_number, game_time_s)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )?;
    for e in &derived.ability_events {
        insert.execute((
            match_id,
            e.player_slot,
            e.account_id,
            e.hero_id,
            e.ability_id,
            e.point_number,
            e.game_time_s,
        ))?;
    }
    Ok(())
}
