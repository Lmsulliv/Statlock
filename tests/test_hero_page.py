"""Slice 3.4: the hero page additions. Acceptance scenarios 96-102 in
docs/presentation-spec.md (95, 100's text and 103 are tested in the frontend)."""
import pytest
from fastapi.testclient import TestClient

from api import service
from api.app import app
from api.scope import make_scope
from stats import BASELINE_FLOOR, wilson_interval
from tests.conftest import (
    E_BRACKET, E_ERA, E_TWO, E_WEAK, ENEMY, ERA2, HERO_BRAWL, HERO_ME, IT_WATCH, IT_WEAK,
    JUNE, MAY, ME,
)

MY_GAMES = 49                       # conftest's Normal games on HERO_ME
NEVER, OFTEN, RETIRED, INTERNAL, NICHE = 500, 501, 502, 503, 504


@pytest.fixture
def client(api_db):
    return TestClient(app)


def get(client, path, **params):
    resp = client.get(path, params=params)
    assert resp.status_code == 200, resp.text
    return resp.json()


# ── Popular items you buy less often ─────────────────────────────────────────

@pytest.fixture
def totals(api_db):
    """totals(games, {item: buyers}) writes one bracket of HERO_ME's baseline."""
    api_db.execute("DELETE FROM baseline_hero_item_stats")
    api_db.executemany(
        "INSERT INTO items(item_id, name, is_disabled, fetched_at) VALUES (?, ?, ?, 't')",
        [(NEVER, "Cold Front", 0), (OFTEN, "Extra Regen", 0), (RETIRED, "Spirit Armor", 1),
         (INTERNAL, "upgrade_secret", 0), (NICHE, "Warp Stone", 0)])
    api_db.commit()

    def add(games, buyers, *, badge=50, era=0, hero=HERO_ME):
        if games is not None:
            api_db.execute("INSERT INTO baseline_hero_totals VALUES (1, ?, ?, ?, ?, 0, ?, 't')",
                           (hero, era, badge, badge + 9, games))
        api_db.executemany(
            "INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id,"
            " badge_min, badge_max, wins, matches, avg_purchase_s, fetched_at)"
            " VALUES (1, ?, ?, ?, ?, ?, 0, ?, 300, 't')",
            [(hero, item, era, badge, badge + 9, n) for item, n in buyers.items()])
        api_db.commit()
    return add


def popular(client, hero=HERO_ME, **params):
    return get(client, "/api/popular-items", hero_id=hero, **params)


def test_popular_item_bought_clearly_less_is_listed(client, totals):
    # Scenario 97. IT_WEAK is in 30 of my 49 games and IT_WATCH in 5.
    totals(1000, {NEVER: 600, IT_WATCH: 700, IT_WEAK: 650, NICHE: 399})

    body = popular(client)

    assert (body["reason"], body["games"], body["games_needed"]) == (None, MY_GAMES, 0)
    assert (body["popular_share"], body["popular_count"], body["population_games"]) == \
        (0.4, 3, 1000)                                # NICHE is just under 40%
    assert [i["item_id"] for i in body["items"]] == [IT_WATCH, NEVER]      # most popular first
    low, high = wilson_interval(5, MY_GAMES)
    assert body["items"][0] == {
        "item_id": IT_WATCH, "name": "Extra Health", "image_url": None,
        "games": MY_GAMES, "buyers": 5, "buy_rate": round(5 / MY_GAMES, 4),
        "ci_low": round(low, 4), "ci_high": round(high, 4),
        "population_buy_rate": 0.7, "population_games": 1000}
    never = body["items"][1]
    assert (never["buyers"], never["buy_rate"], never["ci_low"]) == (0, 0.0, 0.0)


def test_disabled_and_internal_items_are_never_compared(client, totals):
    totals(1000, {RETIRED: 900, INTERNAL: 900, NEVER: 600})
    body = popular(client)
    assert [i["item_id"] for i in body["items"]] == [NEVER] and body["popular_count"] == 1


def test_rate_matches_the_item_page(client, totals):
    totals(1000, {NEVER: 600})
    totals(500, {NEVER: 450}, badge=60)
    [hero] = get(client, f"/api/items/{NEVER}")["population"]["heroes"]
    [item] = popular(client)["items"]
    assert (item["population_buy_rate"], item["population_games"]) == \
        (hero["buy_rate"], hero["games"]) == (0.7, 1500)


def test_below_the_games_minimum(client, totals):
    # Scenario 96: a rank range that keeps only my 4 low-badge games.
    totals(1000, {NEVER: 900}, badge=20)
    body = popular(client, badge_min=20, badge_max=29)
    assert (body["reason"], body["games"], body["games_minimum"], body["games_needed"]) == \
        ("too_few_games", 4, 10, 6)
    assert body["items"] == [] and body["popular_count"] is None


def test_provisional_games_do_not_count(client, totals, api_db):
    totals(1000, {NEVER: 900})
    api_db.execute(
        "INSERT INTO account_match_summaries(match_id, account_id, hero_id, start_time,"
        " game_mode, won, fetched_at) VALUES (9999, ?, ?, ?, '1', 1, 't')", (ME, HERO_ME, JUNE))
    api_db.commit()
    records = get(client, "/api/hero-records")["heroes"]
    assert next(h for h in records if h["hero_id"] == HERO_ME)["games"] == MY_GAMES + 1
    assert popular(client)["games"] == MY_GAMES


def test_player_who_buys_every_popular_item(client, totals):
    # Scenario 98.
    totals(1000, {IT_WEAK: 600})
    body = popular(client)
    assert (body["reason"], body["popular_count"], body["items"]) == ("none_below", 1, [])


