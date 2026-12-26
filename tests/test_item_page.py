"""Slice 3.2: the item page API. Acceptance scenarios 68-78 and 80 in
docs/presentation-spec.md (the page itself is tested in the frontend)."""
import json

import pytest
from fastapi.testclient import TestClient

from api import service
from api.app import app
from api.scope import make_scope
from stats import BASELINE_FLOOR, wilson_interval
from stats.items import RANK_FEW_PURCHASES, RANK_RANKED, RANK_TOO_FEW_GAMES
from tests.conftest import ERA2, HERO_ME, IT_WATCH, IT_WEAK, JUNE, ME

POPULAR, STATS_ONLY, LEGACY, COMPONENT = 500, 501, 502, 503
HAZE, LASH, BEBOP = 17, 20, 15          # heroes conftest already names
DETAILS = [{"type": "active", "text": ["Become immune."],
            "stats": [{"label": "Duration", "value": "4.5s"}]}]
STATS = [{"type": "innate", "text": [], "stats": [{"label": "Ammo", "value": "+30%"}]}]


@pytest.fixture
def client(api_db):
    return TestClient(app)


@pytest.fixture
def seed(api_db):
    """add_hero(...) writes one bracket's hero total and, with buyers, its item row."""
    def add(hero, *, badge=50, games=None, buyers=None, item=POPULAR, era=0, buy_s=300.0):
        badge_max = 116 if badge == 110 else badge + 9
        if games is not None:
            api_db.execute(
                "INSERT INTO baseline_hero_totals VALUES (1, ?, ?, ?, ?, 0, ?, 't')",
                (hero, era, badge, badge_max, games))
        if buyers is not None:
            api_db.execute(
                "INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id,"
                " badge_min, badge_max, wins, matches, avg_purchase_s, fetched_at)"
                " VALUES (1, ?, ?, ?, ?, ?, 0, ?, ?, 't')",
                (hero, item, era, badge, badge_max, buyers, buy_s))
        api_db.commit()

    # conftest's one-bracket (0-116) item rows would sit beside the decade brackets.
    api_db.execute("DELETE FROM baseline_hero_item_stats WHERE badge_min = 0")
    api_db.executemany(
        "INSERT INTO items(item_id, name, tier, slot_type, cost, is_active, is_disabled,"
        " details_json, fetched_at) VALUES (?, ?, ?, 'spirit', ?, ?, ?, ?, 't')",
        [(POPULAR, "Extra Spirit", 1, 800, 0, 0, json.dumps(DETAILS)),
         (STATS_ONLY, "Colossus", 5, 9999, 1, 0, json.dumps(STATS)),
         (LEGACY, "Spirit Armor", 2, 1600, 0, 1, json.dumps(DETAILS)),
         (COMPONENT, "Extra Regen", 1, 800, 0, 0, None)])
    api_db.execute("INSERT INTO item_components VALUES (?, ?)", (POPULAR, COMPONENT))
    api_db.executemany("INSERT INTO baseline_refresh_state VALUES (?, 't')", [(0,), (1,), (2,)])
    api_db.commit()
    return add


def page(client, item=POPULAR, **params):
    resp = client.get(f"/api/items/{item}", params=params)
    assert resp.status_code == 200, resp.text
    return resp.json()


def use(client, item, **params):
    resp = client.get(f"/api/items/{item}/use", params=params)
    assert resp.status_code == 200, resp.text
    return resp.json()


def buy(conn, item, match_ids, buy_s=600):
    conn.executemany(
        "INSERT INTO match_item_purchases(match_id, player_slot, account_id, item_id,"
        " purchase_time_s, sold_time_s) VALUES (?, 1, ?, ?, ?, 0)",
        [(m, ME, item, buy_s) for m in match_ids])
    conn.commit()


# ── Scenario 68: a popular item ──────────────────────────────────────────────

def test_popular_item_ranks_heroes_and_prints_its_coverage(client, seed):
    seed(HAZE, games=1000, buyers=400)
    seed(LASH, games=1000, buyers=900, buy_s=200.0)
    seed(HAZE, badge=60, games=1000, buyers=800, buy_s=600.0)
    seed(LASH, badge=60, games=1000, buyers=300, buy_s=200.0)

    population = page(client)["population"]

    assert population["reason"] is None and population["floor"] == BASELINE_FLOOR
    assert [(h["hero_name"], h["buy_rate"], h["buyers"], h["games"], h["rank_status"])
            for h in population["heroes"]] == [
        ("Haze", 0.6, 1200, 2000, RANK_RANKED), ("Lash", 0.6, 1200, 2000, RANK_RANKED)]
    # Weighted by buyers: (400 * 300 + 800 * 600) / 1200.
    assert population["heroes"][0]["avg_purchase_s"] == 500.0
    coverage = population["coverage"]
    assert (coverage["all_time"], coverage["games_used"], coverage["games_in_scope"],
            coverage["share"]) == (True, 4000, 4000, 1.0)
    [era] = coverage["eras"]
    assert era["era_id"] is None and era["missing"] == []
    assert [(b["badge_min"], b["badge_max"], b["name"]) for b in era["used"]] == [
        (50, 59, None), (60, 69, None)]      # this fixture loads no seasonal ranks


