"""Reference-table loaders: heroes, items, patch_eras.

All functions take already-parsed JSON, not URLs, so they are fully testable
without network access. The live-fetch wiring lives in refresh_assets.py.
"""
import json
import logging
import re
import sqlite3
from typing import Any

from tracker.markup import to_plain_text

log = logging.getLogger(__name__)


def load_heroes(conn: sqlite3.Connection, heroes_json: list[dict], fetched_at: str) -> None:
    """Upsert heroes from the /v1/assets/heroes response into the heroes table.

    image_url comes from images.icon_hero_card (may be absent for unreleased heroes).
    Running again with the same data is a no-op (idempotent upsert).
    """
    rows = [
        (
            hero["id"],
            hero["name"],
            hero.get("images", {}).get("icon_hero_card"),
            fetched_at,
        )
        for hero in heroes_json
    ]
    conn.executemany(
        """INSERT INTO heroes(hero_id, name, image_url, fetched_at)
           VALUES(?, ?, ?, ?)
           ON CONFLICT(hero_id) DO UPDATE SET
               name       = excluded.name,
               image_url  = excluded.image_url,
               fetched_at = excluded.fetched_at""",
        rows,
    )
    conn.commit()


# The order the tooltip shows its stats in: headline numbers first.
_STAT_LISTS = ("elevated_properties", "important_properties", "properties")


def _stat_value(prop: dict) -> str | None:
    """A property's value as display text ("+30%", "1.75 m"), or None when there is
    nothing to show: not a number, zero, or at its disable_value."""
    raw = str(prop.get("value"))
    match = re.fullmatch(r"(-?\d+(?:\.\d+)?)([a-zA-Z]*)", raw)
    if match is None or float(match[1]) == 0 or raw == str(prop.get("disable_value")):
        return None
    number = float(match[1])
    digits = str(int(number)) if number.is_integer() else str(number)
    # Distances carry their unit twice ("8m" + postfix "m"), so the postfix wins.
    unit = prop.get("postfix") or match[2]
    prefix = prop.get("prefix") or ""
    if prefix == "{s:sign}":        # the game's placeholder for "show a plus sign"
        prefix = "+" if number > 0 else ""
    return f"{prefix}{digits}{unit}"


def _section_stats(section: dict, properties: dict) -> list[dict]:
    """The stats one tooltip section names, in display order, without repeats."""
    names = [name for attributes in section.get("section_attributes") or []
             for stat_list in _STAT_LISTS
             for name in attributes.get(stat_list) or []]
    stats = []
    for name in dict.fromkeys(names):       # de-duplicate, keeping order
        prop = properties.get(name) or {}
        value = _stat_value(prop)
        if prop.get("label") and value is not None:
            stats.append({"label": prop["label"], "value": value})
    return stats


def _item_details(item: dict) -> list[dict]:
    """What an item does, as ordered {type, text, stats} sections (data-model.md,
    "Item details"). Neither tooltip_sections nor description has all the text, so
    description text that no section carries is added as its own leading section."""
    properties = item.get("properties") or {}
    sections = []
    for section in item.get("tooltip_sections") or []:
        texts = [to_plain_text(attributes.get("loc_string"))
                 for attributes in section.get("section_attributes") or []]
        sections.append({
            "type": section.get("section_type"),
            "text": [text for text in texts if text],
            "stats": _section_stats(section, properties),
        })

    known = {text for section in sections for text in section["text"]}
    extra = []
    for key, markup in (item.get("description") or {}).items():
        text = to_plain_text(markup)
        if text and text not in known:
            extra.append({"type": key if key in ("active", "passive") else None,
                          "text": [text], "stats": []})
    return [s for s in extra + sections if s["text"] or s["stats"]]


def _component_rows(shop_items: list[dict]) -> list[tuple[int, int]]:
    """(item_id, component_item_id) pairs. The API names components by class_name;
    one that isn't a shop item in the same response is logged and left out."""
    id_by_class = {item["class_name"]: item["id"]
                   for item in shop_items if item.get("class_name")}
    rows = []
    for item in shop_items:
        for class_name in dict.fromkeys(item.get("component_items") or []):
            if class_name in id_by_class:
                rows.append((item["id"], id_by_class[class_name]))
            else:
                log.warning("assets: unknown component %s of item %s, leaving it out",
                            class_name, item["name"])
    return rows


def _flag(value: bool | None) -> int | None:
    return None if value is None else int(value)


