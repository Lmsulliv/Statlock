"""Tests: hero match totals, the denominator of an item's buy rate
(ingestion-spec scenarios 23-25; data-model "Buy rate: the denominator")."""
from datetime import datetime, timezone

import pytest

from api import queries
from api.scope import make_scope
from ingest.maintenance import (
    BASELINE_RETRY_BASE_S, DAY_S, DECADE_BRACKETS, refresh_baselines, retry_failed_baselines,
)
from stats import BASELINE_FLOOR
from stats.items import (
    RANK_FEW_PURCHASES, RANK_RANKED, RANK_TOO_FEW_GAMES, buy_rate, coverage_share, rank_status,
)
from tests.fakes import FakeClient, ManualNow, ok
from tracker.db import connect
from tracker.migrate import _STEPS, migrate

NOW = datetime(2026, 6, 11, 12, 0, 0, tzinfo=timezone.utc)
HERO, OTHER_HERO, ITEM, OTHER_ITEM = 1, 2, 7, 8


def badge_row(hero, badge, wins, matches):
    return {"hero_id": hero, "bucket": badge, "wins": wins, "matches": matches}


def client_with(hero_response) -> FakeClient:
    client = FakeClient()
    client.add("hero-counter-stats", ok([]))
    client.add("item-stats", ok([]))
    client.add("hero-stats", hero_response)
    return client


@pytest.fixture
def one_era(db):
    db.execute("DELETE FROM patch_eras")
    db.execute("INSERT INTO patch_eras(label, started_at)"
               " VALUES ('jun', '2026-06-01T00:00:00+00:00')")
    db.commit()
    return db.execute("SELECT era_id FROM patch_eras").fetchone()["era_id"]


def totals(db, era_id):
    return {(r["hero_id"], r["badge_min"], r["badge_max"]): (r["wins"], r["matches"])
            for r in db.execute("SELECT * FROM baseline_hero_totals WHERE era_id = ?", (era_id,))}


# ── Scenario 23: fetch, sum into brackets, retry ─────────────────────────────

def test_badge_rows_are_summed_into_decade_brackets(db, one_era):
    client = client_with(ok([
        badge_row(HERO, 51, 5, 10), badge_row(HERO, 56, 7, 20), badge_row(HERO, 61, 1, 3),
        badge_row(OTHER_HERO, 116, 2, 4),
    ]))
    refresh_baselines(db, client, now=ManualNow(NOW))

    assert totals(db, one_era) == {(HERO, 50, 59): (12, 30), (HERO, 60, 69): (1, 3),
                                   (OTHER_HERO, 110, 116): (2, 4)}


def test_one_call_per_span_with_explicit_dates(db, one_era):
    client = client_with(ok([]))
    refresh_baselines(db, client, now=ManualNow(NOW))
    calls = client.calls_matching("hero-stats")
    assert len(calls) == 2                                 # the era and all-time
    for url in calls:
        assert "bucket=avg_badge" in url and "game_mode=normal" in url
        assert "min_unix_timestamp=" in url and "max_unix_timestamp=" in url
        assert "average_badge=" not in url                 # a filter would drop matches


def test_failed_call_keeps_old_totals_and_is_retried_alone(db, one_era):
    now = ManualNow(NOW)
    refresh_baselines(db, client_with(ok([badge_row(HERO, 51, 5, 10)])), now=now)
    now.advance(DAY_S)
    refresh_baselines(db, client_with((504, {}, "")), now=now)

    assert totals(db, one_era) == {(HERO, 50, 59): (5, 10)}
    [failure] = db.execute("SELECT * FROM baseline_fetch_failures").fetchall()
    assert (failure["era_id"], failure["endpoint"], failure["badge_min"]) == \
        (one_era, "hero-stats", 0)

    now.advance(BASELINE_RETRY_BASE_S)
    client = client_with(ok([badge_row(HERO, 61, 6, 12)]))
    assert retry_failed_baselines(db, client, now=now) == 1
    assert len(client.calls) == 1 and "hero-stats" in client.calls[0]
    # The call covers every bracket, so its success replaces every bracket.
    assert totals(db, one_era) == {(HERO, 60, 69): (6, 12)}
    assert db.execute("SELECT COUNT(*) FROM baseline_fetch_failures").fetchone()[0] == 0


# ── Scenario 24: the same brackets on both sides ─────────────────────────────

@pytest.fixture
def seed(db):
    db.execute("INSERT INTO baseline_snapshots(snapshot_id, fetched_at) VALUES (1, 't')")

    def add(badge_min, *, games=None, buyers=None, item=ITEM, hero=HERO, era=0):
        badge_max = dict(DECADE_BRACKETS)[badge_min]
        if games is not None:
            db.execute("INSERT INTO baseline_hero_totals VALUES (1, ?, ?, ?, ?, 0, ?, 't')",
                       (hero, era, badge_min, badge_max, games))
        if buyers is not None:
            db.execute(
                "INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id, era_id,"
                " badge_min, badge_max, wins, matches, fetched_at)"
                " VALUES (1, ?, ?, ?, ?, ?, 0, ?, 't')",
                (hero, item, era, badge_min, badge_max, buyers))
        db.commit()
    return add


def buy_counts(db, item=ITEM, **scope):
    return queries.baseline_buy_counts(db, make_scope(**scope), 1, item)


