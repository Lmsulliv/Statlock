"""The date window (presentation-spec acceptance scenarios 32-37, server side).

One small world, a pinned clock (2026-12-23), and three eras: OLD (from Jan 1),
A (from Jun 1) and B (from Dec 1). "Last 30 days" starts Nov 23, inside A, so it
crosses the A/B boundary; the personal side must stop at the date while every
population baseline covers A and B in full and nothing of OLD.
"""
from datetime import datetime, timedelta, timezone

import pytest
from fastapi.testclient import TestClient

from api import cache, service
from api.app import app
from stats import __main__ as cli
from tracker.db import connect
from tracker.migrate import migrate

ME, ENEMY, FIELD, UNTRACKED = 1, 900, 901, 902
MY_HERO, ENEMY_HERO = 7, 9
ITEM, ABILITY = 100, 500
OLD, A, B = 1, 2, 3
ERA_STARTS = {OLD: "2026-01-01T00:00:00Z", A: "2026-06-01T00:00:00Z",
              B: "2026-12-01T00:00:00Z"}
NOW = datetime(2026, 12, 23, 15, 0, tzinfo=timezone.utc)

# My matches, never 30 days apart. Two sit exactly on a window's first instant
# and two exactly one second before it.
BEFORE_90 = ["2026-09-23T23:59:59+00:00"]
ONLY_90 = ["2026-09-24T00:00:00+00:00", "2026-10-20T12:00:00+00:00",
           "2026-11-10T12:00:00+00:00", "2026-11-22T23:59:59+00:00"]
LAST_30_IN_A = ["2026-11-23T00:00:00+00:00", "2026-11-25T12:00:00+00:00",
                "2026-11-28T12:00:00+00:00"]
LAST_30_IN_B = ["2026-12-02T12:00:00+00:00", "2026-12-05T12:00:00+00:00",
                "2026-12-10T12:00:00+00:00"]

# Matches I'm not in: (era's date, how many, the field's kills on my hero).
FIELD_MATCHES = [("2026-03-01T12:00:00+00:00", 5, 100),   # OLD
                 ("2026-07-01T12:00:00+00:00", 7, 10),    # A, before the window
                 ("2026-12-15T12:00:00+00:00", 4, 21)]    # B
FIELD_A_AND_B = 11                       # 7 + 4 player-games on my hero
FIELD_A_AND_B_KILLS = (7 * 10 + 4 * 21) / 11             # 14.0

# Stored matchup/item baseline sizes per era; distinct so a sum names its eras.
SNAPSHOT_MATCHES = {0: 100_000, OLD: 10_000, A: 2_000, B: 400}


def _era_of(start: str) -> int:
    return max((e for e, s in ERA_STARTS.items() if s[:10] <= start[:10]), default=0)