def load_items(conn: sqlite3.Connection, items_json: list[dict], fetched_at: str) -> None:
    """Upsert shop items (type=='upgrade') from /v1/assets/items into the items table,
    and replace their item_components rows.

    Prefer shop_image over image for image_url; both may be absent.
    Non-upgrade entries (abilities, weapon entries) are silently skipped.
    An absent field is stored as NULL, except `disabled`: the API sends it only on
    some items, and leaving it out means the item is live.
    """
    shop_items = [item for item in items_json if item.get("type") == "upgrade"]
    rows = [
        (
            item["id"],
            item["name"],
            item.get("item_tier"),
            item.get("item_slot_type"),
            item.get("shop_image") or item.get("image"),
            item.get("cost"),
            _flag(item.get("is_active_item")),
            _flag(item.get("disabled") or False),
            json.dumps(details, ensure_ascii=False) if (details := _item_details(item)) else None,
            fetched_at,
        )
        for item in shop_items
    ]
    conn.executemany(
        """INSERT INTO items(item_id, name, tier, slot_type, image_url,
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
               fetched_at   = excluded.fetched_at""",
        rows,
    )
    # Delete first, so a component dropped from a recipe doesn't linger.
    conn.executemany("DELETE FROM item_components WHERE item_id = ?",
                     [(item["id"],) for item in shop_items])
    conn.executemany("INSERT INTO item_components(item_id, component_item_id) VALUES(?, ?)",
                     _component_rows(shop_items))
    conn.commit()


def load_abilities(conn: sqlite3.Connection, items_json: list[dict], fetched_at: str) -> None:
    """Upsert hero abilities (type=='ability') from /v1/assets/items into abilities.

    Sibling of load_items: the SAME /v1/assets/items response carries shop items
    (type=='upgrade', loaded by load_items) and hero abilities (type=='ability',
    loaded here). Abilities have no tier/slot_type; we keep name, ability_type
    (the slot: signature/ultimate/…), and an icon. Prefer image over image_webp;
    both may be absent (NULL, never fabricated). Non-ability entries are skipped.
    Idempotent upsert: re-running with the same data is a no-op.
    """
    rows = [
        (
            item["id"],
            item["name"],
            item.get("ability_type"),
            item.get("image") or item.get("image_webp"),
            fetched_at,
        )
        for item in items_json
        if item.get("type") == "ability"
    ]
    conn.executemany(
        """INSERT INTO abilities(ability_id, name, ability_type, image_url, fetched_at)
           VALUES(?, ?, ?, ?, ?)
           ON CONFLICT(ability_id) DO UPDATE SET
               name         = excluded.name,
               ability_type = excluded.ability_type,
               image_url    = excluded.image_url,
               fetched_at   = excluded.fetched_at""",
        rows,
    )
    conn.commit()


def load_ranks(conn: sqlite3.Connection, ranks_json: list[dict], fetched_at: str) -> None:
    """Upsert rank tiers from the /v1/assets/ranks response into the ranks table.

    Stores the semantic bits (tier, name, accent color). The badge art URL is a
    pure function of the tier and is derived in the read layer, not stored here.
    Idempotent upsert: re-running with the same data is a no-op.

    Writes ONLY the 'seasonal' ladder: the endpoint has served the post-Jul-30-2026
    names since the cutover, and the legacy ladder (seeded by migration 022 from
    the archive) must never be overwritten by them.
    """
    rows = [
        (rank["tier"], rank["name"], rank.get("color"), fetched_at)
        for rank in ranks_json
    ]
    conn.executemany(
        """INSERT INTO ranks(rank_system, tier, name, color, fetched_at)
           VALUES('seasonal', ?, ?, ?, ?)
           ON CONFLICT(rank_system, tier) DO UPDATE SET
               name       = excluded.name,
               color      = excluded.color,
               fetched_at = excluded.fetched_at""",
        rows,
    )
    conn.commit()


def seed_patch_eras(conn: sqlite3.Connection, eras_json: list[dict]) -> None:
    """Insert patch eras from a seed list if they do not already exist.

    Keyed on started_at (which has a UNIQUE constraint), so re-running the
    seed never duplicates rows.
    """
    rows = [(era["label"], era["started_at"]) for era in eras_json]
    conn.executemany(
        "INSERT OR IGNORE INTO patch_eras(label, started_at) VALUES(?, ?)",
        rows,
    )
    conn.commit()
