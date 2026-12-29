//! Loaders for the reference tables: heroes, items, abilities, ranks, patch eras.
//!
//! They take parsed JSON, so they need no network. Each one is a single transaction and
//! an upsert, so loading the same data again changes nothing (idempotent). A row without
//! its id or name is an error, and then nothing of that load is stored.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::markup::to_plain_text;

#[derive(Debug, thiserror::Error)]
enum ShapeError {
    #[error("no {0:?} in {1}")]
    Missing(&'static str, String),
    #[error("not a value a column can hold: {0}")]
    NotAColumn(String),
}

fn shape_error(error: ShapeError) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(error))
}

/// Run `work` in a transaction, or as part of the one that is already open.
fn in_transaction(conn: &Connection, work: impl FnOnce(&Connection) -> rusqlite::Result<()>) -> rusqlite::Result<()> {
    if !conn.is_autocommit() {
        return work(conn);
    }
    let tx = conn.unchecked_transaction()?;
    work(&tx)?;
    tx.commit()
}

// ── Reading JSON fields ──────────────────────────────────────────────────────

/// A field that may be absent, as a column value. Absent is NULL, never a made-up value.
fn column(entry: &Value, key: &str) -> rusqlite::Result<SqlValue> {
    match entry.get(key) {
        None | Some(Value::Null) => Ok(SqlValue::Null),
        Some(Value::Bool(flag)) => Ok(SqlValue::Integer(i64::from(*flag))),
        Some(Value::String(text)) => Ok(SqlValue::Text(text.clone())),
        Some(Value::Number(number)) if number.is_i64() => Ok(SqlValue::Integer(number.as_i64().unwrap_or_default())),
        Some(Value::Number(number)) if number.is_f64() => Ok(SqlValue::Real(number.as_f64().unwrap_or_default())),
        Some(other) => Err(shape_error(ShapeError::NotAColumn(other.to_string()))),
    }
}

/// A field every entry has.
fn required(entry: &Value, key: &'static str) -> rusqlite::Result<SqlValue> {
    match column(entry, key)? {
        SqlValue::Null => Err(shape_error(ShapeError::Missing(key, entry.to_string()))),
        value => Ok(value),
    }
}

/// The first of these fields with text in it.
fn first_text<'a>(entry: &'a Value, keys: [&str; 2]) -> Option<&'a str> {
    keys.into_iter().filter_map(|key| text(entry, key)).next()
}

/// A field's text, with an empty one counted as absent.
fn text<'a>(entry: &'a Value, key: &str) -> Option<&'a str> {
    entry.get(key)?.as_str().filter(|text| !text.is_empty())
}

/// The entries of a list field; none when it is absent.
fn list<'a>(entry: &'a Value, key: &str) -> &'a [Value] {
    entry.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

fn has_type(entry: &Value, kind: &str) -> bool {
    entry.get("type").and_then(Value::as_str) == Some(kind)
}

// ── Heroes ───────────────────────────────────────────────────────────────────

/// Upsert heroes from /v1/assets/heroes. Unreleased heroes may have no image.
pub fn load_heroes(conn: &Connection, json: &[Value], fetched_at: &str) -> rusqlite::Result<()> {
    in_transaction(conn, |conn| {
        let mut upsert = conn.prepare(
            "INSERT INTO heroes(hero_id, name, image_url, fetched_at)
             VALUES(?, ?, ?, ?)
             ON CONFLICT(hero_id) DO UPDATE SET
                 name       = excluded.name,
                 image_url  = excluded.image_url,
                 fetched_at = excluded.fetched_at",
        )?;
        for hero in json {
            let image = hero.get("images").map_or(Ok(SqlValue::Null), |images| column(images, "icon_hero_card"))?;
            upsert.execute(params![required(hero, "id")?, required(hero, "name")?, image, fetched_at])?;
        }
        Ok(())
    })
}

// ── Item details ─────────────────────────────────────────────────────────────

/// One part of an item's description, as stored in items.details_json.
#[derive(Debug, Serialize)]
struct Section {
    #[serde(rename = "type")]
    kind: Option<String>,
    text: Vec<String>,
    stats: Vec<Stat>,
}

#[derive(Debug, Serialize)]
struct Stat {
    label: String,
    value: String,
}

/// The order the tooltip shows its stats in: headline numbers first.
const STAT_LISTS: [&str; 3] = ["elevated_properties", "important_properties", "properties"];

static STAT_VALUE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(-?[0-9]+(?:\.[0-9]+)?)([a-zA-Z]*)$").expect("valid regex"));