class World:
    """Inserts whole matches: every table an analytical endpoint reads gets a row,
    so one match counts exactly once on every screen."""

    def __init__(self, conn):
        self.conn = conn
        self.next_id = 1000

    def match(self, start, *, account=ME, won=False, mode="1", kills=5):
        mid, self.next_id = self.next_id, self.next_id + 1
        c = self.conn
        c.execute("INSERT INTO matches(match_id, start_time, duration_s, game_mode,"
                  " winning_team, era_id, average_badge_team0, average_badge_team1,"
                  " raw_json, ingested_at) VALUES (?, ?, 1800, ?, ?, ?, 50, 50, '{}', ?)",
                  (mid, start, mode, 0 if won else 1, _era_of(start), start))
        for slot, acct, hero, team, w in ((1, account, MY_HERO, 0, won),
                                          (2, ENEMY, ENEMY_HERO, 1, not won)):
            c.execute("INSERT INTO match_players(match_id, player_slot, account_id,"
                      " hero_id, team, lane, kills, deaths, net_worth, won)"
                      " VALUES (?, ?, ?, ?, ?, 1, ?, 2, 9000, ?)",
                      (mid, slot, acct, hero, team, kills, int(w)))
            c.execute("INSERT INTO laning_stats(match_id, player_slot, net_worth,"
                      " last_hits, denies, sampled_at_s) VALUES (?, ?, 4000, 30, 3, 540)",
                      (mid, slot))
        c.execute("INSERT INTO match_item_purchases(match_id, player_slot, account_id,"
                  " item_id, purchase_time_s) VALUES (?, 1, ?, ?, 600)", (mid, account, ITEM))
        c.execute("INSERT INTO ability_events(match_id, player_slot, account_id, hero_id,"
                  " ability_id, point_number, game_time_s) VALUES (?, 1, ?, ?, ?, 1, 10)",
                  (mid, account, MY_HERO, ABILITY))
        c.execute("INSERT INTO kill_events(match_id, game_time_s, victim_slot, killer_slot)"
                  " VALUES (?, 90, 1, 2)", (mid,))
        c.execute("INSERT INTO damage_taken_sources(match_id, victim_slot, source_slot,"
                  " damage_taken) VALUES (?, 1, 2, 500)", (mid,))
        c.commit()

    def summary(self, start, *, won=1, mode="1"):
        """A match known only from match history (not analyzed yet)."""
        mid, self.next_id = self.next_id, self.next_id + 1
        self.conn.execute(
            "INSERT INTO account_match_summaries(account_id, match_id, hero_id, start_time,"
            " game_mode, won, kills, deaths, assists, net_worth, duration_s, fetched_at)"
            " VALUES (?, ?, ?, ?, ?, ?, 5, 2, 1, 9000, 1800, ?)",
            (ME, mid, MY_HERO, start, mode, won, start))
        self.conn.commit()