def test_no_item_is_popular(client, totals):
    totals(1000, {NICHE: 100})
    body = popular(client)
    assert (body["reason"], body["popular_count"]) == ("nothing_popular", 0)


def test_no_baseline_is_named_before_the_games_minimum(client, totals, api_db):
    # Scenario 99: hero totals exist, but the bracket's item call failed.
    totals(1000, {}, badge=20)
    api_db.execute("INSERT INTO baseline_fetch_failures VALUES (0, 'item-stats', 20, 0, 1, 't')")
    api_db.commit()
    body = popular(client, badge_min=20, badge_max=29)
    assert (body["reason"], body["games"], body["games_needed"]) == ("no_baseline", 4, None)
    assert (body["population_games"], body["items"]) == (0, [])
    [era] = body["coverage"]["eras"]
    assert [(b["badge_min"], b["reason"]) for b in era["missing"]] == [(20, "fetch_failed")]


def test_brackets_without_this_hero_are_no_baseline_for_it(client, totals):
    totals(1000, {NEVER: 900}, hero=E_TWO)
    assert popular(client)["reason"] == "no_baseline"


def test_thin_baseline(client, totals):
    totals(BASELINE_FLOOR - 1, {NEVER: 25})
    body = popular(client)
    assert (body["reason"], body["population_games"], body["games_needed"], body["items"]) == \
        ("thin_baseline", BASELINE_FLOOR - 1, None, [])


def test_item_rows_of_an_unusable_bracket_do_not_count(client, totals):
    totals(1000, {NEVER: 100})
    totals(None, {NEVER: 900}, badge=60)             # no hero totals: on neither side
    assert popular(client)["reason"] == "nothing_popular"


def test_coverage_names_eras_and_ranks(client, totals):
    # Scenario 100.
    totals(1000, {NEVER: 900}, era=ERA2)
    body = popular(client, era_ids=str(ERA2))
    assert body["coverage"]["all_time"] is False
    [era] = body["coverage"]["eras"]
    assert (era["label"], [b["badge_min"] for b in era["used"]]) == ("E2", [50])


@pytest.mark.parametrize("params, reason", [
    ({"game_mode": "4"}, "street_brawl"), ({"compare_to": "bracket-above"}, "no_comparison")])
def test_scopes_without_a_population(client, totals, params, reason):
    totals(1000, {NEVER: 900})
    body = popular(client, **params)
    assert (body["reason"], body["coverage"], body["population_games"], body["items"]) == \
        (reason, None, None, [])


# ── The games behind a matchup row ───────────────────────────────────────────

def games_against(client, enemy, hero=HERO_ME, **params):
    return get(client, f"/api/matchups/{enemy}/games", hero_id=hero, **params)


def test_two_game_matchup_lists_both(client):
    # Scenario 101. Same start time, so the higher match id comes first.
    rows = games_against(client, E_TWO)
    assert [r["match_id"] for r in rows] == [1001, 1000]
    assert set(rows[0]) == {"match_id", "start_time", "won", "kills", "deaths", "assists",
                            "duration_s"}
    assert (rows[0]["won"], rows[0]["duration_s"], rows[0]["kills"]) == (True, 1800, None)


def test_newest_first(client):
    rows = games_against(client, E_ERA)
    assert [r["start_time"] for r in rows] == [JUNE, JUNE, MAY, MAY]


@pytest.mark.parametrize("params", [
    {}, {"era_ids": str(ERA2)}, {"badge_min": 20, "badge_max": 29}, {"in_lane": True},
    {"date_window": "last-90-days"}])
def test_list_is_as_long_as_every_rows_count(client, api_db, params):
    # Scenarios 101-102. Lanes: I am in lane 1; Lash shares my pair in every third game.
    api_db.execute("UPDATE match_players SET lane = 1 WHERE account_id = ?", (ME,))
    api_db.execute("UPDATE match_players SET lane = CASE WHEN match_id % 3 = 0 THEN 2 ELSE 5 END"
                   " WHERE account_id = ?", (ENEMY,))
    api_db.commit()
    rows = get(client, "/api/matchups", hero_id=HERO_ME, **params)
    for row in rows:
        listed = games_against(client, row["enemy_hero_id"], **params)
        assert len(listed) == row["games"]
        assert sum(g["won"] for g in listed) == row["wins"]


def test_in_lane_keeps_only_the_same_lane_pair(client, api_db):
    # Scenario 102: lanes 1 and 2 are one pair, 3 is the next.
    api_db.execute("UPDATE match_players SET lane = 1 WHERE account_id = ?", (ME,))
    api_db.execute("UPDATE match_players SET lane = CASE match_id WHEN 1000 THEN 2 ELSE 3 END"
                   " WHERE account_id = ?", (ENEMY,))
    api_db.commit()
    assert [r["match_id"] for r in games_against(client, E_TWO, in_lane=True)] == [1000]
    assert len(games_against(client, E_TWO)) == 2


def test_only_this_hero_and_mode(client):
    assert games_against(client, E_WEAK, hero=HERO_BRAWL) == []
    assert len(games_against(client, E_BRACKET)) == 8


def test_no_account_is_empty_not_an_error(empty_db_path):
    client = TestClient(app)
    assert games_against(client, E_TWO) == []
    body = popular(client)
    assert (body["reason"], body["games"], body["items"]) == ("too_few_games", 0, [])


def test_service_and_api_agree(client, api_db):
    scope = make_scope(account_id=ME)
    assert service.matchup_games(api_db, scope, HERO_ME, E_TWO) == games_against(client, E_TWO)
