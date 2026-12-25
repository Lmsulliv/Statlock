"""Habit entries in the improvement digest (presentation-spec acceptance scenarios
45-49; the sentence and the Focus areas half are in Improvement.test.tsx).

One small world where each test seeds only the metrics it is about. Every other
column stays NULL, so it has no baseline and can't add an entry of its own. The
field plays constant values: only its mean and its size matter to a verdict.
"""
import pytest
from fastapi.testclient import TestClient

from api import service
from api.app import app
from api.scope import make_scope
from stats import (
    BASELINE_FLOOR,
    VERDICT_CLEAR_STRENGTH,
    VERDICT_CLEAR_WEAKNESS,
    VERDICT_FLOOR,
    VERDICT_LEANING_WEAKNESS,
)
from tracker.db import connect
from tracker.migrate import migrate

ME, FIELD, ENEMY = 1, 2, 3
HAZE, IVY, ENEMY_HERO = 7, 8, 9
ITEM = 100
WHEN = "2026-06-15T12:00:00+00:00"

LISTS = ("confirmed_weaknesses", "confirmed_strengths", "watch_list")
LOW = [1, 2, 1, 2, 1, 2]          # mean 1.5, clearly below 5
HIGH = [9, 10, 9, 10, 9, 10]      # mean 9.5, clearly above 5
LEANING_LOW = [4, 2, 5, 3, 6, 3]  # mean 3.83: only the 70% interval excludes 5


class World:
    def __init__(self, conn):
        self.conn = conn
        self.next_id = 1000

    def match(self, hero, *, account=ME, lane_denies=None, won=0, **stats):
        mid, self.next_id = self.next_id, self.next_id + 1
        self.conn.execute(
            "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team,"
            " average_badge_team0, average_badge_team1, raw_json, ingested_at)"
            " VALUES (?, ?, 600, '1', ?, 50, 50, '{}', ?)", (mid, WHEN, 0 if won else 1, WHEN))
        for slot, acct, hid, team, values in ((1, account, hero, 0, stats),
                                              (2, ENEMY, ENEMY_HERO, 1, {})):
            columns = "".join(f", {c}" for c in values)
            marks = ", ?" * len(values)
            self.conn.execute(
                f"INSERT INTO match_players(match_id, player_slot, account_id, hero_id, team,"
                f" won{columns}) VALUES (?, ?, ?, ?, ?, ?{marks})",
                (mid, slot, acct, hid, team, won if team == 0 else 1 - won, *values.values()))
        if lane_denies is not None:
            self.conn.execute(
                "INSERT INTO laning_stats(match_id, player_slot, denies, sampled_at_s)"
                " VALUES (?, 1, ?, 540)", (mid, lane_denies))
        self.conn.commit()
        return mid

    def field(self, hero, games=BASELINE_FLOOR, **stats):
        for _ in range(games):
            self.match(hero, account=FIELD, **stats)

    def mine(self, hero, **series):
        """One match per position: mine(HAZE, deaths=[1, 2]) plays two."""
        for values in zip(*series.values(), strict=True):
            self.match(hero, **dict(zip(series, values)))


@pytest.fixture
def world(tmp_path, monkeypatch):
    path = tmp_path / "habits.db"
    conn = connect(path)
    migrate(conn)
    monkeypatch.setenv("DEADLOCK_DB", str(path))
    for hid, name in ((HAZE, "Haze"), (IVY, "Ivy"), (ENEMY_HERO, "Lash")):
        conn.execute("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, ?, ?)",
                     (hid, name, WHEN))
    conn.execute("INSERT INTO tracked_accounts(account_id, is_self, added_at)"
                 " VALUES (?, 1, ?)", (ME, WHEN))
    conn.execute("INSERT INTO user_accounts(user_id, account_id, is_self, added_at)"
                 " VALUES (1, ?, 1, ?)", (ME, WHEN))
    conn.commit()
    return World(conn)


def digest(**params):
    resp = TestClient(app).get("/api/improvement", params=params)
    assert resp.status_code == 200, resp.text
    return resp.json()


def habits(**params):
    """{hero_id: {list name: [(report, metric key), ...]}} for the digest's groups."""
    return {g["hero_id"]: {name: [(e["report"], e["key"]) for e in g[name]] for name in LISTS}
            for g in digest(**params)["habits"]}


def only(name, *entries):
    """A group with these entries in one list and nothing in the other two."""
    return {key: list(entries) if key == name else [] for key in LISTS}