def test_bracket_without_item_rows_is_left_out_of_the_denominator(db, seed):
    seed(50, games=1000, buyers=400)
    seed(60, games=9000)                       # its item call failed

    result = buy_counts(db)

    assert result["heroes"] == {HERO: {"buyers": 400, "games": 1000}}   # not 10,000
    assert result["used"] == [(0, 50, 59)]
    assert result["skipped"] == [(0, 60, 69)]


def test_bracket_without_hero_totals_is_left_out_of_the_numerator(db, seed):
    seed(50, games=1000, buyers=400)
    seed(60, buyers=300)

    result = buy_counts(db)

    assert result["heroes"] == {HERO: {"buyers": 400, "games": 1000}}
    assert result["skipped"] == [(0, 60, 69)]


def test_bracket_whose_item_call_worked_counts_even_without_this_item(db, seed):
    """The item call succeeded (it has other items), so the bracket's games count."""
    seed(50, games=1000, buyers=400)
    seed(60, games=500, buyers=90, item=OTHER_ITEM)
    result = buy_counts(db)
    assert result["heroes"] == {HERO: {"buyers": 400, "games": 1500}}
    assert result["skipped"] == []


def test_hero_with_no_row_for_the_item_has_unknown_buyers_not_zero(db, seed):
    seed(50, games=1000, buyers=400)
    seed(50, games=800, hero=OTHER_HERO)
    assert buy_counts(db)["heroes"][OTHER_HERO] == {"buyers": None, "games": 800}


def test_scope_limits_eras_and_brackets_on_both_sides(db, seed):
    seed(50, games=1000, buyers=400, era=1)
    seed(60, games=100, buyers=10, era=1)
    seed(50, games=50, buyers=5, era=2)
    seed(50, games=7777, buyers=777)           # all-time rows never mix into an era scope

    assert buy_counts(db, era_ids="1,2")["heroes"] == {HERO: {"buyers": 415, "games": 1150}}
    narrow = buy_counts(db, era_ids="1,2", badge_min=50, badge_max=59)
    assert narrow["heroes"] == {HERO: {"buyers": 405, "games": 1050}}
    assert narrow["used"] == [(1, 50, 59), (2, 50, 59)]


def test_nothing_usable_returns_no_heroes(db, seed):
    seed(50, games=1000)
    assert buy_counts(db) == {"heroes": {}, "used": [], "skipped": [(0, 50, 59)]}


def test_buy_rate():
    assert buy_rate(400, 1000) == 0.4
    assert buy_rate(0, 10) == 0.0
    assert buy_rate(None, 1000) is None        # under the API's floor: unknown, not zero
    assert buy_rate(5, 0) is None
    assert buy_rate(1001, 1000) == 1.0         # sides fetched on different days


def test_rank_status():
    """presentation-spec scenario 71."""
    assert rank_status(20, BASELINE_FLOOR) == RANK_RANKED
    assert rank_status(20, BASELINE_FLOOR - 1) == RANK_TOO_FEW_GAMES
    assert rank_status(None, BASELINE_FLOOR) == RANK_FEW_PURCHASES
    assert rank_status(None, 1) == RANK_TOO_FEW_GAMES      # the game count explains more
    assert rank_status(0, BASELINE_FLOOR) == RANK_RANKED   # a known zero is a real 0%


def test_coverage_share():
    assert coverage_share(25, 100) == 0.25
    assert coverage_share(0, 100) == 0.0
    assert coverage_share(0, 0) is None


# ── Scenario 25: migration ───────────────────────────────────────────────────

def test_v26_queues_hero_totals_for_already_refreshed_eras(tmp_path):
    conn = connect(tmp_path / "v25.db")
    for sql_file in _STEPS[:25]:
        conn.executescript(sql_file.read_text(encoding="utf-8"))
    conn.execute("PRAGMA user_version = 25")
    era = conn.execute("SELECT MIN(era_id) AS e FROM patch_eras").fetchone()["e"]
    conn.execute("INSERT INTO baseline_snapshots(snapshot_id, fetched_at) VALUES (1, 't')")
    conn.executemany("INSERT INTO baseline_refresh_state VALUES (?, 't')", [(era,), (0,)])
    conn.execute("INSERT INTO items(item_id, name, fetched_at) VALUES (7, 'Boots', 't')")
    conn.commit()

    migrate(conn)

    assert [(f["era_id"], f["endpoint"], f["badge_min"], f["same_lane"]) for f in conn.execute(
        "SELECT * FROM baseline_fetch_failures ORDER BY era_id")
            ] == [(0, "hero-stats", 0, 0), (era, "hero-stats", 0, 0)]
    client = client_with(ok([badge_row(HERO, 51, 5, 10)]))
    assert retry_failed_baselines(conn, client, now=ManualNow(NOW)) == 2
    assert all("hero-stats" in url for url in client.calls)
    assert set(totals(conn, era)) == set(totals(conn, 0)) == {(HERO, 50, 59)}
    # Existing items survive, with the new columns unknown until the next refresh.
    row = conn.execute("SELECT * FROM items WHERE item_id = 7").fetchone()
    assert (row["name"], row["cost"], row["is_disabled"]) == ("Boots", None, None)
    conn.close()
