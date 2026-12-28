"""Ranks are named in the ladder in use when the games were played. Acceptance
scenarios 92 and 93 in docs/presentation-spec.md (94 is in test_bought_against.py)."""
from datetime import datetime, timezone

import pytest
from fastapi.testclient import TestClient

from api import service
from api.app import app
from tests.fakes import load_fixture
from tracker.reference import load_ranks

RENAMED = "2026-07-30T17:00:00+00:00"
ITEM, HERO = 500, 17
BEFORE, ACROSS, AFTER = 1, 2, 3
OLD = ("Ritualist", None, None)
BOTH = ("Mystic", "Ritualist", RENAMED)
NEW = ("Mystic", None, None)


@pytest.fixture
def client(api_db, monkeypatch):
    monkeypatch.setattr(service, "utcnow", lambda: datetime(2026, 12, 20, tzinfo=timezone.utc))
    load_ranks(api_db, load_fixture("assets_ranks_seasonal.json"), "t")
    api_db.execute("UPDATE matches SET era_id = NULL")
    api_db.execute("DELETE FROM patch_eras")
    api_db.executemany(
        "INSERT INTO patch_eras(era_id, label, started_at) VALUES (?, ?, ?)",
        [(BEFORE, "Before", "2026-01-01T00:00:00Z"), (ACROSS, "Across", "2026-06-01T00:00:00Z"),
         (AFTER, "After", "2026-10-01T00:00:00Z")])
    api_db.commit()
    return TestClient(app)


def ranks(client, **params):
    resp = client.get("/api/ranks", params=params)
    assert resp.status_code == 200, resp.text
    return {r["tier"]: (r["name"], r["earlier_name"], r["renamed_at"]) for r in resp.json()}


@pytest.mark.parametrize("params, expected", [
    ({"era_ids": "1"}, OLD),
    ({"era_ids": "2"}, BOTH),
    ({"era_ids": "3"}, NEW),
    ({"era_ids": "1,3"}, BOTH),
    ({}, BOTH),                                                  # all time
    ({"date_window": "last-30-days"}, NEW),                      # overlaps only era 3
    ({"date_window": "last-90-days"}, BOTH),                     # reaches into era 2
    ({"era_ids": "1", "date_window": "last-30-days"}, NEW),      # no era: today's names
])
def test_ranks_are_named_for_the_scopes_eras(client, params, expected):
    assert ranks(client, **params)[5] == expected


def test_a_name_that_did_not_change_has_no_earlier_name(client):
    names = ranks(client)
    assert len(names) == 12
    assert {names[t] for t in (1, 11)} == {("Initiate", None, None), ("Eternus", None, None)}


def test_an_era_ending_exactly_at_the_change_is_all_old_names(client, api_db):
    api_db.execute("UPDATE patch_eras SET started_at = ? WHERE era_id = ?",
                   ("2026-07-30T17:00:00Z", AFTER))
    api_db.commit()
    assert ranks(client, era_ids="2")[5] == OLD
    assert ranks(client, era_ids="3")[5] == NEW


def test_item_coverage_names_each_era_in_its_own_ladder(client, api_db):
    api_db.execute("INSERT INTO items(item_id, name, fetched_at) VALUES (?, 'Item', 't')", (ITEM,))
    for era in (0, BEFORE, ACROSS, AFTER):
        api_db.execute("INSERT INTO baseline_hero_totals VALUES (1, ?, ?, 50, 59, 0, 1000, 't')",
                       (HERO, era))
        api_db.execute(
            "INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id, badge_min,"
            " badge_max, wins, matches, avg_purchase_s, fetched_at)"
            " VALUES (1, ?, ?, ?, 50, 59, 0, 400, 300, 't')", (HERO, ITEM, era))
    api_db.commit()

    def used(**params):
        body = client.get(f"/api/items/{ITEM}", params=params).json()
        return [(b["name"], b["earlier_name"], b["renamed_at"])
                for era in body["population"]["coverage"]["eras"] for b in era["used"]
                if b["badge_min"] == 50]

    assert used(era_ids="1,2,3") == [OLD, BOTH, NEW]
    assert used() == [BOTH]
