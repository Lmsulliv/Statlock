"""The comparison group (presentation-spec acceptance scenarios 2 and 38-42 and
the server side of 44): "Compare against: one bracket above my rank" moves every
population baseline and none of the personal numbers.

One small world with a pinned clock. I am rank 46 (Sentinel 6), so the bracket
above is badges 50-59. Every bracket's baseline has its own size and its own
kill count, so an assertion on either one names the bracket it came from.
"""
from datetime import datetime, timezone

import pytest
from fastapi.testclient import TestClient

from api import auth, cache, service
from api.app import app
from stats import BASELINE_FLOOR
from stats import __main__ as cli
from tests.fakes import load_fixture
from tracker.db import connect
from tracker.migrate import migrate
from tracker.reference import load_ranks

ME, ENEMY, FIELD = 1, 900, 901
MY_HERO, ENEMY_HERO = 7, 9
ITEM = 100
NOW = datetime(2026, 12, 23, 15, 0, tzinfo=timezone.utc)
LEGACY = "2026-07-01T12:00:00+00:00"       # before the Jul 30 ranked launch
SEASON_1 = "2026-10-01T12:00:00+00:00"
SEASON_2 = "2026-12-01T12:00:00+00:00"
ABOVE = {"compare_to": "bracket-above"}

# bracket floor -> (field games on my hero, their kills); 50 is the one above me.
FIELD_BRACKETS = {40: (35, 20), 50: (BASELINE_FLOOR, 10), 60: (32, 30)}
STORED = {40: 4_000, 50: 500, 60: 60_000, 110: 11_000}
STORED_TOTAL = sum(STORED.values())
# My matches: (team badge, won). Badge 0 is what matches report since the launch.
MINE = [(0, False)] * 6 + [(45, False)] * 6 + [(45, True)] * 6


