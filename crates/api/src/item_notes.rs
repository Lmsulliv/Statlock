//! The author's notes on items, read from db/seeds/item_notes.json. Opinion, not
//! statistics. The format is documented in docs/data-model.md, "Item notes".

use std::path::Path;

use chrono::{DateTime, NaiveDate};
use serde::Deserialize;
use serde_json::Value;

/// Unknown fields are refused: a misspelled `enemy_hero_id` would otherwise turn a note
/// about one hero into a note about the item in general.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub item_id: i64,
    pub enemy_hero_id: Option<i64>,
    pub text: String,
    pub written_on: String,
    pub era_started_at: String,
}

/// The item's notes, general ones first and otherwise in file order. A problem in the
/// file is logged and costs only the notes it affects, never the item page.
pub fn notes_for(path: &Path, item_id: i64) -> Vec<Note> {
    let (mut notes, problems) = match std::fs::read_to_string(path) {
        Ok(text) => parse_notes(&text),
        Err(error) => (Vec::new(), vec![format!("could not be read: {error}")]),
    };
    for problem in problems {
        tracing::error!("item_notes.json {problem}");
    }
    notes.retain(|note| note.item_id == item_id);
    notes.sort_by_key(|note| note.enemy_hero_id.is_some());
    notes
}

/// The valid notes of a file, and what is wrong with the rest of it.
pub fn parse_notes(text: &str) -> (Vec<Note>, Vec<String>) {
    let entries: Vec<Value> = match serde_json::from_str(text) {
        Ok(entries) => entries,
        Err(error) => return (Vec::new(), vec![format!("could not be read as a list: {error}")]),
    };
    let (mut notes, mut problems) = (Vec::new(), Vec::new());
    for (index, entry) in entries.into_iter().enumerate() {
        match parse_note(entry) {
            Ok(note) => notes.push(note),
            Err(problem) => problems.push(format!("entry {index} skipped: {problem}")),
        }
    }
    (notes, problems)
}

fn parse_note(entry: Value) -> Result<Note, String> {
    let note: Note = serde_json::from_value(entry).map_err(|error| error.to_string())?;
    if note.text.trim().is_empty() {
        return Err("text is empty".into());
    }
    // Printing the day back catches the loose forms the parser lets through (2026-6-5).
    if !note.written_on.parse::<NaiveDate>().is_ok_and(|day| day.to_string() == note.written_on) {
        return Err("written_on is not a YYYY-MM-DD day".into());
    }
    if DateTime::parse_from_rfc3339(&note.era_started_at).is_err() {
        return Err("era_started_at needs a time and a time zone, like the eras' own".into());
    }
    Ok(note)
}
