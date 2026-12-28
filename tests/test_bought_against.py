"""Slice 3.3: who an item is bought against, and the notes. Acceptance scenarios
84-91 in docs/presentation-spec.md (the page itself is tested in the frontend)."""
import json
import random
from pathlib import Path

import pytest
from fastapi.testclient import TestClient

from api import cache, item_notes, queries
from api.app import app
from api.scope import make_scope
from stats import BASELINE_FLOOR
from tests.conftest import ERA1, ERA2, JUNE, MAY, ME
from tests.fakes import load_fixture
from tracker.reference import load_ranks

ITEM, PLAIN = 700, 701              # ITEM can depend on the enemy; PLAIN never does
FOE = 200                           # the enemy hero that can matter
HEROES = range(FOE, FOE + 16)
E1_START, E2_START = "2020-01-01T00:00:00+00:00", "2026-06-01T00:00:00+00:00"


@pytest.fixture
def client(api_db):
    return TestClient(app)


@pytest.fixture
def world(api_db):
    """add(...) writes random 6v6 matches; conftest's 1v1 ones are cleared first."""
    for table in ("match_item_purchases", "match_players", "matches"):
        api_db.execute(f"DELETE FROM {table}")
    api_db.executemany("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, ?, 't')",
                       [(h, f"Hero {h}") for h in HEROES])
    api_db.executemany("INSERT INTO items(item_id, name, fetched_at) VALUES (?, ?, 't')",
                       [(ITEM, "Test Item"), (PLAIN, "Plain Item")])
    api_db.commit()
    rng, ids = random.Random(7), iter(range(10_000, 99_999))

    def add(matches, *, against_foe=0.3, otherwise=0.3, badges=(50, 50), era=ERA2,
            mode="1", foe=None):
        """foe=True puts FOE in every match, False in none, None leaves it to chance."""
        for match_id in (next(ids) for _ in range(matches)):
            pool = [h for h in HEROES if h != FOE]
            picks = (rng.sample(HEROES, 12) if foe is None else
                     rng.sample(pool, 11) + [FOE] if foe else rng.sample(pool, 12))
            api_db.execute(
                "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team,"
                " era_id, average_badge_team0, average_badge_team1, raw_json, ingested_at)"
                " VALUES (?, ?, 1800, ?, 0, ?, ?, ?, '{}', 't')",
                (match_id, JUNE if era == ERA2 else MAY, mode, era, *badges))
            for slot, hero in enumerate(picks):
                team = slot // 6
                enemies = picks[6:] if team == 0 else picks[:6]
                account = ME if slot == 0 else 500 + slot
                api_db.execute(
                    "INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team,"
                    " won) VALUES (?, ?, ?, ?, ?, ?)",
                    (match_id, slot, account, hero, team, 1 - team))
                rate = against_foe if FOE in enemies else otherwise
                bought = [PLAIN] + [ITEM] * (rng.random() < rate)
                api_db.executemany(
                    "INSERT INTO match_item_purchases(match_id, player_slot, account_id, item_id,"
                    " purchase_time_s) VALUES (?, ?, ?, ?, 600)",
                    [(match_id, slot, account, i) for i in bought])
        api_db.commit()

    return add


@pytest.fixture
def notes(tmp_path, monkeypatch):
    """write(...) replaces the notes file with the given entries."""
    path = tmp_path / "item_notes.json"
    monkeypatch.setattr(item_notes, "NOTES_PATH", path)

    def write(*entries):
        path.write_text(json.dumps(entries), encoding="utf-8")
    write()
    return write


def note(**changes):
    return {"item_id": ITEM, "text": "FAKE NOTE for tests", "written_on": "2026-06-20",
            "era_started_at": E2_START, **changes}


def page(client, item=ITEM, **params):
    resp = client.get(f"/api/items/{item}", params=params)
    assert resp.status_code == 200, resp.text
    return resp.json()


def against(client, item=ITEM, **params):
    return page(client, item, **params)["bought_against"]


