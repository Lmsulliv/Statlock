"""Slice 0.5 acceptance scenarios: a baseline that is itself a small sample.

Presentation-spec scenarios 28, 29 and 31. The pure floor rule is covered in
test_stats.py / test_stats_continuous.py; these tests prove the assembly layer
passes each population baseline's size into the verdict and reports the distinct
`verdict_reason`, while self-baselined screens are left alone.

Each fixture pairs the SAME large personal sample with two baselines: one at
BASELINE_FLOOR - 1 games (thin) and one at exactly BASELINE_FLOOR (healthy), so
the only thing that differs between the two rows is the baseline's size.
"""
import pytest

from api import service
from api.scope import make_scope
from stats import (
    BASELINE_FLOOR,
    VERDICT_CLEAR_STRENGTH,
    VERDICT_CLEAR_WEAKNESS,
    VERDICT_NOT_ENOUGH_DATA,
    VERDICT_REASON_THIN_BASELINE,
)
from tracker.db import connect
from tracker.migrate import migrate

ME = 1
WHEN = "2026-06-15T12:00:00+00:00"
DUR = 600          # 10 minutes, so net worth / min == net worth / 10
BADGE = 50
SNAPSHOT = 1


def _new_db(tmp_path, monkeypatch, name):
    path = tmp_path / name
    conn = connect(path)
    migrate(conn)
    conn.execute("INSERT INTO tracked_accounts(account_id, is_self, added_at)"
                 " VALUES (?, 1, ?)", (ME, WHEN))
    conn.execute("INSERT INTO user_accounts(user_id, account_id, is_self, added_at)"
                 " VALUES (1, ?, 1, ?)", (ME, WHEN))
    monkeypatch.setenv("DEADLOCK_DB", str(path))
    return conn


def _add_match(conn, match_id, players):
    """players: (slot, account_id, hero_id, team, won, net_worth)."""
    conn.execute(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode,"
        " winning_team, era_id, average_badge_team0, average_badge_team1,"
        " raw_json, ingested_at) VALUES (?, ?, ?, '1', 0, NULL, ?, ?, '{}', ?)",
        (match_id, WHEN, DUR, BADGE, BADGE, WHEN),
    )
    for slot, account, hero, team, won, net_worth in players:
        conn.execute(
            "INSERT INTO match_players(match_id, player_slot, account_id, hero_id,"
            " team, net_worth, won) VALUES (?, ?, ?, ?, ?, ?, ?)",
            (match_id, slot, account, hero, team, net_worth, won),
        )


# ── Scenario 28: matchups (snapshot win-rate baseline) ───────────────────────

MY_HERO = 7
ENEMY_THIN = 20       # baseline of BASELINE_FLOOR - 1 matches
ENEMY_HEALTHY = 21    # baseline of exactly BASELINE_FLOOR matches
PERSONAL_GAMES, PERSONAL_WINS = 200, 150   # a clear strength vs a ~0.5 baseline