def test_brackets_carry_the_rank_selectors_names(client, seed, api_db):
    api_db.execute("INSERT OR REPLACE INTO ranks(rank_system, tier, name, fetched_at)"
                   " VALUES ('seasonal', 5, 'Mystic', 't')")
    seed(HAZE, games=1000, buyers=400)
    [era] = page(client)["population"]["coverage"]["eras"]
    assert era["used"][0]["name"] == "Mystic"


def test_ranking_order_is_rate_then_games(client, seed):
    seed(HAZE, games=100, buyers=50)
    seed(LASH, games=1000, buyers=500)
    seed(BEBOP, games=100, buyers=90)
    assert [h["hero_id"] for h in page(client)["population"]["heroes"]] == [BEBOP, LASH, HAZE]


def test_coverage_names_each_selected_era(client, seed):
    seed(HAZE, games=100, buyers=50, era=1)
    seed(HAZE, badge=60, games=300, buyers=30, era=ERA2)
    seed(HAZE, games=9999, buyers=9999)            # all-time rows stay out of an era scope

    population = page(client, era_ids="1,2")["population"]

    assert population["heroes"][0]["games"] == 400
    coverage = population["coverage"]
    assert coverage["all_time"] is False
    assert [(e["label"], [b["badge_min"] for b in e["used"]]) for e in coverage["eras"]] == [
        ("E1", [50]), ("E2", [60])]


def test_rank_range_narrows_the_population(client, seed):
    seed(HAZE, games=100, buyers=50)
    seed(HAZE, badge=60, games=300, buyers=30)
    population = page(client, badge_min=60, badge_max=69)["population"]
    assert population["heroes"][0]["games"] == population["coverage"]["games_in_scope"] == 300


# ── Scenarios 69, 70, 80: the reference section ──────────────────────────────

def test_reference_fields_and_components(client, seed):
    item = page(client)["item"]
    assert (item["name"], item["cost"], item["is_active"], item["is_disabled"]) == \
        ("Extra Spirit", 800, False, False)
    assert item["details"] == DETAILS
    assert item["components"] == [
        {"item_id": COMPONENT, "name": "Extra Regen", "image_url": None}]


def test_item_without_text_has_stats_and_no_placeholder_cost(client, seed):
    item = page(client, STATS_ONLY)["item"]
    assert item["details"] == STATS
    assert item["cost"] is None and item["is_active"] is True


def test_item_whose_reference_fields_are_not_loaded_yet(client, seed):
    item = page(client, IT_WEAK)["item"]
    assert (item["cost"], item["is_active"], item["is_disabled"]) == (None, None, None)
    assert item["details"] == [] and item["components"] == []


def test_disabled_item_without_population_rows(client, seed, api_db):
    seed(HAZE, games=1000, buyers=400)             # the bracket works, for another item
    buy(api_db, LEGACY, [4000, 4001])

    body = page(client, LEGACY)

    assert body["item"]["is_disabled"] is True
    assert body["population"]["reason"] == "no_purchases"
    assert body["population"]["heroes"] == []
    assert body["population"]["coverage"]["games_used"] == 1000
    assert use(client, LEGACY)["buyers"] == 2


@pytest.mark.parametrize("path", ["/api/items/99999", "/api/items/99999/use"])
def test_unknown_item_is_a_404(client, seed, path):
    resp = client.get(path)
    assert (resp.status_code, resp.json()) == (404, {"detail": "Item not found"})


# ── Scenario 71: heroes that can't be ranked ─────────────────────────────────

def test_heroes_below_a_floor_come_last_without_a_rate(client, seed):
    seed(HAZE, games=BASELINE_FLOOR, buyers=20)
    seed(LASH, games=BASELINE_FLOOR - 1, buyers=25)
    seed(BEBOP, games=500)

    heroes = page(client)["population"]["heroes"]

    assert [(h["hero_id"], h["rank_status"], h["buy_rate"]) for h in heroes] == [
        (HAZE, RANK_RANKED, 0.6667),
        (BEBOP, RANK_FEW_PURCHASES, None),
        (LASH, RANK_TOO_FEW_GAMES, None)]
    assert heroes[1]["buyers"] is None             # unknown, not zero