/// The API sends the same property as a string or as a number.
fn as_written(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_string)
}

/// A property's value as display text ("+30%", "1.75 m"), or None when there is nothing
/// to show: not a number, zero, or at its disable_value.
fn stat_value(property: &Value) -> Option<String> {
    let raw = as_written(property.get("value")?);
    let parts = STAT_VALUE.captures(&raw)?;
    let number: f64 = parts[1].parse().ok()?;
    if number == 0.0 || property.get("disable_value").is_some_and(|disabled| as_written(disabled) == raw) {
        return None;
    }
    // Distances carry their unit twice ("8m" and postfix "m"), so the postfix wins.
    let unit = text(property, "postfix").unwrap_or(&parts[2]);
    let prefix = match text(property, "prefix") {
        // The game's placeholder for "show a plus sign".
        Some("{s:sign}") => {
            if number > 0.0 {
                "+"
            } else {
                ""
            }
        }
        other => other.unwrap_or_default(),
    };
    Some(format!("{prefix}{number}{unit}"))
}

/// The stats one tooltip section names, in display order, without repeats.
fn section_stats(section: &Value, properties: &Value) -> Vec<Stat> {
    let mut seen = HashSet::new();
    list(section, "section_attributes")
        .iter()
        .flat_map(|attributes| STAT_LISTS.into_iter().flat_map(|stats| list(attributes, stats)))
        .filter_map(Value::as_str)
        .filter(|name| seen.insert(*name))
        .filter_map(|name| {
            let property = properties.get(name)?;
            Some(Stat { label: text(property, "label")?.to_string(), value: stat_value(property)? })
        })
        .collect()
}

/// What an item does (data-model.md, "Item details"). Neither tooltip_sections nor
/// description has all the text, so description text that no section carries is added as
/// its own leading section.
fn item_details(item: &Value) -> Vec<Section> {
    let properties = item.get("properties").unwrap_or(&Value::Null);
    let sections: Vec<Section> = list(item, "tooltip_sections")
        .iter()
        .map(|section| Section {
            kind: text(section, "section_type").map(str::to_string),
            text: list(section, "section_attributes")
                .iter()
                .filter_map(|attributes| to_plain_text(text(attributes, "loc_string")))
                .collect(),
            stats: section_stats(section, properties),
        })
        .collect();

    let known: HashSet<&String> = sections.iter().flat_map(|section| &section.text).collect();
    let no_description = Map::new();
    let description = item.get("description").and_then(Value::as_object).unwrap_or(&no_description);
    let mut details: Vec<Section> = description
        .iter()
        .filter_map(|(key, markup)| Some((key, to_plain_text(markup.as_str())?)))
        .filter(|(_, text)| !known.contains(text))
        .map(|(key, text)| Section {
            kind: matches!(key.as_str(), "active" | "passive").then(|| key.clone()),
            text: vec![text],
            stats: Vec::new(),
        })
        .collect();
    details.extend(sections);
    details.retain(|section| !section.text.is_empty() || !section.stats.is_empty());
    details
}

fn details_json(item: &Value) -> rusqlite::Result<Option<String>> {
    let details = item_details(item);
    if details.is_empty() {
        return Ok(None);
    }
    serde_json::to_string(&details).map(Some).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
}

// ── Items and abilities ──────────────────────────────────────────────────────

/// (item id, component item id) pairs. The API names components by class_name; one that
/// isn't a shop item in the same response is logged and left out.
fn component_rows(shop_items: &[&Value]) -> rusqlite::Result<Vec<(SqlValue, SqlValue)>> {
    let mut id_by_class = HashMap::new();
    for item in shop_items {
        if let Some(class_name) = text(item, "class_name") {
            id_by_class.insert(class_name, required(item, "id")?);
        }
    }
    let mut rows = Vec::new();
    for item in shop_items {
        let mut seen = HashSet::new();
        for class_name in list(item, "component_items").iter().filter_map(Value::as_str) {
            if !seen.insert(class_name) {
                continue;
            }
            match id_by_class.get(class_name) {
                Some(component) => rows.push((required(item, "id")?, component.clone())),
                None => tracing::warn!(
                    "assets: unknown component {class_name} of item {}, leaving it out",
                    text(item, "name").unwrap_or_default()
                ),
            }
        }
    }
    Ok(rows)
}