# ── Scenario 84: a clear relationship ────────────────────────────────────────

def test_clear_relationship_is_listed_with_its_samples(client, world):
    world(150, against_foe=0.6, otherwise=0.1)
    body = against(client)

    assert body["reason"] is None and body["floor"] == BASELINE_FLOOR
    [row] = body["heroes"]
    assert (row["hero_id"], row["hero_name"]) == (FOE, f"Hero {FOE}")
    assert 0 < row["ci_low"] < row["difference"] < row["ci_high"]
    facing = row["facing"]
    assert facing["players"] == 6 * facing["matches"] and 0 < facing["buyers"] < facing["players"]
    assert row["not_facing"]["matches"] >= BASELINE_FLOOR
    # Two items clear the floor, and both items' pairs are corrected for.
    assert (body["heroes_tested"], body["pairs_tested"]) == (16, 32)


# ── Scenario 85: no relationship ─────────────────────────────────────────────

def test_no_relationship_lists_nothing(client, world):
    world(150)
    body = against(client)
    assert (body["reason"], body["heroes"]) == ("none_found", [])


def test_items_and_heroes_that_arrive_together_are_not_related(client, world):
    """Before E2 there is no FOE and nobody buys the item; in E2 there are both. The
    buyer's hero alone can't explain that away, the era can."""
    world(100, era=ERA1, foe=False, against_foe=0.0, otherwise=0.0)
    world(100, era=ERA2, foe=True, against_foe=0.5, otherwise=0.5)
    assert against(client)["heroes"] == []


# ── Scenario 86: below the floor ─────────────────────────────────────────────

def test_pair_below_the_floor_is_not_shown(client, world):
    world(BASELINE_FLOOR - 1, foe=True, against_foe=1.0, otherwise=0.0)
    world(150, foe=False, against_foe=0.0, otherwise=0.1)
    body = against(client)
    assert body["heroes"] == [] and body["heroes_tested"] == 15
    world(1, foe=True, against_foe=1.0, otherwise=0.0)
    assert [h["hero_id"] for h in against(client)["heroes"]] == [FOE]


def test_rarely_bought_item_says_so(client, world):
    world(60, against_foe=0.02, otherwise=0.02)
    body = against(client)
    assert (body["reason"], body["heroes"]) == ("too_few_purchases", [])
    assert 0 < body["purchases"] < BASELINE_FLOOR


# ── Scenario 87: the population ──────────────────────────────────────────────

def test_population_is_the_local_matches_and_names_its_scope(client, world):
    world(40)
    world(35, era=ERA1)
    world(50, mode="4")                                   # Street Brawl never mixes in
    body = against(client)
    assert (body["matches"], body["all_time"], body["eras"], body["brackets"]) == \
        (75, True, [], None)

    body = against(client, era_ids=str(ERA2), badge_min=50, badge_max=69)
    assert (body["matches"], body["all_time"]) == (40, False)
    assert [e["label"] for e in body["eras"]] == ["E2"]
    assert [(b["badge_min"], b["badge_max"]) for b in body["brackets"]] == [(50, 59), (60, 69)]


def test_same_answer_with_and_without_an_account(client, world):
    """The scoped player's own rows count: this is not a comparison with them."""
    world(60)
    assert against(client, account_id=ME) == against(client)


def test_rank_range_follows_the_buyers_team_and_keeps_the_enemy_lineup(client, world):
    """Team 0 is in range, team 1 is not: only team 0 buys, but its enemies count."""
    world(150, badges=(50, 80), against_foe=0.7, otherwise=0.1)
    body = against(client, badge_min=50, badge_max=59)
    assert body["matches"] == 150
    [row] = body["heroes"]
    assert row["hero_id"] == FOE
    assert row["facing"]["players"] + row["not_facing"]["players"] <= 6 * 150