# ── Scenario 72: missing brackets ────────────────────────────────────────────

def missing(population):
    [era] = population["coverage"]["eras"]
    return {b["badge_min"]: b["reason"] for b in era["missing"]}


def fail(conn, badge, endpoint="item-stats", era=0):
    conn.execute("INSERT INTO baseline_fetch_failures(era_id, endpoint, badge_min, same_lane,"
                 " attempts, next_retry_at) VALUES (?, ?, ?, 0, 1, 't')", (era, endpoint, badge))
    conn.commit()


def test_missing_bracket_counts_on_neither_side_and_is_named(client, seed, api_db):
    seed(HAZE, games=1000, buyers=400)
    seed(HAZE, badge=60, games=3000)
    fail(api_db, 60)
    seed(HAZE, badge=70, buyers=300)               # item rows, but no hero total

    population = page(client)["population"]

    assert population["heroes"][0]["games"] == 1000 and population["heroes"][0]["buyers"] == 400
    assert missing(population) == {60: "fetch_failed", 70: "not_reported"}
    coverage = population["coverage"]
    assert (coverage["games_used"], coverage["games_in_scope"], coverage["share"]) == \
        (1000, 4000, 0.25)


def test_unranked_games_are_never_a_failed_fetch(client, seed, api_db):
    seed(HAZE, games=1000, buyers=400)
    seed(HAZE, badge=0, games=9000)
    fail(api_db, 0)
    assert missing(page(client)["population"]) == {0: "not_reported"}


def test_bracket_missing_on_both_sides(client, seed, api_db):
    """In neither baseline table: only the failure record tells us it exists."""
    seed(HAZE, games=1000, buyers=400)
    fail(api_db, 60)
    assert missing(page(client)["population"]) == {60: "fetch_failed"}


def test_era_never_fetched(client, seed, api_db):
    api_db.execute("DELETE FROM baseline_refresh_state WHERE era_id = ?", (ERA2,))
    api_db.commit()
    population = page(client, era_ids=str(ERA2), badge_min=50, badge_max=69)["population"]
    assert population["reason"] == "no_baseline"
    assert missing(population) == {50: "not_fetched", 60: "not_fetched"}
    assert population["coverage"]["share"] is None


def test_empty_database_is_a_404_not_an_error(empty_db_path):
    assert TestClient(app).get("/api/items/1").status_code == 404


# ── Scenarios 73, 74: Your use ───────────────────────────────────────────────

def test_never_bought(client, seed):
    body = use(client, POPULAR)
    games = body["games"]
    low, high = wilson_interval(0, games)
    assert games > 0 and (body["buyers"], body["buy_rate"]) == (0, 0.0)
    assert (body["ci_low"], body["ci_high"]) == (round(low, 4), round(high, 4))
    assert [h["item"] for h in body["heroes"]] == [None]
    assert body["heroes"][0]["hero_games"] == games


def test_use_row_equals_the_items_table_row(client, seed):
    seed(HERO_ME, games=1000, buyers=500, item=IT_WEAK, buy_s=540.0)
    [hero] = use(client, IT_WEAK)["heroes"]
    [row] = [r for r in client.get(f"/api/items?hero_id={HERO_ME}").json()
             if r["item_id"] == IT_WEAK]

    assert hero["item"] == row
    assert row["purchase_timing_delta_s"] == 60.0
    low, high = wilson_interval(30, hero["hero_games"])
    assert (hero["buyers"], hero["ci_low"], hero["ci_high"]) == \
        (30, round(low, 4), round(high, 4))
    assert (hero["population_buy_rate"], hero["population_games"]) == (0.5, 1000)


def test_unanalyzed_games_are_not_counted_as_games_without_the_item(client, seed, api_db):
    before = use(client, IT_WEAK)["games"]
    api_db.execute(
        "INSERT INTO account_match_summaries(account_id, match_id, hero_id, start_time,"
        " duration_s, game_mode, won, fetched_at) VALUES (?, 9999, ?, ?, 1800, '1', 1, ?)",
        (ME, HERO_ME, JUNE, JUNE))
    api_db.commit()
    record = client.get("/api/hero-records").json()["heroes"][0]
    assert record["games"] == before + 1           # the summary is visible elsewhere
    assert use(client, IT_WEAK)["games"] == before


