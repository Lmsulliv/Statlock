"""The author's notes on items, read from db/seeds/item_notes.json.

Opinion, not statistics. The format is documented in docs/data-model.md, "Item notes".
"""
import json
import logging
from datetime import date, datetime
from pathlib import Path

log = logging.getLogger(__name__)

NOTES_PATH = Path(__file__).parent.parent / "db" / "seeds" / "item_notes.json"

_REQUIRED = {"item_id", "text", "written_on", "era_started_at"}
_OPTIONAL = {"enemy_hero_id"}


def notes_for(item_id: int) -> list[dict]:
    """The item's notes, general ones first and otherwise in file order. A broken entry
    is logged and skipped: a typo must not take the item page down."""
    notes = [n for n in _load() if n["item_id"] == item_id]
    return sorted(notes, key=lambda n: n["enemy_hero_id"] is not None)


def parse_note(entry: dict) -> dict:
    """One checked entry. Raises ValueError on anything the format doesn't allow.

    Unknown fields are refused too: a misspelled enemy_hero_id would otherwise turn a
    note about one hero into a note about the item in general."""
    if not isinstance(entry, dict):
        raise ValueError("not an object")
    missing, unknown = _REQUIRED - entry.keys(), entry.keys() - _REQUIRED - _OPTIONAL
    if missing or unknown:
        raise ValueError(f"missing {sorted(missing)}, unknown {sorted(unknown)}")
    enemy = entry.get("enemy_hero_id")
    if not isinstance(entry["item_id"], int) or not isinstance(enemy, int | None):
        raise ValueError("item_id and enemy_hero_id must be numbers")
    if not all(isinstance(entry[k], str) for k in ("text", "written_on", "era_started_at")):
        raise ValueError("text, written_on and era_started_at must be text")
    if not entry["text"].strip():
        raise ValueError("text is empty")
    date.fromisoformat(entry["written_on"])
    if datetime.fromisoformat(entry["era_started_at"]).tzinfo is None:
        raise ValueError("era_started_at needs a time zone, like the eras' own")
    return {**entry, "enemy_hero_id": enemy}


def _load() -> list[dict]:
    try:
        entries = json.loads(NOTES_PATH.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        log.error("item_notes.json could not be read: %s", error)
        return []
    if not isinstance(entries, list):
        log.error("item_notes.json must hold a list")
        return []
    notes = []
    for index, entry in enumerate(entries):
        try:
            notes.append(parse_note(entry))
        except ValueError as error:
            log.error("item_notes.json entry %d skipped: %s", index, error)
    return notes