/// Upsert the shop items (type "upgrade") of /v1/assets/items and replace their
/// item_components rows. Other entries are skipped.
///
/// An absent field is stored as NULL, except `disabled`: the API sends it only on some
/// items, and leaving it out means the item is live.
pub fn load_items(conn: &Connection, json: &[Value], fetched_at: &str) -> rusqlite::Result<()> {
    let shop_items: Vec<&Value> = json.iter().filter(|entry| has_type(entry, "upgrade")).collect();
    in_transaction(conn, |conn| {
        let mut upsert = conn.prepare(
            "INSERT INTO items(item_id, name, tier, slot_type, image_url,
                               cost, is_active, is_disabled, details_json, fetched_at)
             VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(item_id) DO UPDATE SET
                 name         = excluded.name,
                 tier         = excluded.tier,
                 slot_type    = excluded.slot_type,
                 image_url    = excluded.image_url,
                 cost         = excluded.cost,
                 is_active    = excluded.is_active,
                 is_disabled  = excluded.is_disabled,
                 details_json = excluded.details_json,
                 fetched_at   = excluded.fetched_at",
        )?;
        for item in &shop_items {
            upsert.execute(params![
                required(item, "id")?,
                required(item, "name")?,
                column(item, "item_tier")?,
                column(item, "item_slot_type")?,
                first_text(item, ["shop_image", "image"]),
                column(item, "cost")?,
                column(item, "is_active_item")?,
                item.get("disabled").and_then(Value::as_bool).unwrap_or(false),
                details_json(item)?,
                fetched_at,
            ])?;
        }
        // Delete first, so a component dropped from a recipe doesn't linger.
        let mut delete = conn.prepare("DELETE FROM item_components WHERE item_id = ?")?;
        for item in &shop_items {
            delete.execute([required(item, "id")?])?;
        }
        let mut insert = conn.prepare("INSERT INTO item_components(item_id, component_item_id) VALUES(?, ?)")?;
        for row in component_rows(&shop_items)? {
            insert.execute(row)?;
        }
        Ok(())
    })
}

/// Upsert the hero abilities (type "ability") of the same /v1/assets/items response.
/// Other entries are skipped.
pub fn load_abilities(conn: &Connection, json: &[Value], fetched_at: &str) -> rusqlite::Result<()> {
    in_transaction(conn, |conn| {
        let mut upsert = conn.prepare(
            "INSERT INTO abilities(ability_id, name, ability_type, image_url, fetched_at)
             VALUES(?, ?, ?, ?, ?)
             ON CONFLICT(ability_id) DO UPDATE SET
                 name         = excluded.name,
                 ability_type = excluded.ability_type,
                 image_url    = excluded.image_url,
                 fetched_at   = excluded.fetched_at",
        )?;
        for ability in json.iter().filter(|entry| has_type(entry, "ability")) {
            upsert.execute(params![
                required(ability, "id")?,
                required(ability, "name")?,
                column(ability, "ability_type")?,
                first_text(ability, ["image", "image_webp"]),
                fetched_at,
            ])?;
        }
        Ok(())
    })
}

// ── Ranks and patch eras ─────────────────────────────────────────────────────

/// Upsert rank tiers from /v1/assets/ranks. The badge image is derived from the tier
/// when read, so it is not stored.
///
/// Writes ONLY the 'seasonal' ladder: the endpoint has served the new names since the
/// cutover on 2026-07-30, and they must never overwrite the legacy ladder, which
/// migration 022 seeded from the archive.
pub fn load_ranks(conn: &Connection, json: &[Value], fetched_at: &str) -> rusqlite::Result<()> {
    in_transaction(conn, |conn| {
        let mut upsert = conn.prepare(
            "INSERT INTO ranks(rank_system, tier, name, color, fetched_at)
             VALUES('seasonal', ?, ?, ?, ?)
             ON CONFLICT(rank_system, tier) DO UPDATE SET
                 name       = excluded.name,
                 color      = excluded.color,
                 fetched_at = excluded.fetched_at",
        )?;
        for rank in json {
            upsert.execute(params![
                required(rank, "tier")?,
                required(rank, "name")?,
                column(rank, "color")?,
                fetched_at
            ])?;
        }
        Ok(())
    })
}

/// Insert the patch eras that don't exist yet, going by started_at, which is UNIQUE.
pub fn seed_patch_eras(conn: &Connection, json: &[Value]) -> rusqlite::Result<()> {
    in_transaction(conn, |conn| {
        let mut insert = conn.prepare("INSERT OR IGNORE INTO patch_eras(label, started_at) VALUES(?, ?)")?;
        for era in json {
            insert.execute([required(era, "label")?, required(era, "started_at")?])?;
        }
        Ok(())
    })
}