# ── Scenario 45: a confirmed habit weakness ──────────────────────────────────

def test_confirmed_weakness_carries_its_own_screens_numbers(world):
    world.field(HAZE, assists=5, lane_denies=5)
    world.mine(HAZE, assists=LOW, lane_denies=LOW)

    [group] = digest()["habits"]
    assert (group["hero_id"], group["hero_name"], group["provisional"]) == (HAZE, "Haze", False)
    assert {(e["report"], e["key"]) for e in group["confirmed_weaknesses"]} == {
        ("performance", "assists"), ("laning", "denies")}
    assert group["confirmed_strengths"] == group["watch_list"] == []

    client = TestClient(app)
    rows = {"performance": client.get("/api/performance").json()["rows"],
            "laning": client.get("/api/laning").json()}
    for entry in group["confirmed_weaknesses"]:
        hero_row = next(r for r in rows[entry["report"]] if r["hero_id"] == HAZE)
        metric = next(m for m in hero_row["metrics"] if m["key"] == entry["key"])
        assert {k: entry[k] for k in metric} == metric
        assert entry["kind"] == "habit" and entry["hero_name"] == "Haze"
        assert entry["verdict"] == VERDICT_CLEAR_WEAKNESS
        assert (entry["games"], entry["mean"]) == (6, 1.5)
        assert (entry["baseline_mean"], entry["baseline_games"]) == (5, BASELINE_FLOOR)
        assert entry["ci_low"] < 1.5 < entry["ci_high"] < 5


# ── Scenario 46: lower is better ─────────────────────────────────────────────

def test_few_deaths_are_a_strength(world):
    world.field(HAZE, deaths=5)
    world.mine(HAZE, deaths=LOW)
    assert habits() == {HAZE: only("confirmed_strengths", ("performance", "deaths"))}
    assert digest()["habits"][0]["confirmed_strengths"][0]["verdict"] == VERDICT_CLEAR_STRENGTH


def test_many_deaths_are_a_weakness(world):
    world.field(HAZE, deaths=5)
    world.mine(HAZE, deaths=HIGH)
    assert habits() == {HAZE: only("confirmed_weaknesses", ("performance", "deaths"))}


# ── Scenario 47: thin samples land in the watch list or nowhere ──────────────

def test_a_leaning_habit_is_only_in_the_watch_list(world):
    world.field(HAZE, assists=5)
    world.mine(HAZE, assists=LEANING_LOW)
    assert habits() == {HAZE: only("watch_list", ("performance", "assists"))}
    [entry] = digest()["habits"][0]["watch_list"]
    assert entry["verdict"] == VERDICT_LEANING_WEAKNESS
    assert entry["priority"] <= 0


def test_below_the_verdict_floor_is_nowhere(world):
    world.field(HAZE, assists=5)
    world.mine(HAZE, assists=LOW[:VERDICT_FLOOR - 1])
    assert habits(min_games=1) == {}


def test_below_min_games_is_nowhere(world):
    world.field(HAZE, assists=5)
    world.mine(HAZE, assists=LOW)
    assert HAZE in habits(min_games=len(LOW))
    assert habits(min_games=len(LOW) + 1) == {}


def test_a_thin_baseline_is_nowhere(world):
    world.field(HAZE, games=BASELINE_FLOOR - 1, assists=5)
    world.mine(HAZE, assists=LOW)
    assert habits() == {}
    world.field(HAZE, games=1, assists=5)
    assert HAZE in habits()


# ── Scenario 48: hero scoping ────────────────────────────────────────────────

def test_hero_id_returns_only_that_heros_group(world):
    for hero in (HAZE, IVY):
        world.field(hero, assists=5, deaths=5)
    world.mine(HAZE, assists=LOW)
    world.mine(IVY, deaths=LOW)
    haze = only("confirmed_weaknesses", ("performance", "assists"))
    ivy = only("confirmed_strengths", ("performance", "deaths"))

    assert habits(hero_id=HAZE) == {HAZE: haze}
    assert habits(hero_id=IVY) == {IVY: ivy}
    assert habits(hero_id=ENEMY_HERO) == {}
    # Unscoped: both, and no group for the pooled "overall" row (hero_id null).
    assert habits() == {HAZE: haze, IVY: ivy}


