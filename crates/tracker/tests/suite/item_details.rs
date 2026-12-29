//! The item-page fields `load_items` stores (ingestion-spec scenarios 20-22).
//!
//! The fixture is a trimmed copy of the real /v1/assets/items response archived
//! 2026-12-23. Tests that need a malformed item edit a copy of a real one.

use std::collections::BTreeSet;
use std::fmt::Write;
use std::sync::{Arc, Mutex};

use regex::Regex;
use serde_json::{Value, json};
use tracker::reference::load_items;
use tracker::testing::{TestDb, load_fixture};

const T: &str = "2026-12-24T00:00:00+00:00";
const EXTENDED_MAGAZINE: i64 = 1548066885;
const COLOSSUS: i64 = 2407781327;
const CHEAT_DEATH: i64 = 3361811174;
const LEECH: i64 = 865846625;
const HEXAFOIL_WARD: i64 = 1200177229;
const EXTRA_HEALTH: i64 = 3633614685;
const BULLET_LIFESTEAL: i64 = 499683006;
const SPIRIT_LIFESTEAL: i64 = 876563814;

fn items() -> Vec<Value> {
    load_fixture("assets_items_details.json").as_array().unwrap().clone()
}

/// The payload with one item's fields replaced; null removes the field.
fn edited(item_id: i64, changes: Value) -> Vec<Value> {
    let mut items = items();
    let target = items.iter_mut().find(|i| i["id"] == item_id).unwrap().as_object_mut().unwrap();
    for (key, value) in changes.as_object().unwrap() {
        if value.is_null() {
            target.remove(key);
        } else {
            target.insert(key.clone(), value.clone());
        }
    }
    items
}

fn loaded(items: &[Value]) -> TestDb {
    let db = TestDb::new();
    load_items(&db, items, T).unwrap();
    db
}

/// (cost, is_active, is_disabled)
fn flags(db: &TestDb, item_id: i64) -> (Option<i64>, Option<i64>, Option<i64>) {
    let sql = "SELECT cost, is_active, is_disabled FROM items WHERE item_id = ?";
    db.query_row(sql, [item_id], |row| row.try_into()).unwrap()
}

fn details_json(db: &TestDb, item_id: i64) -> Option<String> {
    db.query_row("SELECT details_json FROM items WHERE item_id = ?", [item_id], |row| row.get(0)).unwrap()
}

fn details(db: &TestDb, item_id: i64) -> Vec<Value> {
    serde_json::from_str(&details_json(db, item_id).unwrap()).unwrap()
}

fn section(db: &TestDb, item_id: i64, kind: &str) -> Value {
    details(db, item_id).into_iter().find(|s| s["type"] == kind).unwrap()
}

fn components(db: &TestDb, item_id: i64) -> BTreeSet<i64> {
    let mut statement = db.prepare("SELECT component_item_id FROM item_components WHERE item_id = ?").unwrap();
    statement.query_map([item_id], |row| row.get(0)).unwrap().map(Result::unwrap).collect()
}

// ── Scenario 20: columns, absent fields, stats ───────────────────────────────

#[test]
fn cost_active_and_disabled_are_stored() {
    let items = items();
    let db = loaded(&items);
    let cost = items.iter().find(|i| i["id"] == COLOSSUS).unwrap()["cost"].as_i64().unwrap();
    assert!(cost > 0);
    assert_eq!(flags(&db, COLOSSUS), (Some(cost), Some(1), Some(0)));
    assert_eq!(flags(&db, EXTENDED_MAGAZINE).1, Some(0));
    assert_eq!(flags(&db, HEXAFOIL_WARD).2, Some(1));
}

#[test]
fn absent_fields_are_null_not_invented() {
    let db = loaded(&edited(
        COLOSSUS,
        json!({"cost": null, "is_active_item": null, "disabled": null, "description": null,
               "tooltip_sections": null, "properties": null, "component_items": null}),
    ));
    // The API sends `disabled` only on some items, so leaving it out means 0.
    assert_eq!(flags(&db, COLOSSUS), (None, None, Some(0)));
    assert_eq!(details_json(&db, COLOSSUS), None);
    assert_eq!(components(&db, COLOSSUS), BTreeSet::new());
}

#[test]
fn an_item_without_text_keeps_its_stats() {
    let expected = json!({
        "type": "innate", "text": [],
        "stats": [{"label": "Max Ammo", "value": "+30%"}, // elevated stats first
                  {"label": "Weapon Damage", "value": "+8%"}]
    });
    assert_eq!(details(&loaded(&items()), EXTENDED_MAGAZINE), [expected]);
}

#[test]
fn text_found_only_in_tooltip_sections_is_kept() {
    let passive = section(&loaded(&items()), CHEAT_DEATH, "passive");
    assert!(passive["text"][0].as_str().unwrap().starts_with("When you would take lethal damage"));
    assert_eq!(passive["stats"][0], json!({"label": "Death Immunity Duration", "value": "4.5s"}));
}

#[test]
fn text_found_only_in_the_description_is_kept() {
    let first = &details(&loaded(&items()), LEECH)[0];
    assert_eq!((&first["type"], &first["stats"]), (&Value::Null, &json!([])));
    let text = first["text"][0].as_str().unwrap();
    assert!(text.starts_with("Reduces the effect of enemy applied healing reduction"), "{text}");
}