def test_players_with_no_recorded_purchase_are_unknown(api_db, world):
    """Counting them as "didn't buy" would lower the rate on whichever side they are."""
    world(20)
    api_db.execute("DELETE FROM match_item_purchases WHERE player_slot = 3")
    population = queries.bought_against_population(api_db, make_scope(), ITEM)
    assert len(population["games"]) == 20 * 11
    # They are still someone the other team faced.
    assert all(len(g.enemy_heroes) == 6 for g in population["games"])


# ── Scenario 88: the rank range ──────────────────────────────────────────────

def test_rank_range_that_drops_recent_matches_says_how_many(client, world):
    world(10, badges=(50, 50))
    world(80, badges=(0, 0))
    world(5, badges=(None, None))
    body = against(client, badge_min=50, badge_max=59)
    assert (body["reason"], body["matches"], body["unranked_matches_left_out"]) == \
        ("too_few_matches", 10, 85)
    # All ranks leaves nothing out, and a range from the bottom keeps badge 0.
    assert against(client)["unranked_matches_left_out"] == 0
    from_bottom = against(client, badge_min=0, badge_max=59)
    assert (from_bottom["matches"], from_bottom["unranked_matches_left_out"]) == (90, 5)


# ── Scopes with no population ────────────────────────────────────────────────

@pytest.mark.parametrize("params, reason", [
    ({"game_mode": "4"}, "street_brawl"),
    ({"account_id": ME, "compare_to": "bracket-above"}, "no_comparison"),
    ({"era_ids": "1", "date_window": "last-30-days"}, "no_eras")])
def test_scopes_that_select_no_population(client, world, params, reason):
    world(40)
    body = against(client, **params)
    assert (body["reason"], body["heroes"], body["matches"]) == (reason, [], None)


def test_no_matches_at_all(client, world):
    body = against(client)
    assert (body["reason"], body["matches"]) == ("too_few_matches", 0)


# ── Caching ──────────────────────────────────────────────────────────────────

def test_cached_like_the_live_baselines(api_db, world, monkeypatch):
    world(40)
    calls = []
    real = queries.bought_against_population
    monkeypatch.setattr(queries, "bought_against_population",
                        lambda *a: calls.append(a) or real(*a))

    def read(item=ITEM, **scope):
        return cache.cached_bought_against(api_db, make_scope(**scope), item)

    first = read()
    assert read(account_id=ME, in_lane=True, min_games=9) == first and len(calls) == 1
    read(PLAIN)
    read(era_ids=str(ERA2))
    read(badge_min=50)
    assert len(calls) == 4
    world(1)                                              # a new match invalidates
    assert read()["matches"] == 41


# ── Scenarios 89-91: notes ───────────────────────────────────────────────────

def test_note_for_the_current_era(client, world, notes):
    notes(note())
    assert page(client)["notes"] == [{
        "text": "FAKE NOTE for tests", "written_on": "2026-06-20", "enemy_hero": None,
        "era": {"label": "E2", "started_at": E2_START}, "is_stale": False}]


def test_note_for_an_older_era_is_stale(client, world, notes):
    notes(note(era_started_at=E1_START))
    [shown] = page(client)["notes"]
    assert shown["is_stale"] is True and shown["era"]["label"] == "E1"


def test_note_goes_stale_when_a_newer_era_is_confirmed_not_before(client, api_db, world, notes):
    notes(note(era_started_at="2026-06-01T00:00:00Z"))    # same instant, other spelling
    api_db.execute("INSERT INTO era_candidates(post_url, post_title, posted_at)"
                   " VALUES ('url', 'E3', '2026-07-01T00:00:00+00:00')")
    api_db.commit()
    assert page(client)["notes"][0]["is_stale"] is False
    api_db.execute("INSERT INTO patch_eras(label, started_at)"
                   " VALUES ('E3', '2026-07-01T00:00:00+00:00')")
    api_db.commit()
    assert page(client)["notes"][0]["is_stale"] is True