class World:
    def __init__(self, conn):
        self.conn = conn
        self.next_id = 1000

    def match(self, badge, *, account, won=False, mode="1", kills=5, start=LEGACY,
              net_worth=4000):
        mid, self.next_id = self.next_id, self.next_id + 1
        c = self.conn
        c.execute("INSERT INTO matches(match_id, start_time, duration_s, game_mode,"
                  " winning_team, average_badge_team0, average_badge_team1,"
                  " raw_json, ingested_at) VALUES (?, ?, 1800, ?, ?, ?, ?, '{}', ?)",
                  (mid, start, mode, 0 if won else 1, badge, badge, start))
        for slot, acct, hero, team, w in ((1, account, MY_HERO, 0, won),
                                          (2, ENEMY, ENEMY_HERO, 1, not won)):
            c.execute("INSERT INTO match_players(match_id, player_slot, account_id,"
                      " hero_id, team, lane, kills, deaths, net_worth, won)"
                      " VALUES (?, ?, ?, ?, ?, 1, ?, 2, 9000, ?)",
                      (mid, slot, acct, hero, team, kills, int(w)))
            c.execute("INSERT INTO laning_stats(match_id, player_slot, net_worth,"
                      " last_hits, denies, sampled_at_s) VALUES (?, ?, ?, 30, 3, 540)",
                      (mid, slot, net_worth))
        c.execute("INSERT INTO match_item_purchases(match_id, player_slot, account_id,"
                  " item_id, purchase_time_s) VALUES (?, 1, ?, ?, 600)", (mid, account, ITEM))
        c.execute("INSERT INTO kill_events(match_id, game_time_s, victim_slot, killer_slot)"
                  " VALUES (?, 90, 1, 2)", (mid,))
        c.commit()
        return mid

    def rank(self, badge, at=SEASON_2):
        """Replace my rank history with one point (None = never ranked)."""
        self.conn.execute("DELETE FROM account_rank_history")
        if badge is not None:
            self.conn.execute(
                "INSERT INTO account_rank_history(account_id, match_id, badge, recorded_at)"
                " VALUES (?, 1, ?, ?)", (ME, badge, at))
        self.conn.commit()

    def stored(self, bracket, matches, *, same_lane=0):
        """Set one bracket's stored matchup and item baseline to `matches` games."""
        top = 116 if bracket == 110 else bracket + 9
        when = NOW.isoformat()
        self.conn.execute(
            "INSERT OR REPLACE INTO baseline_hero_matchups(snapshot_id, hero_id,"
            " enemy_hero_id, era_id, badge_min, badge_max, same_lane, wins, matches,"
            " fetched_at) VALUES (1, ?, ?, 0, ?, ?, ?, ?, ?, ?)",
            (MY_HERO, ENEMY_HERO, bracket, top, same_lane, matches * 9 // 10, matches, when))
        self.conn.execute(
            "INSERT OR REPLACE INTO baseline_hero_item_stats(snapshot_id, hero_id, item_id,"
            " era_id, badge_min, badge_max, wins, matches, avg_purchase_s, fetched_at)"
            " VALUES (1, ?, ?, 0, ?, ?, ?, ?, 500, ?)",
            (MY_HERO, ITEM, bracket, top, matches * 9 // 10, matches, when))
        self.conn.commit()


@pytest.fixture
def world(tmp_path, monkeypatch):
    path = tmp_path / "comparison.db"
    conn = connect(path)
    migrate(conn)
    monkeypatch.setenv("DEADLOCK_DB", str(path))
    monkeypatch.setattr(service, "utcnow", lambda: NOW)
    when = NOW.isoformat()
    load_ranks(conn, load_fixture("assets_ranks_seasonal.json"), when)
    for hid, name in ((MY_HERO, "Wraith"), (ENEMY_HERO, "Lash")):
        conn.execute("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, ?, ?)",
                     (hid, name, when))
    conn.execute("INSERT INTO items(item_id, name, fetched_at) VALUES (?, 'Item', ?)",
                 (ITEM, when))
    conn.execute("INSERT INTO tracked_accounts(account_id, is_self, added_at)"
                 " VALUES (?, 1, ?)", (ME, when))
    conn.execute("INSERT INTO user_accounts(user_id, account_id, is_self, added_at)"
                 " VALUES (1, ?, 1, ?)", (ME, when))
    conn.execute("INSERT INTO baseline_snapshots(snapshot_id, fetched_at) VALUES (1, ?)", (when,))
    w = World(conn)
    for bracket, matches in STORED.items():
        w.stored(bracket, matches)
    for bracket, (games, kills) in FIELD_BRACKETS.items():
        for _ in range(games):
            w.match(bracket + 5, account=FIELD, kills=kills)
    # A win comes with a big lane lead, so the digest has a win condition to show.
    for badge, won in MINE:
        w.match(badge, account=ME, won=won, net_worth=8000 if won else 1000)
    w.rank(46)
    return w


def get(path, **params):
    resp = TestClient(app).get(path, params=params)
    assert resp.status_code == 200, resp.text
    return resp.json()


def comparison(**params):
    return get("/api/scope-comparison", **{**ABOVE, **params})


def matchup(**params):
    return get("/api/matchups", **params)[0]


def item(**params):
    return get("/api/items", hero_id=MY_HERO, **params)[0]


def kills(**params):
    metrics = get("/api/performance", **params)["rows"][0]["metrics"]
    return next(m for m in metrics if m["key"] == "kills")


def lane_worth(**params):
    return get("/api/laning", **params)[0]["metrics"][0]


def trend(key="kills", **params):
    return next(m for m in get("/api/trends", **params)["metrics"] if m["key"] == key)


def first_minute_deaths(**params):
    return next(b for b in get("/api/death-patterns", **params)["timeline"] if b["deaths"])


# Each baselined row -> the fields that describe only me. Everything else on the
# row is the baseline or a comparison with it.
RATE = ("games", "wins", "winrate", "ci_low", "ci_high")
MEAN = ("games", "mean", "ci_low", "ci_high")
ROWS = {
    "matchups": (matchup, RATE + ("kills_by_them_on_you", "kills_by_you_on_them"),
                 "global_matches"),
    "items": (item, RATE + ("avg_purchase_s",), "global_matches"),
    "performance": (kills, MEAN, "baseline_games"),
    "laning": (lane_worth, MEAN, "baseline_games"),
    "trends": (trend, ("points",), "baseline_games"),
    "deaths": (first_minute_deaths, MEAN + ("deaths",), "baseline_games"),
}
every_row = pytest.mark.parametrize("name", ROWS)
# Trends draws a reference line without a verdict, so it has no verdict_reason.
every_verdict_row = pytest.mark.parametrize("name", [n for n in ROWS if n != "trends"])


def personal(name, **params):
    read, fields, _ = ROWS[name]
    row = read(**params)
    return {f: row[f] for f in fields}


def baseline_n(name, **params):
    read, _, count = ROWS[name]
    return read(**params)[count]


# ── Scenario 2: what the rank range moves under each setting ─────────────────

def test_rank_range_moves_both_sides_at_the_default(world):
    narrow = {"badge_min": 40, "badge_max": 49}
    assert (matchup()["games"], matchup(**narrow)["games"]) == (18, 12)
    assert matchup()["global_matches"] == STORED_TOTAL
    assert matchup(**narrow)["global_matches"] == STORED[40]
    assert kills(**narrow)["baseline_games"] == FIELD_BRACKETS[40][0]


@every_row
def test_rank_range_moves_only_my_side_against_the_bracket_above(world, name):
    narrow = {"badge_min": 40, "badge_max": 49}
    assert personal(name, **ABOVE) != personal(name, **ABOVE, **narrow)
    assert baseline_n(name, **ABOVE) == baseline_n(name, **ABOVE, **narrow)


# ── Scenario 38: my numbers stay, the baseline moves to badges 50-59 ─────────

@every_row
@pytest.mark.parametrize("scope", [{}, {"badge_min": 40, "badge_max": 49}],
                         ids=["all ranks", "my bracket"])
def test_personal_side_is_identical_between_the_settings(world, name, scope):
    assert personal(name, **scope) == personal(name, **scope, **ABOVE)
    assert baseline_n(name, **scope) != baseline_n(name, **scope, **ABOVE)


def test_every_baseline_covers_exactly_the_bracket_above(world):
    games, field_kills = FIELD_BRACKETS[50]
    assert matchup(**ABOVE)["global_matches"] == STORED[50]
    assert item(**ABOVE)["global_matches"] == STORED[50]
    assert (kills(**ABOVE)["baseline_games"], kills(**ABOVE)["baseline_mean"]) == (games, field_kills)
    assert lane_worth(**ABOVE)["baseline_games"] == games
    assert (trend(**ABOVE)["baseline_games"], trend(**ABOVE)["baseline"]) == (games, field_kills)
    # Deaths compares with every other player, so each match's opponent counts too.
    assert first_minute_deaths(**ABOVE)["baseline_games"] == 2 * games


def test_in_lane_uses_the_same_lane_baseline_of_the_bracket_above(world):
    world.stored(40, 77, same_lane=1)
    world.stored(50, 88, same_lane=1)
    assert matchup(in_lane=True, **ABOVE)["global_matches"] == 88


def test_win_rate_trend_keeps_its_own_baseline(world):
    assert trend("win_rate", **ABOVE) == trend("win_rate")
    assert trend("win_rate")["baseline_games"] == len(MINE)


@pytest.mark.parametrize("path", ["/api/tilt", "/api/hero-records", "/api/recurring-players",
                                  "/api/hero-skill-order", "/api/heroes"])
def test_self_baselined_and_descriptive_screens_ignore_the_setting(world, path):
    assert get(path, hero_id=MY_HERO) == get(path, hero_id=MY_HERO, **ABOVE)


def _digest_entries(body):
    return (body["confirmed_weaknesses"] + body["confirmed_strengths"] + body["watch_list"])


def test_the_digest_follows_the_setting_without_moving_my_numbers(world):
    entries = _digest_entries(get("/api/improvement", **ABOVE))
    assert {e["kind"] for e in entries} == {"matchup", "item"}
    for entry in entries:
        row = matchup() if entry["kind"] == "matchup" else item()
        assert {f: entry[f] for f in RATE} == {f: row[f] for f in RATE}
        assert entry["global_matches"] == STORED[50]


def test_what_wins_your_games_does_not_move(world):
    # A bracket above so rich that nobody at my rank "wins lane" by its standard.
    for _ in range(40):
        world.match(55, account=FIELD, net_worth=500_000)
    mine = {"badge_min": 40, "badge_max": 49}
    default = get("/api/improvement", **mine)["win_conditions"]
    assert "won_lane" in {c["key"] for c in default}
    assert get("/api/improvement", **mine, **ABOVE)["win_conditions"] == default


def test_the_resolved_group_is_described(world):
    body = comparison()
    assert body["reason"] is None
    assert (body["current_rank"]["name"], body["current_rank"]["badge"]) == ("Sentinel", 46)
    assert body["bracket"] == {"tier": 5, "name": "Mystic", "badge_min": 50, "badge_max": 59}
    assert body["local_games"] == 2 * FIELD_BRACKETS[50][0]
    assert body["local_newest_match_at"] == LEGACY
    assert body["local_bracket_name"] == "Ritualist"     # what 50-59 meant back then


def test_the_old_bracket_name_goes_once_newer_matches_exist(world):
    world.match(55, account=FIELD, start=SEASON_2)
    body = comparison()
    assert body["local_newest_match_at"] == SEASON_2
    assert body["local_bracket_name"] is None


def test_the_local_count_follows_the_rest_of_the_scope(world):
    # Eras are assigned at ingestion; no match here has one, so none qualifies.
    body = comparison(era_ids="1")
    assert body["bracket"]["tier"] == 5
    assert body["local_games"] == 0 and body["local_newest_match_at"] is None


def test_cached_baselines_do_not_leak_between_the_settings(world):
    def counts(**params):
        return {name: baseline_n(name, **params) for name in ROWS}

    default, above = counts(), counts(**ABOVE)
    assert all(default[name] != above[name] for name in ROWS)
    assert counts() == default and counts(**ABOVE) == above
    # Rank ranges share the entry, because the baseline ignores them here.
    misses = cache.BASELINE_CACHE.stats()["misses"]
    matchup(badge_min=40, badge_max=49, **ABOVE)
    assert cache.BASELINE_CACHE.stats()["misses"] == misses


# ── Scenarios 39-41: no bracket to compare with ──────────────────────────────

def assert_no_comparison(row):
    assert row["verdict"] == "not_enough_data"
    assert row["verdict_reason"] == "no_comparison"
    assert row["delta"] is None
    assert row.get("global_rate") is None and row.get("baseline_mean") is None


NO_BRACKET = {
    "top_bracket": (113, SEASON_2),
    "no_rank": (None, None),
    "legacy_rank": (46, LEGACY),
}


@pytest.mark.parametrize("case", NO_BRACKET)
@every_row
def test_no_bracket_keeps_my_numbers_and_compares_with_nothing(world, name, case):
    world.rank(*NO_BRACKET[case])
    assert personal(name, **ABOVE) == personal(name)
    assert baseline_n(name, **ABOVE) == 0
    if name == "trends":
        assert trend(**ABOVE)["baseline"] is None
    else:
        assert_no_comparison(ROWS[name][0](**ABOVE))


@pytest.mark.parametrize("case", NO_BRACKET)
def test_no_bracket_gives_the_reason_and_an_empty_digest(world, case):
    world.rank(*NO_BRACKET[case])
    body = comparison()
    assert body["reason"] == ("top_bracket" if case == "top_bracket" else "no_rank")
    assert body["bracket"] is None and body["local_games"] is None
    digest = get("/api/improvement", **ABOVE)
    assert _digest_entries(digest) == []
    assert digest["win_conditions"] == get("/api/improvement")["win_conditions"]


@pytest.mark.parametrize("badge, tier, badge_max", [(16, 2, 29), (96, 10, 109), (106, 11, 116)])
def test_the_bracket_is_the_next_tier_up(world, badge, tier, badge_max):
    world.rank(badge)
    bracket = comparison()["bracket"]
    assert (bracket["tier"], bracket["badge_min"], bracket["badge_max"]) == (
        tier, tier * 10, badge_max)


def test_the_top_bracket_is_reachable_from_the_one_below(world):
    world.rank(106)
    assert matchup(**ABOVE)["global_matches"] == STORED[110]


def test_a_rank_from_an_earlier_season_of_this_system_counts(world):
    world.rank(46, SEASON_1)
    assert comparison()["bracket"]["name"] == "Mystic"


def test_street_brawl_has_no_bracket_above(world):
    for _ in range(6):
        world.match(0, account=ME, mode="4")
    for _ in range(BASELINE_FLOOR):
        world.match(0, account=FIELD, mode="4")
    assert comparison(game_mode="4")["reason"] == "street_brawl"
    plain, above = trend(game_mode="4"), trend(game_mode="4", **ABOVE)
    assert plain["baseline"] is not None and above["baseline"] is None
    assert above["points"] == plain["points"]


def test_an_empty_database_resolves_without_an_error(empty_db_path):
    assert comparison()["reason"] == "no_rank"
    assert get("/api/performance", **ABOVE)["rows"] == []


# ── Scenario 42: a sparse bracket above ──────────────────────────────────────

@every_verdict_row
@pytest.mark.parametrize("games, reason", [(BASELINE_FLOOR - 1, "thin_baseline"),
                                           (BASELINE_FLOOR, None)])
def test_a_sparse_bracket_above_reads_as_a_thin_baseline(world, name, games, reason):
    world.rank(66)                      # 70-79: empty until this test fills it
    world.stored(70, games)
    for i in range(games):
        mid = world.match(75, account=FIELD)
        if name == "deaths":            # count one player per match, not two
            world.conn.execute("DELETE FROM match_players WHERE match_id = ?"
                               " AND player_slot = 2", (mid,))
    world.conn.commit()
    row = ROWS[name][0](**ABOVE)
    assert row["verdict_reason"] == reason
    assert row[ROWS[name][2]] == games
    assert (row.get("global_rate") or row.get("baseline_mean")) is not None
    if reason:
        assert row["verdict"] == "not_enough_data"


@every_verdict_row
def test_a_bracket_above_with_no_games_is_no_comparison(world, name):
    world.rank(66)
    assert comparison()["bracket"]["tier"] == 7
    assert_no_comparison(ROWS[name][0](**ABOVE))


def test_the_default_setting_never_says_no_comparison(world):
    world.conn.execute("DELETE FROM baseline_hero_matchups")
    world.conn.commit()
    assert matchup()["global_matches"] == 0
    assert matchup()["verdict_reason"] is None


# ── Scenario 44 (server side), and the privacy gate ──────────────────────────

def test_no_setting_resolves_to_nothing(world):
    assert set(get("/api/scope-comparison").values()) == {None}


def test_unknown_setting_is_rejected(world):
    client = TestClient(app)
    for path in ("/api/scope-comparison", "/api/performance"):
        assert client.get(path, params={"compare_to": "two-above"}).status_code == 422


def test_a_private_account_hides_its_comparison_group(world, monkeypatch):
    # The group gives away the account's rank, so it sits behind the same gate.
    user_id = auth.find_or_create_user(world.conn, ME)
    world.conn.execute("UPDATE users SET profile_private = 1 WHERE user_id = ?", (user_id,))
    world.conn.commit()
    monkeypatch.setenv("DEADLOCK_BASE_URL", "https://statlock.test")
    resp = TestClient(app).get("/api/scope-comparison", params={**ABOVE, "account_id": ME})
    assert resp.status_code == 404


# ── The CLI takes the same setting and prints what it resolved to ────────────

CLI_COMMANDS = {
    "matchups": [], "performance": [], "laning": [], "trends": [], "deaths": [],
    "skill-order": ["--hero", str(MY_HERO)],
}


def cli_output(capsys, command, *args):
    cli.main([command, *CLI_COMMANDS[command], *args])
    return capsys.readouterr().out


@pytest.mark.parametrize("command", CLI_COMMANDS)
def test_cli_prints_the_group_it_compared_with(world, capsys, command):
    header = cli_output(capsys, command, "--compare-to", "bracket-above").splitlines()[0]
    assert "vs badge 50-59 (one bracket above)" in header
    assert "bracket above" not in cli_output(capsys, command).splitlines()[0]


@pytest.mark.parametrize("case, text", [("top_bracket", "already in the top bracket"),
                                        ("no_rank", "no current rank known")])
def test_cli_says_why_there_is_no_comparison(world, capsys, case, text):
    world.rank(*NO_BRACKET[case])
    header = cli_output(capsys, "matchups", "--compare-to", "bracket-above").splitlines()[0]
    assert f"no comparison ({text})" in header


def test_cli_numbers_match_the_api(world, capsys):
    out = cli_output(capsys, "performance", "--compare-to", "bracket-above")
    line = next(l for l in out.splitlines() if l.startswith("Kills"))
    assert f"{kills(**ABOVE)['baseline_mean']:.2f}" in line
