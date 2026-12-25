"""The short summary that leads the improvement digest (presentation-spec acceptance
scenarios 50-54; the rendered half is in Improvement.test.tsx).

Built on test_habits' small world. Haze is the hero that loses and Ivy the one that
wins, so each test can add weaknesses and strengths of any kind side by side.
"""
import pytest

from stats import BASELINE_FLOOR, VERDICT_CLEAR_WEAKNESS, VERDICT_LEANING_WEAKNESS
from tests.test_habits import (
    ENEMY_HERO,
    FIELD,
    HAZE,
    HIGH,
    IVY,
    LEANING_LOW,
    LISTS,
    LOW,
    ME,
    WHEN,
    digest,
    world,  # noqa: F401  (the fixture)
)

LEANING_HIGH = [10 - x for x in LEANING_LOW]   # the mirror image around the field's 5
NOTHING = {"entries": [], "confirmed": 0, "leaning": 0}
FIELD_NET_WORTH = 4000


def summary(**params):
    return digest(**params)["summary"]


def name_of(entry):
    """A short identity: ("habit", "Haze", "deaths"), ("item", "Ivy", "Item 100"), ..."""
    return (entry["kind"], entry.get("hero_name"), entry.get("key") or entry["subject"])


def names(side):
    return [name_of(e) for e in side["entries"]]


def buy_in_every_match(world, hero, items):
    """My `hero` games all include each item; {item_id: baseline win rate}."""
    mine = world.conn.execute(
        "SELECT match_id FROM match_players WHERE account_id = ? AND hero_id = ?",
        (ME, hero)).fetchall()
    snapshot(world)
    for item_id, rate in items.items():
        world.conn.execute("INSERT OR IGNORE INTO items(item_id, name, fetched_at)"
                           " VALUES (?, ?, ?)", (item_id, f"Item {item_id}", WHEN))
        world.conn.execute(
            "INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id,"
            " badge_min, badge_max, wins, matches, avg_purchase_s, fetched_at)"
            " VALUES (1, ?, ?, 0, 0, 116, ?, 1000, 500, ?)",
            (hero, item_id, round(rate * 1000), WHEN))
        for row in mine:
            world.conn.execute(
                "INSERT INTO match_item_purchases(match_id, player_slot, account_id, item_id,"
                " purchase_time_s) VALUES (?, 1, ?, ?, 600)", (row["match_id"], ME, item_id))
    world.conn.commit()


def matchup_baseline(world, hero, rate):
    snapshot(world)
    world.conn.execute(
        "INSERT INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id, era_id, wins,"
        " matches, fetched_at) VALUES (1, ?, ?, 0, ?, 1000, ?)",
        (hero, ENEMY_HERO, round(rate * 1000), WHEN))
    world.conn.commit()


def snapshot(world):
    world.conn.execute("INSERT OR IGNORE INTO baseline_snapshots(snapshot_id, fetched_at)"
                       " VALUES (1, ?)", (WHEN,))


def lane_games(world, games, *, won, net_worth, full_game=None):
    """Haze games of mine with a lane-end net worth, and a full-game one if given."""
    for _ in range(games):
        lane_end(world, world.match(HAZE, won=won, net_worth=full_game), net_worth)


def lane_field(world, full_game=None):
    for _ in range(BASELINE_FLOOR):
        lane_end(world, world.match(HAZE, account=FIELD, net_worth=full_game), FIELD_NET_WORTH)


def lane_end(world, match_id, net_worth):
    world.conn.execute("INSERT INTO laning_stats(match_id, player_slot, net_worth, sampled_at_s)"
                       " VALUES (?, 1, ?, 540)", (match_id, net_worth))
    world.conn.commit()


# ── Scenario 50: capped, with the full lists intact ──────────────────────────