def test_population_rate_is_null_when_the_hero_is_not_ranked(client, seed):
    seed(HERO_ME, games=BASELINE_FLOOR - 1, buyers=25, item=IT_WEAK)
    [hero] = use(client, IT_WEAK)["heroes"]
    assert hero["population_buy_rate"] is None
    assert hero["population_games"] == BASELINE_FLOOR - 1


def test_use_follows_the_personal_scope(client, seed):
    all_games = use(client, IT_WATCH)["games"]
    assert use(client, IT_WATCH, badge_min=20, badge_max=29)["games"] == 4 < all_games


def test_use_heroes_are_ordered_by_games(client, seed, api_db):
    api_db.execute("UPDATE match_players SET hero_id = ? WHERE account_id = ?"
                   " AND match_id IN (1000, 1001)", (BEBOP, ME))
    api_db.commit()
    assert [h["hero_id"] for h in use(client, IT_WEAK)["heroes"]] == [HERO_ME, BEBOP]


# ── Scenarios 75, 77: no account ─────────────────────────────────────────────

def test_missing_account_never_falls_back_to_the_default_one(client, seed, api_db, monkeypatch):
    """user 1's self account has a rank; the page must not read it."""
    seed(HAZE, games=1000, buyers=400)
    seed(HAZE, badge=60, games=1000, buyers=100)
    monkeypatch.setattr(service.queries, "resolve_self_account_id",
                        lambda *a, **k: pytest.fail("fell back to the default account"))
    plain = page(client)["population"]
    relative = page(client, compare_to="bracket-above", date_window="since-return")["population"]

    assert relative.pop("not_applied") == ["since-return", "bracket-above"]
    assert plain.pop("not_applied") == []
    assert relative == plain


def test_fixed_window_applies_without_an_account(client, seed):
    seed(HAZE, games=1000, buyers=400)
    seed(HAZE, games=100, buyers=90, era=ERA2)
    population = page(client, date_window="last-30-days")["population"]
    assert population["not_applied"] == []
    assert [e["label"] for e in population["coverage"]["eras"]] == ["E2"]


def test_no_overlap_between_eras_and_dates(client, seed):
    population = page(client, era_ids="1", date_window="last-30-days")["population"]
    assert (population["reason"], population["coverage"]) == ("no_eras", None)


def test_account_with_no_rank_keeps_the_no_comparison_rule(client, seed):
    seed(HAZE, games=1000, buyers=400)
    population = page(client, account_id=ME, compare_to="bracket-above")["population"]
    assert (population["reason"], population["comparison_reason"], population["heroes"]) == \
        ("no_comparison", "no_rank", [])


def test_bracket_above_moves_the_population(api_db, seed, monkeypatch):
    seed(HAZE, games=1000, buyers=400)
    seed(HAZE, badge=60, games=1000, buyers=100)
    monkeypatch.setattr(service, "_current_rank",
                        lambda *a: {"badge": 56, "rank_system": "seasonal"})
    monkeypatch.setattr(service, "_current_rank_system", lambda *a: "seasonal")
    body = service.item_page(api_db, make_scope(ME, compare_to="bracket-above"), POPULAR)
    assert body["population"]["heroes"][0]["buy_rate"] == 0.1


# ── Scenario 78: Street Brawl ────────────────────────────────────────────────

def test_street_brawl_has_reference_only(client, seed):
    seed(HAZE, games=1000, buyers=400)
    body = page(client, game_mode="4")
    assert body["item"]["name"] == "Extra Spirit"
    assert (body["population"]["reason"], body["population"]["heroes"]) == ("street_brawl", [])
    personal = use(client, POPULAR, game_mode="4")
    assert (personal["reason"], personal["heroes"]) == ("street_brawl", [])


# ── Scenarios 81-82: the item list ───────────────────────────────────────────

def test_item_list_has_every_named_item_by_tier_then_name(client, api_db, seed):
    api_db.executemany(
        "INSERT INTO items(item_id, name, tier, slot_type, is_disabled, fetched_at)"
        " VALUES (?, ?, 1, 'spirit', ?, 't')",
        [(510, "upgrade_yule_log", 0), (511, "Upgrade Kit", None)])
    api_db.commit()

    # conftest's own items have no tier.
    rows = [r for r in client.get("/api/item-list").json() if r["tier"]]

    assert [r["name"] for r in rows] == [
        "Extra Regen", "Extra Spirit", "Upgrade Kit", "Spirit Armor", "Colossus"]
    assert rows[1] == {"item_id": POPULAR, "name": "Extra Spirit", "image_url": None,
                       "tier": 1, "slot_type": "spirit", "is_disabled": False}
    assert [r["is_disabled"] for r in rows] == [False, False, None, True, False]