@pytest.fixture
def matchup_db(tmp_path, monkeypatch):
    conn = _new_db(tmp_path, monkeypatch, "matchups.db")
    for hid, name in ((MY_HERO, "Wraith"), (ENEMY_THIN, "Haze"), (ENEMY_HEALTHY, "Lash")):
        conn.execute("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, ?, ?)",
                     (hid, name, WHEN))
    match_id = 1
    for enemy in (ENEMY_THIN, ENEMY_HEALTHY):
        for i in range(PERSONAL_GAMES):
            won = 1 if i < PERSONAL_WINS else 0
            _add_match(conn, match_id, [(1, ME, MY_HERO, 0, won, None),
                                        (2, 99, enemy, 1, 1 - won, None)])
            match_id += 1

    conn.execute("INSERT INTO baseline_snapshots(snapshot_id, fetched_at, notes)"
                 " VALUES (?, ?, 'test')", (SNAPSHOT, WHEN))
    for enemy, matches in ((ENEMY_THIN, BASELINE_FLOOR - 1), (ENEMY_HEALTHY, BASELINE_FLOOR)):
        conn.execute(
            "INSERT INTO baseline_hero_matchups(snapshot_id, hero_id, enemy_hero_id,"
            " era_id, badge_min, badge_max, wins, matches, fetched_at)"
            " VALUES (?, ?, ?, 0, 0, 116, ?, ?, ?)",
            (SNAPSHOT, MY_HERO, enemy, matches // 2, matches, WHEN),
        )
    conn.commit()
    return conn


def _matchup(conn, enemy):
    rows = service.matchups(conn, make_scope(min_games=1))
    return next(r for r in rows if r["enemy_hero_id"] == enemy)


def test_large_sample_vs_healthy_matchup_baseline_keeps_its_verdict(matchup_db):
    row = _matchup(matchup_db, ENEMY_HEALTHY)
    assert row["games"] == PERSONAL_GAMES and row["global_matches"] == BASELINE_FLOOR
    assert row["verdict"] == VERDICT_CLEAR_STRENGTH
    assert row["verdict_reason"] is None


def test_large_sample_vs_thin_matchup_baseline_earns_no_verdict(matchup_db):
    row = _matchup(matchup_db, ENEMY_THIN)
    assert row["games"] == PERSONAL_GAMES and row["wins"] == PERSONAL_WINS
    assert row["verdict"] == VERDICT_NOT_ENOUGH_DATA
    assert row["verdict_reason"] == VERDICT_REASON_THIN_BASELINE
    # The baseline itself stays visible: only the verdict is withheld.
    assert row["global_matches"] == BASELINE_FLOOR - 1
    assert row["global_rate"] is not None and row["delta"] is not None


# ── Scenario 29: Performance (live continuous baseline) ──────────────────────

HERO_THIN = 30        # population of BASELINE_FLOOR - 1 player-games
HERO_HEALTHY = 31     # population of exactly BASELINE_FLOOR player-games
OWNER_NW = [3000, 3100, 2900] * 10     # 30 games, /10 -> mean 300
POP_NW = [2000, 2100, 1900]            # /10 -> mean 200


@pytest.fixture
def perf_db(tmp_path, monkeypatch):
    conn = _new_db(tmp_path, monkeypatch, "perf.db")
    for hid, name in ((HERO_THIN, "Vindicta"), (HERO_HEALTHY, "Paradox")):
        conn.execute("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, ?, ?)",
                     (hid, name, WHEN))
    match_id = 1
    for hero, won in ((HERO_THIN, 1), (HERO_HEALTHY, 0)):
        for nw in OWNER_NW:
            _add_match(conn, match_id, [(1, ME, hero, 0, won, nw)])
            match_id += 1
    # Population-only matches (no owner row), so the personal sample is untouched.
    pop_account = 1000
    for hero, n in ((HERO_THIN, BASELINE_FLOOR - 1), (HERO_HEALTHY, BASELINE_FLOOR)):
        for i in range(n):
            _add_match(conn, match_id, [(1, pop_account, hero, 0, 1, POP_NW[i % 3])])
            match_id += 1
            pop_account += 1
    conn.commit()
    return conn


def _net_worth(conn, hero_id):
    rows = service.performance(conn, make_scope())["rows"]
    row = next(r for r in rows if r["hero_id"] == hero_id)
    return {m["key"]: m for m in row["metrics"]}["net_worth_per_min"]


def test_large_sample_vs_healthy_population_keeps_its_verdict(perf_db):
    nw = _net_worth(perf_db, HERO_HEALTHY)
    assert nw["games"] == len(OWNER_NW)
    assert nw["baseline_games"] == BASELINE_FLOOR
    assert nw["verdict"] == VERDICT_CLEAR_STRENGTH
    assert nw["verdict_reason"] is None


def test_large_sample_vs_thin_population_earns_no_verdict(perf_db):
    nw = _net_worth(perf_db, HERO_THIN)
    assert nw["games"] == len(OWNER_NW) and nw["mean"] == 300.0
    assert nw["verdict"] == VERDICT_NOT_ENOUGH_DATA
    assert nw["verdict_reason"] == VERDICT_REASON_THIN_BASELINE
    # Baseline mean and its size still reported.
    assert nw["baseline_games"] == BASELINE_FLOOR - 1
    assert nw["baseline_mean"] is not None and nw["delta"] is not None


def test_empty_population_is_no_baseline_not_a_thin_one(perf_db):
    # A metric no population player has (healing is NULL everywhere here) has no
    # baseline at all: no verdict, but no thin-baseline reason either.
    rows = service.performance(perf_db, make_scope())["rows"]
    overall = next(r for r in rows if r["scope"] == "overall")
    healing = {m["key"]: m for m in overall["metrics"]}["healing"]
    assert healing["verdict"] == VERDICT_NOT_ENOUGH_DATA
    assert healing["verdict_reason"] is None


# ── Scenario 31: self-baselined screens are unaffected ───────────────────────

HERO_WINS, HERO_LOSSES = 40, 41
# The owner's WHOLE record must sit below BASELINE_FLOOR for this to prove
# anything, so it is sized from the floor: all wins on one hero, all losses on
# the other, for an overall record of 2 * SELF_GAMES < BASELINE_FLOOR.
SELF_GAMES = (BASELINE_FLOOR - 1) // 2


@pytest.fixture
def self_db(tmp_path, monkeypatch):
    conn = _new_db(tmp_path, monkeypatch, "self.db")
    for hid, name in ((HERO_WINS, "Seven"), (HERO_LOSSES, "Bebop")):
        conn.execute("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, ?, ?)",
                     (hid, name, WHEN))
    match_id = 1
    for hero, won in ((HERO_WINS, 1), (HERO_LOSSES, 0)):
        for _ in range(SELF_GAMES):
            _add_match(conn, match_id, [(1, ME, hero, 0, won, None)])
            match_id += 1
    conn.commit()
    return conn


def test_hero_records_self_baseline_ignores_the_floor(self_db):
    # The owner's whole record is below BASELINE_FLOOR, yet the per-hero verdicts
    # against it stand, because a self-baseline is exempt from the floor.
    heroes = {h["hero_id"]: h for h in service.hero_records(self_db, make_scope())["heroes"]}
    assert heroes[HERO_WINS]["global_matches"] == 2 * SELF_GAMES < BASELINE_FLOOR
    assert heroes[HERO_WINS]["verdict"] == VERDICT_CLEAR_STRENGTH     # all wins vs 0.5
    assert heroes[HERO_LOSSES]["verdict"] == VERDICT_CLEAR_WEAKNESS   # all losses vs 0.5
    assert all(h["verdict_reason"] is None for h in heroes.values())


def test_tilt_rows_never_carry_a_thin_baseline_reason(self_db):
    result = service.tilt(self_db, make_scope())
    rows = result["by_session_index"] + result["by_loss_streak"]
    assert rows                                          # the screen has data
    assert result["overall"]["games"] < BASELINE_FLOOR
    assert all(r["verdict_reason"] is None for r in rows)