def test_many_confirmed_entries_are_capped_and_the_lists_stay_complete(world):
    for hero in (HAZE, IVY):
        world.field(hero, kills=5, assists=5, denies=5)
    world.mine(HAZE, kills=LOW, assists=LOW, denies=LOW)
    world.mine(IVY, kills=HIGH, assists=HIGH, denies=HIGH, won=[1] * 6)
    buy_in_every_match(world, HAZE, {100: 0.6, 101: 0.7})
    buy_in_every_match(world, IVY, {200: 0.3, 201: 0.4})

    body = digest()
    work_on, strengths = body["summary"]["work_on"], body["summary"]["strengths"]
    assert [e["verdict"] for e in work_on["entries"]] == ["clear_weakness"] * 3
    assert [e["verdict"] for e in strengths["entries"]] == ["clear_strength"] * 2
    assert (work_on["confirmed"], strengths["confirmed"]) == (5, 5)
    assert (work_on["leaning"], strengths["leaning"]) == (0, 0)

    assert [e["item_id"] for e in body["confirmed_weaknesses"]] == [101, 100]
    assert [e["item_id"] for e in body["confirmed_strengths"]] == [200, 201]
    groups = {g["hero_id"]: {name: {e["key"] for e in g[name]} for name in LISTS}
              for g in body["habits"]}
    every_metric = {"kills", "assists", "denies"}
    assert groups[HAZE]["confirmed_weaknesses"] == every_metric
    assert groups[IVY]["confirmed_strengths"] == every_metric


def test_a_summary_entry_is_the_digest_entry_plus_its_extras(world):
    world.field(HAZE, assists=5)
    world.mine(HAZE, assists=LOW)
    buy_in_every_match(world, HAZE, {100: 0.7})
    body = digest()
    [habit, item] = body["summary"]["work_on"]["entries"]
    assert habit == {**body["habits"][0]["confirmed_weaknesses"][0],
                     "provisional": False, "association": None}
    assert item == {**body["confirmed_weaknesses"][0], "hero_name": "Haze", "association": None}


# ── Scenario 51: the order ───────────────────────────────────────────────────

def lose_with_two_habits_and_two_items(world):
    world.field(HAZE, assists=5, kills=5)
    world.mine(HAZE, assists=LOW, kills=[1, 4, 1, 4, 1, 4])   # assists rank higher
    buy_in_every_match(world, HAZE, {100: 0.6, 101: 0.7})     # 101 has the larger gap


def test_each_kind_gives_its_best_entry_in_turn(world):
    lose_with_two_habits_and_two_items(world)
    matchup_baseline(world, HAZE, 0.6)
    assert names(summary()["work_on"]) == [
        ("habit", "Haze", "assists"), ("matchup", None, "Lash"), ("item", "Haze", "Item 101")]


def test_a_kind_with_nothing_to_say_gives_up_its_turn(world):
    lose_with_two_habits_and_two_items(world)
    assert names(summary()["work_on"]) == [
        ("habit", "Haze", "assists"), ("item", "Haze", "Item 101"), ("habit", "Haze", "kills")]


def test_confirmed_entries_come_before_leaning_ones(world):
    world.field(HAZE, assists=5)
    world.mine(HAZE, assists=LEANING_LOW)
    buy_in_every_match(world, HAZE, {100: 0.6, 101: 0.7})
    side = summary()["work_on"]
    # Habits take the first turn, but only within the confirmed tier.
    assert names(side) == [("item", "Haze", "Item 101"), ("item", "Haze", "Item 100"),
                           ("habit", "Haze", "assists")]
    assert (side["confirmed"], side["leaning"]) == (2, 1)


def test_a_leaning_entry_only_joins_its_own_side(world):
    world.field(HAZE, kills=5, assists=5)
    world.mine(HAZE, kills=LEANING_LOW, assists=LEANING_HIGH)
    body = digest()
    assert {e["key"] for e in body["habits"][0]["watch_list"]} == {"kills", "assists"}
    assert names(body["summary"]["work_on"]) == [("habit", "Haze", "kills")]
    assert names(body["summary"]["strengths"]) == [("habit", "Haze", "assists")]