def test_each_hero_is_judged_against_its_own_field(world):
    # The same play is weak on Haze and strong on Ivy, whose field assists less.
    world.field(HAZE, assists=9)
    world.field(IVY, assists=0)
    for hero in (HAZE, IVY):
        world.mine(hero, assists=[4, 5, 4, 5, 4, 5])
    assert habits() == {HAZE: only("confirmed_weaknesses", ("performance", "assists")),
                        IVY: only("confirmed_strengths", ("performance", "assists"))}


# ── Scenario 49: order, and the other two kinds left alone ───────────────────

def test_entries_are_ordered_by_priority_with_nulls_last(world):
    world.field(HAZE, kills=5, assists=5, player_damage=9000)
    # Player damage has by far the largest raw gap but the smallest one relative
    # to its own spread. Kills never vary, so they have no spread to divide by.
    world.mine(HAZE, kills=[1] * 6, assists=LOW,
               player_damage=[2000, 8000, 3000, 7000, 4000, 6000])
    weak = digest()["habits"][0]["confirmed_weaknesses"]
    assert [e["key"] for e in weak] == ["assists", "player_damage", "kills"]
    assert weak[0]["priority"] > weak[1]["priority"] > 0
    assert weak[2]["priority"] is None


def test_heroes_with_a_confirmed_weakness_come_first(world):
    # Alphabetical order would put Haze first; it has only a strength.
    for hero in (HAZE, IVY):
        world.field(hero, assists=5)
    world.mine(HAZE, assists=HIGH)
    world.mine(IVY, assists=LOW)
    assert list(habits()) == [IVY, HAZE]


def test_matchups_and_items_are_untouched_by_habits(world):
    world.field(HAZE, assists=5)
    world.conn.execute("INSERT INTO items(item_id, name, fetched_at) VALUES (?, 'Item', ?)",
                       (ITEM, WHEN))
    for assists in LOW * 2:
        mid = world.match(HAZE, assists=assists)
        world.conn.execute("INSERT INTO match_item_purchases(match_id, player_slot, account_id,"
                           " item_id, purchase_time_s) VALUES (?, 1, ?, ?, 600)", (mid, ME, ITEM))
    world.conn.execute("INSERT INTO baseline_snapshots(snapshot_id, fetched_at) VALUES (1, ?)",
                       (WHEN,))
    world.conn.execute("INSERT INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id,"
                       " era_id, wins, matches, fetched_at) VALUES (1, ?, ?, 0, 250, 500, ?)",
                       (HAZE, ENEMY_HERO, WHEN))
    world.conn.execute("INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id,"
                       " era_id, badge_min, badge_max, wins, matches, avg_purchase_s, fetched_at)"
                       " VALUES (1, ?, ?, 0, 0, 116, 300, 500, 500, ?)", (HAZE, ITEM, WHEN))
    world.conn.commit()

    scope = make_scope()
    [matchup], [item] = service.matchups(world.conn, scope), service.items(world.conn, scope, HAZE)
    body = service.improvement(world.conn, scope)
    assert body["habits"]
    # The item's baseline is higher, so its gap is larger and it comes first.
    assert body["confirmed_weaknesses"] == [
        {**item, "kind": "item", "subject": "Item", "hero_id": HAZE},
        {**matchup, "kind": "matchup", "subject": "Lash"}]
    assert body["confirmed_strengths"] == body["watch_list"] == []


# ── The rest of the scope still applies ──────────────────────────────────────

def test_unanalyzed_matches_flag_only_the_groups_that_use_them(world):
    for hero in (HAZE, IVY):
        world.field(hero, assists=5, lane_denies=5)
    world.mine(HAZE, assists=LOW)
    world.mine(IVY, lane_denies=LOW)
    for match_id, hero in ((1, HAZE), (2, IVY)):
        world.conn.execute(
            "INSERT INTO account_match_summaries(account_id, match_id, hero_id, start_time,"
            " game_mode, won, duration_s, fetched_at) VALUES (?, ?, ?, ?, '1', 0, 600, ?)",
            (ME, match_id, hero, WHEN, WHEN))
    world.conn.commit()
    # Ivy's only habit comes from Laning, which never reads summaries.
    assert {g["hero_id"]: g["provisional"] for g in digest()["habits"]} == {HAZE: True, IVY: False}


def test_no_bracket_above_means_no_habits(world):
    world.field(HAZE, assists=5)
    world.mine(HAZE, assists=LOW)
    assert habits(compare_to="bracket-above") == {}