#[test]
fn text_in_both_places_is_stored_once() {
    let sections = details(&loaded(&items()), COLOSSUS);
    assert_eq!(sections.iter().map(|s| s["text"].as_array().unwrap().len()).sum::<usize>(), 1);
}

fn with_property(property: Value) -> TestDb {
    loaded(&edited(EXTENDED_MAGAZINE, json!({"properties": {"BonusClipSizePercent": property}})))
}

#[test]
fn stat_values_are_formatted_for_display() {
    let cases = [
        (json!({"value": "8m", "postfix": "m"}), "8m"), // the unit is in both places
        (json!({"value": "1.75m", "prefix": "{s:sign}", "postfix": " m"}), "+1.75 m"),
        (json!({"value": "4m", "postfix": " m/s"}), "4 m/s"),
        (json!({"value": "2m"}), "2m"),
        (json!({"value": "-10", "prefix": "{s:sign}", "postfix": "%"}), "-10%"),
        (json!({"value": "60", "prefix": "-", "postfix": "%"}), "-60%"),
        (json!({"value": 37.0, "postfix": "s"}), "37s"),
        (json!({"value": 0.5}), "0.5"),
        (json!({"value": 5, "disable_value": "-1"}), "5"),
    ];
    for (mut property, shown) in cases {
        property["label"] = json!("X");
        let db = with_property(property.clone());
        assert_eq!(details(&db, EXTENDED_MAGAZINE)[0]["stats"], json!([{"label": "X", "value": shown}]), "{property}");
    }
}

#[test]
fn stats_with_nothing_to_show_are_left_out() {
    let cases = [
        json!({"value": "0", "label": "X"}),
        json!({"value": "0m", "label": "X"}),
        json!({"value": "-1", "disable_value": "-1", "label": "X"}),
        json!({"value": -1, "disable_value": "-1", "label": "X"}),
        json!({"value": null, "label": "X"}),
        json!({"value": "", "label": "X"}),
        json!({"value": "asdasd", "label": "Label!"}),
        json!({"value": "5"}), // no label
    ];
    for property in cases {
        assert_eq!(details_json(&with_property(property.clone()), EXTENDED_MAGAZINE), None, "{property}");
    }
}

// ── Scenario 21: markup ──────────────────────────────────────────────────────

#[test]
fn no_markup_reaches_the_database() {
    let db = loaded(&items());
    let markup = Regex::new(r"<|>|&\w+;").unwrap();
    let mut statement = db.prepare("SELECT details_json FROM items WHERE details_json IS NOT NULL").unwrap();
    let stored: Vec<String> = statement.query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect();
    assert!(!stored.is_empty());
    for json in stored {
        for section in serde_json::from_str::<Vec<Value>>(&json).unwrap() {
            for text in section["text"].as_array().unwrap() {
                assert!(!markup.is_match(text.as_str().unwrap()), "{text}");
            }
        }
    }
}

#[test]
fn image_labels_read_naturally() {
    let active = section(&loaded(&items()), COLOSSUS, "active");
    let text = active["text"][0].as_str().unwrap();
    let expected = "Grow larger in size, gaining bullet resist, spirit resist, and melee damage.\n\nNearby";
    assert!(text.starts_with(expected), "{text}");
}

// ── Scenario 22: components ──────────────────────────────────────────────────

#[test]
fn components_are_stored_as_item_ids() {
    let db = loaded(&items());
    assert_eq!(components(&db, LEECH), BTreeSet::from([BULLET_LIFESTEAL, SPIRIT_LIFESTEAL]));
    assert_eq!(components(&db, COLOSSUS), BTreeSet::from([EXTRA_HEALTH]));
    assert_eq!(components(&db, EXTENDED_MAGAZINE), BTreeSet::new());
}

/// Collects the text of every log event, to assert on warnings.
#[derive(Clone, Default)]
struct LogText(Arc<Mutex<String>>);

impl tracing::field::Visit for LogText {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        writeln!(self.0.lock().unwrap(), "{field}={value:?}").unwrap();
    }
}

impl tracing::Subscriber for LogText {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() == tracing::Level::WARN
    }
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut self.clone());
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[test]
fn an_unknown_component_is_logged_and_left_out() {
    let changed = edited(COLOSSUS, json!({"component_items": ["upgrade_health", "upgrade_made_up", "upgrade_health"]}));
    let log = LogText::default();
    let db = tracing::subscriber::with_default(log.clone(), || loaded(&changed));
    assert_eq!(components(&db, COLOSSUS), BTreeSet::from([EXTRA_HEALTH]));
    let logged = log.0.lock().unwrap();
    assert!(logged.contains("upgrade_made_up") && logged.contains("Colossus"), "{logged:?}");
}

#[test]
fn reloading_leaves_no_stale_or_duplicate_components() {
    let db = loaded(&items());
    load_items(&db, &items(), T).unwrap();
    assert_eq!(components(&db, LEECH), BTreeSet::from([BULLET_LIFESTEAL, SPIRIT_LIFESTEAL]));

    load_items(&db, &edited(LEECH, json!({"component_items": ["upgrade_vampire"]})), T).unwrap();
    assert_eq!(components(&db, LEECH), BTreeSet::from([BULLET_LIFESTEAL]));
    load_items(&db, &edited(LEECH, json!({"component_items": null})), T).unwrap();
    assert_eq!(components(&db, LEECH), BTreeSet::new());
    assert_eq!(components(&db, COLOSSUS), BTreeSet::from([EXTRA_HEALTH])); // other items untouched
}