def test_one_stat_on_one_hero_takes_one_place(world):
    for hero in (HAZE, IVY):
        world.field(hero, denies=5, lane_denies=5)
        world.mine(hero, denies=LOW, lane_denies=LOW)
    side = summary()["work_on"]
    assert sorted(names(side)) == [("habit", "Haze", "denies"), ("habit", "Ivy", "denies")]
    assert side["confirmed"] == 4   # the counts still cover every entry


def test_a_stat_named_differently_at_lane_end_still_counts_as_one(world):
    lane_field(world, full_game=20_000)
    lane_games(world, 4, won=0, net_worth=2000, full_game=10_000)
    lane_games(world, 4, won=0, net_worth=2200, full_game=11_000)
    side = summary()["work_on"]
    assert side["confirmed"] == 2   # net_worth at lane end, net_worth_per_min
    assert len(side["entries"]) == 1


# ── Scenarios 52 and 53: one side, or both, with nothing to confirm ──────────

def test_a_player_with_only_strengths(world):
    world.field(IVY, assists=5)
    world.mine(IVY, assists=HIGH)
    body = summary()
    assert body["work_on"] == NOTHING
    assert names(body["strengths"]) == [("habit", "Ivy", "assists")]


def test_nothing_confirmed_still_shows_and_counts_what_is_leaning(world):
    world.field(HAZE, assists=5)
    world.mine(HAZE, assists=LEANING_LOW)
    body = summary()
    [entry] = body["work_on"]["entries"]
    assert entry["verdict"] == VERDICT_LEANING_WEAKNESS
    assert (body["work_on"]["confirmed"], body["work_on"]["leaning"]) == (0, 1)
    assert body["strengths"] == NOTHING


@pytest.mark.parametrize("params", [{}, {"compare_to": "bracket-above"}])
def test_nothing_to_call_is_an_empty_summary(world, params):
    world.field(HAZE, assists=5)
    world.mine(HAZE, assists=LOW if params else [5, 4, 6, 5, 4, 6])
    assert summary(**params) == {"work_on": NOTHING, "strengths": NOTHING}


def test_no_account_is_an_empty_summary(world):
    world.conn.execute("DELETE FROM user_accounts")
    world.conn.execute("DELETE FROM tracked_accounts")
    world.conn.commit()
    assert summary() == {"work_on": NOTHING, "strengths": NOTHING}


# ── Scenario 54: citing "what wins your games" ───────────────────────────────

def lane_entry(body):
    return next(e for e in body["summary"]["work_on"]["entries"] if e["kind"] == "habit")


def test_a_lane_habit_cites_its_win_condition(world):
    lane_field(world)
    lane_games(world, 6, won=1, net_worth=4100)
    lane_games(world, 24, won=0, net_worth=3000)
    body = digest()
    entry = lane_entry(body)
    assert (entry["report"], entry["key"]) == ("laning", "net_worth")
    assert entry["verdict"] == VERDICT_CLEAR_WEAKNESS
    [condition] = [c for c in body["win_conditions"] if c["key"] == "won_lane"]
    assert condition["gap"] > 0
    assert entry["association"] == condition


def test_a_condition_that_goes_with_losing_is_not_cited(world):
    lane_field(world)
    lane_games(world, 6, won=0, net_worth=4100)
    lane_games(world, 24, won=1, net_worth=3000)
    body = digest()
    assert [c["gap"] < 0 for c in body["win_conditions"] if c["key"] == "won_lane"] == [True]
    assert lane_entry(body)["key"] == "net_worth"
    assert lane_entry(body)["association"] is None


# ── The provisional flag follows the entry's own source ──────────────────────

def test_only_performance_habits_are_provisional(world):
    world.field(HAZE, assists=5, lane_denies=5)
    world.mine(HAZE, assists=LOW, lane_denies=LOW)
    world.conn.execute(
        "INSERT INTO account_match_summaries(account_id, match_id, hero_id, start_time,"
        " game_mode, won, duration_s, fetched_at) VALUES (?, 1, ?, ?, '1', 0, 600, ?)",
        (ME, HAZE, WHEN, WHEN))
    world.conn.commit()
    flags = {e["report"]: e["provisional"] for e in summary()["work_on"]["entries"]}
    assert flags == {"performance": True, "laning": False}