@pytest.fixture
def empty_world(tmp_path, monkeypatch):
    """Eras, heroes, stored baselines, the field and a pinned clock; no matches
    of mine yet."""
    path = tmp_path / "window.db"
    conn = connect(path)
    migrate(conn)
    monkeypatch.setenv("DEADLOCK_DB", str(path))
    monkeypatch.setattr(service, "utcnow", lambda: NOW)
    when = NOW.isoformat()
    for hid, name in ((MY_HERO, "Wraith"), (ENEMY_HERO, "Lash")):
        conn.execute("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, ?, ?)",
                     (hid, name, when))
    conn.execute("INSERT INTO items(item_id, name, fetched_at) VALUES (?, 'Item', ?)",
                 (ITEM, when))
    conn.execute("INSERT INTO tracked_accounts(account_id, is_self, added_at)"
                 " VALUES (?, 1, ?)", (ME, when))
    conn.execute("INSERT INTO user_accounts(user_id, account_id, is_self, added_at)"
                 " VALUES (1, ?, 1, ?)", (ME, when))
    conn.execute("DELETE FROM patch_eras")
    for era_id, start in ERA_STARTS.items():
        conn.execute("INSERT INTO patch_eras(era_id, label, started_at) VALUES (?, ?, ?)",
                     (era_id, {OLD: "Old", A: "Era A", B: "Era B"}[era_id], start))
    conn.execute("INSERT INTO baseline_snapshots(snapshot_id, fetched_at) VALUES (1, ?)", (when,))
    for era_id, n in SNAPSHOT_MATCHES.items():
        conn.execute("INSERT INTO baseline_hero_matchups(snapshot_id, hero_id,"
                     " enemy_hero_id, era_id, wins, matches, fetched_at)"
                     " VALUES (1, ?, ?, ?, ?, ?, ?)",
                     (MY_HERO, ENEMY_HERO, era_id, n * 9 // 10, n, when))
        conn.execute("INSERT INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id,"
                     " era_id, badge_min, badge_max, wins, matches, avg_purchase_s, fetched_at)"
                     " VALUES (1, ?, ?, ?, 0, 116, ?, ?, 500, ?)",
                     (MY_HERO, ITEM, era_id, n * 9 // 10, n, when))
    conn.commit()
    w = World(conn)
    for start, copies, kills in FIELD_MATCHES:
        for _ in range(copies):
            w.match(start, account=FIELD, kills=kills)
    return w


@pytest.fixture
def world(empty_world):
    """My eleven matches: wins before the 30-day window, losses inside it."""
    for start in BEFORE_90 + ONLY_90:
        empty_world.match(start, won=True)
    for start in LAST_30_IN_A + LAST_30_IN_B:
        empty_world.match(start, won=False)
    return empty_world


def get(path, **params):
    resp = TestClient(app).get(path, params=params)
    assert resp.status_code == 200, resp.text
    return resp.json()


def scope_window(**params):
    return get("/api/scope-window", **params)


def _improvement_games(body):
    entries = body["confirmed_weaknesses"] + body["confirmed_strengths"] + body["watch_list"]
    # The matchup and the item are both seen in every one of my matches.
    assert {e["kind"] for e in entries} == {"matchup", "item"}
    games = {e["games"] for e in entries}
    assert len(games) == 1
    return games.pop()


# Every analytical endpoint -> (extra params, how to read "my matches counted").
ENDPOINTS = {
    "/api/matchups": ({}, lambda b: b[0]["games"]),
    "/api/items": ({"hero_id": MY_HERO}, lambda b: b[0]["games"]),
    "/api/hero-skill-order": ({"hero_id": MY_HERO}, lambda b: b["games"]),
    "/api/hero-records": ({}, lambda b: b["heroes"][0]["games"]),
    "/api/performance": ({}, lambda b: b["rows"][0]["games"]),
    "/api/laning": ({}, lambda b: b[0]["games"]),
    "/api/trends": ({"mode": "calendar", "granularity": "month"},
                    lambda b: sum(p["n"] for p in b["metrics"][0]["points"])),
    "/api/death-patterns": ({}, lambda b: b["games"]),
    "/api/tilt": ({}, lambda b: b["overall"]["games"]),
    "/api/recurring-players": ({}, lambda b: b["opponents"][0]["games"]),
    "/api/improvement": ({}, _improvement_games),
}
every_endpoint = pytest.mark.parametrize("path", ENDPOINTS)


def games_counted(path, **params):
    extra, read = ENDPOINTS[path]
    return read(get(path, **extra, **params))


# ── Scenario 32: the fixed presets ───────────────────────────────────────────

@every_endpoint
def test_fixed_presets_count_only_matches_from_the_first_instant(world, path):
    assert games_counted(path) == 11
    assert games_counted(path, date_window="last-90-days") == 10
    assert games_counted(path, date_window="last-30-days") == 6


def test_death_pattern_tallies_and_recurring_baseline_are_windowed(world):
    deaths = get("/api/death-patterns", date_window="last-30-days")
    assert deaths["total_deaths"] == 6
    assert deaths["by_enemy_hero"][0]["games_faced"] == 6
    assert deaths["by_damage_source"][0]["games_faced"] == 6
    recurring = get("/api/recurring-players", date_window="last-30-days")
    assert recurring["overall"] == {"games": 6, "wins": 0, "winrate": 0.0}
    matchup = get("/api/matchups", date_window="last-30-days")[0]
    assert matchup["kills_by_them_on_you"] == 6


def test_resolved_dates_of_the_fixed_presets(world):
    last_30 = scope_window(date_window="last-30-days")
    assert (last_30["date_from"], last_30["date_to"]) == ("2026-11-23", "2026-12-23")
    assert last_30["reason"] is None
    assert scope_window(date_window="last-90-days")["date_from"] == "2026-09-24"


def test_window_alone_keeps_unanalyzed_summaries(world):
    world.summary("2026-12-20T12:00:00+00:00")
    world.summary("2026-11-01T12:00:00+00:00")
    body = get("/api/performance", date_window="last-30-days")
    assert body["provisional"] is True
    assert body["rows"][0]["games"] == 7
    # An era selection still drops them: a summary has no era.
    body = get("/api/performance", date_window="last-30-days", era_ids=f"{A},{B}")
    assert body["provisional"] is False
    assert body["rows"][0]["games"] == 6


# ── Scenario 33: since I came back ───────────────────────────────────────────

def test_since_return_starts_after_the_most_recent_break(empty_world):
    for start in ("2026-01-05T12:00:00+00:00",
                  "2026-04-05T12:00:00+00:00",      # back from a first break
                  "2026-10-14T21:30:00+00:00",      # back from the latest one
                  "2026-10-14T22:10:00+00:00", "2026-11-05T12:00:00+00:00"):
        empty_world.match(start)
    window = scope_window(date_window="since-return")
    assert window["date_from"] == "2026-10-14"
    assert window["reason"] is None and window["gap_days"] == 30
    assert games_counted("/api/tilt", date_window="since-return") == 3


def test_since_return_date_ignores_the_other_filters(world):
    world.match("2026-06-02T12:00:00+00:00")
    expected = scope_window(date_window="since-return")["date_from"]
    assert expected == "2026-09-23"
    narrowed = scope_window(date_window="since-return", era_ids=str(B),
                            badge_min=100, game_mode="4")
    assert narrowed["date_from"] == expected


@pytest.mark.parametrize("fill", ["brawl", "summary"])
def test_any_known_match_counts_as_activity(empty_world, fill):
    empty_world.match("2026-10-01T12:00:00+00:00")
    empty_world.match("2026-11-20T12:00:00+00:00")
    assert scope_window(date_window="since-return")["date_from"] == "2026-11-20"
    if fill == "brawl":
        empty_world.match("2026-10-25T12:00:00+00:00", mode="4")
    else:
        empty_world.summary("2026-10-25T12:00:00+00:00")
    assert scope_window(date_window="since-return")["reason"] == "no_break"


# ── Scenario 34: no break, and no history to find one in ─────────────────────

@every_endpoint
def test_no_break_equals_no_window(world, path):
    extra, _ = ENDPOINTS[path]
    assert get(path, **extra, date_window="since-return") == get(path, **extra)


def test_no_break_is_reported(world):
    window = scope_window(date_window="since-return")
    assert window["reason"] == "no_break"
    assert window["date_from"] is None
    assert window["baseline_all_time"] is True and window["baseline_eras"] == []


def test_untracked_account_is_not_given_a_return_date(empty_world):
    # Two shared games months apart: a hole in OUR data, not a break of theirs.
    empty_world.match("2026-06-02T12:00:00+00:00", account=UNTRACKED)
    empty_world.match("2026-12-02T12:00:00+00:00", account=UNTRACKED)
    window = scope_window(account_id=UNTRACKED, date_window="since-return")
    assert window["reason"] == "untracked" and window["date_from"] is None
    assert games_counted("/api/tilt", account_id=UNTRACKED, date_window="since-return") == 2


def test_empty_database_resolves_without_an_error(empty_db_path):
    assert scope_window(date_window="since-return")["date_from"] is None
    assert get("/api/performance", date_window="last-30-days")["rows"] == []


# ── Scenario 35: a window that crosses an era boundary ───────────────────────

def _live_baselines(**params):
    """(baseline player-games, baseline kills) as each live-baselined screen
    reports them."""
    perf = get("/api/performance", **params)["rows"][0]["metrics"]
    kills = next(m for m in perf if m["key"] == "kills")
    trend = next(m for m in get("/api/trends", **params)["metrics"] if m["key"] == "kills")
    laning = get("/api/laning", **params)[0]["metrics"][0]
    return {"performance": kills["baseline_games"], "laning": laning["baseline_games"],
            "kills": kills["baseline_mean"], "trend_kills": trend["baseline"]}


def test_baselines_cover_every_overlapped_era_in_full(world):
    params = {"date_window": "last-30-days"}
    a_plus_b = SNAPSHOT_MATCHES[A] + SNAPSHOT_MATCHES[B]
    assert get("/api/matchups", **params)[0]["global_matches"] == a_plus_b
    assert get("/api/items", hero_id=MY_HERO, **params)[0]["global_matches"] == a_plus_b
    assert _live_baselines(**params) == {
        "performance": FIELD_A_AND_B, "laning": FIELD_A_AND_B,
        "kills": pytest.approx(FIELD_A_AND_B_KILLS),
        "trend_kills": pytest.approx(FIELD_A_AND_B_KILLS)}
    # Deaths compares with every other player: the field, plus the opponent in
    # its matches and in all eleven of mine (all in A or B).
    timeline = get("/api/death-patterns", **params)["timeline"]
    assert timeline[0]["baseline_games"] == FIELD_A_AND_B * 2 + 11


def test_no_window_keeps_the_all_time_baselines(world):
    assert get("/api/matchups")[0]["global_matches"] == SNAPSHOT_MATCHES[0]
    assert _live_baselines()["performance"] == FIELD_A_AND_B + 5


def test_the_scope_names_the_overlapped_eras_and_their_dates(world):
    window = scope_window(date_window="last-30-days")
    assert window["baseline_all_time"] is False
    assert window["baseline_eras"] == [
        {"era_id": A, "label": "Era A", "started_at": ERA_STARTS[A], "ended_at": ERA_STARTS[B]},
        {"era_id": B, "label": "Era B", "started_at": ERA_STARTS[B], "ended_at": None},
    ]


def test_window_starting_on_a_boundary_leaves_the_earlier_era_out(world, monkeypatch):
    # 30 days before Dec 31 is Dec 1, B's first instant.
    monkeypatch.setattr(service, "utcnow", lambda: NOW + timedelta(days=8))
    window = scope_window(date_window="last-30-days")
    assert window["date_from"] == "2026-12-01"
    assert [e["era_id"] for e in window["baseline_eras"]] == [B]


def test_window_starting_before_the_first_era_uses_the_all_time_baseline(world, monkeypatch):
    monkeypatch.setattr(service, "utcnow", lambda: datetime(2026, 1, 20, tzinfo=timezone.utc))
    window = scope_window(date_window="last-30-days")
    assert window["date_from"] == "2025-12-21"
    assert window["baseline_all_time"] is True


def test_cached_baselines_do_not_leak_between_windows(world):
    def matches(**params):
        return (get("/api/matchups", **params)[0]["global_matches"],
                get("/api/items", hero_id=MY_HERO, **params)[0]["global_matches"],
                _live_baselines(**params)["performance"],
                _live_baselines(**params)["laning"])

    all_time = matches()
    windowed = matches(date_window="last-30-days")
    assert all(a != w for a, w in zip(all_time, windowed))
    assert matches() == all_time                       # and back again, from cache
    # Two windows over the same eras share the entry rather than recomputing.
    misses = cache.BASELINE_CACHE.stats()["misses"]
    get("/api/matchups", date_window="last-90-days")
    assert cache.BASELINE_CACHE.stats()["misses"] == misses


# ── Scenario 36: a window combined with an era selection ─────────────────────

@every_endpoint
def test_window_and_era_both_filter_personal_matches(world, path):
    # Three matches: under the verdict floor, so the digest has nothing to list.
    if path == "/api/improvement":
        assert get(path, date_window="last-30-days", era_ids=str(A))["confirmed_weaknesses"] == []
        return
    assert games_counted(path, date_window="last-30-days", era_ids=str(A)) == 3


def test_baselines_use_only_selected_eras_the_window_overlaps(world):
    params = {"date_window": "last-30-days", "era_ids": f"{OLD},{A}"}
    assert get("/api/matchups", **params)[0]["global_matches"] == SNAPSHOT_MATCHES[A]
    assert _live_baselines(**params)["performance"] == 7
    assert [e["era_id"] for e in scope_window(**params)["baseline_eras"]] == [A]


@every_endpoint
def test_eras_and_dates_that_do_not_overlap_give_the_empty_state(world, path):
    extra, _ = ENDPOINTS[path]
    world.match("2026-02-01T12:00:00+00:00")           # a real match in OLD
    body = get(path, **extra, date_window="last-30-days", era_ids=str(OLD))
    nobody = get(path, **extra, account_id=424242)
    if path == "/api/hero-skill-order":
        # Describes other players at the scope, and these two requests differ in scope.
        assert body.pop("population")["reason"] == "no_eras"
        nobody.pop("population")
    # Exactly the answer an account with no matches at all gets.
    assert body == nobody


def test_no_overlap_is_visible_in_the_resolved_window(world):
    window = scope_window(date_window="last-30-days", era_ids=str(OLD))
    assert window["baseline_all_time"] is False and window["baseline_eras"] == []


# ── Scenario 37 (server side): no window, and an unknown one ─────────────────

def test_no_window_resolves_to_nothing(world):
    window = scope_window()
    assert window["date_window"] is None and window["date_from"] is None


def test_unknown_window_is_rejected(world):
    client = TestClient(app)
    for path in ("/api/scope-window", "/api/performance"):
        assert client.get(path, params={"date_window": "last-week"}).status_code == 422


def test_hero_picker_and_recent_matches_ignore_the_window(empty_world):
    empty_world.match("2026-06-02T12:00:00+00:00")
    for path in ("/api/heroes", "/api/overview"):
        plain = get(path, nudge=False)
        assert get(path, nudge=False, date_window="last-30-days") == plain
    assert len(plain["last_matches"]) == 1


# ── The CLI takes the same presets and prints what they resolved to ──────────

CLI_COMMANDS = {
    "matchups": [], "performance": [], "laning": [], "trends": [], "deaths": [],
    "skill-order": ["--hero", str(MY_HERO)],
}


def cli_output(capsys, command, *args):
    cli.main([command, *CLI_COMMANDS[command], *args])
    return capsys.readouterr().out


@pytest.mark.parametrize("command", CLI_COMMANDS)
def test_cli_prints_the_window_it_applied(world, capsys, command):
    header = cli_output(capsys, command, "--date-window", "last-30-days").splitlines()[0]
    assert ("all eras, last 30 days (2026-11-23 to 2026-12-23 UTC,"
            f" baselines cover eras {A},{B} in full)") in header
    assert "days" not in cli_output(capsys, command).splitlines()[0]


def test_cli_numbers_match_the_api(world, capsys):
    api_row = get("/api/matchups", date_window="last-30-days")[0]
    out = cli_output(capsys, "matchups", "--date-window", "last-30-days")
    assert "(6 games shown)" in out
    assert f"{api_row['global_rate'] * 100:.1f}%" in out
    assert "== Overall (6 games) ==" in cli_output(
        capsys, "performance", "--date-window", "last-30-days")


def test_cli_says_why_since_return_filters_nothing(world, capsys):
    header = cli_output(capsys, "deaths", "--date-window", "since-return").splitlines()[0]
    assert "since return (no break of 30+ days, all dates)" in header
    untracked = cli_output(capsys, "deaths", "--account", str(UNTRACKED),
                           "--date-window", "since-return").splitlines()[0]
    assert "since return (match history not tracked, all dates)" in untracked


def test_cli_says_when_eras_and_dates_do_not_overlap(world, capsys):
    header = cli_output(capsys, "deaths", "--era", str(OLD),
                        "--date-window", "last-30-days").splitlines()[0]
    assert "no selected era overlaps these dates" in header


def test_cli_rejects_an_unknown_window(world, capsys):
    with pytest.raises(SystemExit):
        cli.main(["matchups", "--date-window", "last-week"])
    assert "invalid choice" in capsys.readouterr().err