def test_note_for_an_era_that_is_not_confirmed_is_stale_and_unnamed(client, world, notes):
    notes(note(era_started_at="2026-05-05T00:00:00Z"))
    [shown] = page(client)["notes"]
    assert shown["is_stale"] is True and shown["era"]["label"] is None


def test_item_with_no_notes(client, world, notes):
    notes(note(item_id=PLAIN))
    assert page(client)["notes"] == []


def test_hero_notes_come_after_general_ones_and_show_in_every_mode(client, world, notes):
    notes(note(enemy_hero_id=FOE, text="FAKE HERO NOTE"), note())
    shown = page(client, game_mode="4")["notes"]
    assert [n["text"] for n in shown] == ["FAKE NOTE for tests", "FAKE HERO NOTE"]
    assert shown[1]["enemy_hero"] == {
        "hero_id": FOE, "hero_name": f"Hero {FOE}", "hero_image_url": None}


@pytest.mark.parametrize("broken", [
    {"enemy_hero": FOE},                                  # a typo must not drop the hero
    {"enemy_hero_id": "Haze"}, {"item_id": None}, {"text": "  "}, {"written_on": "June"},
    {"era_started_at": "2026-06-01"}])                    # no time zone: not an instant
def test_broken_entry_is_skipped_and_logged(client, world, notes, caplog, broken):
    notes(note(**broken), note(text="FAKE GOOD NOTE"))
    assert [n["text"] for n in page(client)["notes"]] == ["FAKE GOOD NOTE"]
    assert "item_notes.json entry 0" in caplog.text


def test_unreadable_file_costs_the_notes_and_not_the_page(client, world, notes, caplog):
    item_notes.NOTES_PATH.write_text("[{", encoding="utf-8")
    assert page(client)["notes"] == []
    assert "item_notes.json" in caplog.text


def test_the_shipped_file_is_valid():
    """Fails on a bad entry, so a mistake shows up here and not as a missing note."""
    shipped = Path(__file__).parent.parent / "db" / "seeds" / "item_notes.json"
    assert item_notes.NOTES_PATH == shipped
    for entry in json.loads(shipped.read_text(encoding="utf-8")):
        item_notes.parse_note(entry)


# ── Scenario 94: rank names come from the matches counted ────────────────────

def _bracket_names(body):
    return [(b["name"], b["earlier_name"]) for b in body["brackets"]]


def test_ranks_are_named_for_the_matches_counted(api_db, client, world):
    """ERA2 runs from June to now, so its dates alone would give both names."""
    load_ranks(api_db, load_fixture("assets_ranks_seasonal.json"), "t")
    world(40)                                                    # ranked, all in June
    world(5, badges=(0, 0))
    api_db.execute("UPDATE matches SET start_time = '2026-12-01T00:00:00+00:00'"
                   " WHERE average_badge_team0 = 0")             # recent, unranked
    api_db.commit()
    scope = {"era_ids": str(ERA2), "badge_min": 0, "badge_max": 59}
    body = against(client, **scope)
    assert body["matches"] == 45
    assert _bracket_names(body)[0] == (None, None)               # badges 0-9
    assert _bracket_names(body)[-1] == ("Ritualist", None)
    assert not {"ranked_from", "ranked_to"} & set(body)

    api_db.execute("UPDATE matches SET start_time = '2026-12-01T00:00:00+00:00'"
                   " WHERE match_id = (SELECT MAX(match_id) FROM matches"
                   "                   WHERE average_badge_team0 = 50)")
    api_db.commit()
    cache.LIVE_BASELINE_CACHE.clear()
    assert _bracket_names(against(client, **scope))[-1] == ("Mystic", "Ritualist")


def test_with_no_ranked_match_the_era_names_the_ranks(api_db, client, world):
    load_ranks(api_db, load_fixture("assets_ranks_seasonal.json"), "t")
    world(5, badges=(0, 0))
    body = against(client, era_ids=str(ERA2), badge_min=50, badge_max=59)
    assert _bracket_names(body) == [("Mystic", "Ritualist")]
