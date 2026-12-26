"""Tests: the item-page fields load_items stores (ingestion-spec scenarios 20-22).

The fixture is a trimmed copy of the real /v1/assets/items response archived
2026-12-23. Tests that need a malformed item edit a copy of a real one.
"""
import copy
import json
import logging
import re

import pytest

from tests.fakes import load_fixture
from tracker.reference import load_items

T = "2026-12-24T00:00:00+00:00"
EXTENDED_MAGAZINE, COLOSSUS, CHEAT_DEATH = 1548066885, 2407781327, 3361811174
LEECH, HEXAFOIL_WARD, EXTRA_HEALTH = 865846625, 1200177229, 3633614685
BULLET_LIFESTEAL, SPIRIT_LIFESTEAL = 499683006, 876563814


@pytest.fixture
def items():
    return load_fixture("assets_items_details.json")


def item(db, item_id):
    return db.execute("SELECT * FROM items WHERE item_id = ?", (item_id,)).fetchone()


def details(db, item_id):
    return json.loads(item(db, item_id)["details_json"])


def components(db, item_id):
    return {r["component_item_id"] for r in db.execute(
        "SELECT component_item_id FROM item_components WHERE item_id = ?", (item_id,))}


def edited(items, item_id, **changes):
    """A copy of the payload with one item's fields replaced; None removes the field."""
    items = copy.deepcopy(items)
    target = next(i for i in items if i["id"] == item_id)
    for key, value in changes.items():
        if value is None:
            target.pop(key, None)
        else:
            target[key] = value
    return items


# ── Scenario 20: columns, absent fields, stats ───────────────────────────────

def test_cost_active_and_disabled_are_stored(db, items):
    load_items(db, items, T)
    colossus, ward = item(db, COLOSSUS), item(db, HEXAFOIL_WARD)
    raw = {i["id"]: i for i in items}
    assert colossus["cost"] == raw[COLOSSUS]["cost"] > 0
    assert (colossus["is_active"], colossus["is_disabled"]) == (1, 0)
    assert (item(db, EXTENDED_MAGAZINE)["is_active"], ward["is_disabled"]) == (0, 1)


def test_absent_fields_are_null_not_invented(db, items):
    load_items(db, edited(items, COLOSSUS, cost=None, is_active_item=None, disabled=None,
                          description=None, tooltip_sections=None, properties=None,
                          component_items=None), T)
    row = item(db, COLOSSUS)
    assert (row["cost"], row["is_active"], row["details_json"]) == (None, None, None)
    assert row["is_disabled"] == 0       # the API only sends `disabled` on some items
    assert components(db, COLOSSUS) == set()


def test_item_without_text_keeps_its_stats(db, items):
    load_items(db, items, T)
    assert details(db, EXTENDED_MAGAZINE) == [{
        "type": "innate", "text": [],
        "stats": [{"label": "Max Ammo", "value": "+30%"},        # elevated stats first
                  {"label": "Weapon Damage", "value": "+8%"}]}]


def test_text_found_only_in_tooltip_sections_is_kept(db, items):
    load_items(db, items, T)
    passive = next(s for s in details(db, CHEAT_DEATH) if s["type"] == "passive")
    assert passive["text"][0].startswith("When you would take lethal damage")
    assert passive["stats"][0] == {"label": "Death Immunity Duration", "value": "4.5s"}


def test_text_found_only_in_description_is_kept(db, items):
    load_items(db, items, T)
    first = details(db, LEECH)[0]
    assert first["type"] is None and first["stats"] == []
    assert first["text"][0].startswith("Reduces the effect of enemy applied healing reduction")


def test_text_in_both_places_is_stored_once(db, items):
    load_items(db, items, T)
    texts = [t for s in details(db, COLOSSUS) for t in s["text"]]
    assert len(texts) == 1


@pytest.mark.parametrize("prop, shown", [
    ({"value": "8m", "postfix": "m"}, "8m"),                       # unit in both places
    ({"value": "1.75m", "prefix": "{s:sign}", "postfix": " m"}, "+1.75 m"),
    ({"value": "4m", "postfix": " m/s"}, "4 m/s"),
    ({"value": "2m"}, "2m"),
    ({"value": "-10", "prefix": "{s:sign}", "postfix": "%"}, "-10%"),
    ({"value": "60", "prefix": "-", "postfix": "%"}, "-60%"),
    ({"value": 37.0, "postfix": "s"}, "37s"),
    ({"value": 0.5}, "0.5"),
])
def test_stat_values_are_formatted_for_display(db, items, prop, shown):
    props = {"BonusClipSizePercent": {"label": "X", **prop}}
    load_items(db, edited(items, EXTENDED_MAGAZINE, properties=props), T)
    assert details(db, EXTENDED_MAGAZINE)[0]["stats"] == [{"label": "X", "value": shown}]


@pytest.mark.parametrize("prop", [
    {"value": "0", "label": "X"}, {"value": "0m", "label": "X"},
    {"value": "-1", "disable_value": "-1", "label": "X"},
    {"value": None, "label": "X"}, {"value": "", "label": "X"},
    {"value": "asdasd", "label": "Label!"}, {"value": "5"},        # no label
])
def test_stats_with_nothing_to_show_are_left_out(db, items, prop):
    load_items(db, edited(items, EXTENDED_MAGAZINE,
                          properties={"BonusClipSizePercent": prop}), T)
    assert item(db, EXTENDED_MAGAZINE)["details_json"] is None


# ── Scenario 21: markup ──────────────────────────────────────────────────────

def test_no_markup_reaches_the_database(db, items):
    load_items(db, items, T)
    for row in db.execute("SELECT details_json FROM items WHERE details_json IS NOT NULL"):
        for section in json.loads(row["details_json"]):
            for text in section["text"]:
                assert not re.search(r"<|>|&\w+;", text), text


def test_image_labels_read_naturally(db, items):
    load_items(db, items, T)
    text = next(s for s in details(db, COLOSSUS) if s["type"] == "active")["text"][0]
    assert text.startswith(
        "Grow larger in size, gaining bullet resist, spirit resist, and melee damage.\n\nNearby")


# ── Scenario 22: components ──────────────────────────────────────────────────

def test_components_are_stored_as_item_ids(db, items):
    load_items(db, items, T)
    assert components(db, LEECH) == {BULLET_LIFESTEAL, SPIRIT_LIFESTEAL}
    assert components(db, COLOSSUS) == {EXTRA_HEALTH}
    assert components(db, EXTENDED_MAGAZINE) == set()


def test_unknown_component_is_logged_and_left_out(db, items, caplog):
    changed = edited(items, COLOSSUS, component_items=["upgrade_health", "upgrade_made_up"])
    with caplog.at_level(logging.WARNING):
        load_items(db, changed, T)
    assert components(db, COLOSSUS) == {EXTRA_HEALTH}
    assert "upgrade_made_up" in caplog.text and "Colossus" in caplog.text


def test_reloading_leaves_no_stale_or_duplicate_components(db, items):
    load_items(db, items, T)
    load_items(db, items, T)
    assert components(db, LEECH) == {BULLET_LIFESTEAL, SPIRIT_LIFESTEAL}

    load_items(db, edited(items, LEECH, component_items=["upgrade_vampire"]), T)
    assert components(db, LEECH) == {BULLET_LIFESTEAL}
    load_items(db, edited(items, LEECH, component_items=None), T)
    assert components(db, LEECH) == set()
    assert components(db, COLOSSUS) == {EXTRA_HEALTH}      # other items untouched
