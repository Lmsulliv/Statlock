"""Hero skill-order: query -> service -> endpoint + CLI.

The pure aggregation (opening sequence, first-maxed, split gating) is covered in
test_ability_order.py; these tests exercise the assembly layer: grouping
ability_events into per-game sequences, decorating ability ids with names, the
sample-size split gate, the empty state, and API==CLI parity.
"""
import pytest
from fastapi.testclient import TestClient

from api import service
from api.app import app
from api.scope import ResolvedComparison, make_scope
from stats import BASELINE_FLOOR, VERDICT_FLOOR
from stats import __main__ as cli
from tracker.db import connect
from tracker.migrate import migrate

ME = 1
WRAITH = 7
SOLO = 8          # a hero the owner never played -> empty state
WHEN = "2026-06-15T12:00:00+00:00"
BADGE = 50

# Abilities: (id, name, slot). Q is the signature the owner tends to max first.
ABILITIES = ((10, "Splatter", "signature"), (20, "Card Trick", "ultimate"),
             (30, "Fixation", "signature"), (40, "Smoke Bomb", "innate"))
Q, W, E, R = 10, 20, 30, 40


def _add_match(conn, match_id, won):
    conn.execute(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode,"
        " winning_team, era_id, average_badge_team0, average_badge_team1,"
        " raw_json, ingested_at) VALUES (?, ?, 1800, '1', ?, NULL, ?, ?, '{}', ?)",
        (match_id, WHEN, 0 if won else 1, BADGE, BADGE, WHEN))
    conn.execute(
        "INSERT INTO match_players(match_id, player_slot, account_id, hero_id,"
        " team, won) VALUES (?, 1, ?, ?, 0, ?)", (match_id, ME, WRAITH, int(won)))


def _add_skill(conn, match_id, points):
    """Insert one player's ability points (slot 1 = ME) in the given order."""
    for point_number, ability_id in enumerate(points, start=1):
        conn.execute(
            "INSERT INTO ability_events(match_id, player_slot, account_id, hero_id,"
            " ability_id, point_number, game_time_s) VALUES (?, 1, ?, ?, ?, ?, ?)",
            (match_id, ME, WRAITH, ability_id, point_number, point_number * 30))


def _maxed(first, *rest):
    """A game where `first` reaches level 4 first, after the opening `first,*rest`."""
    return [first, *rest, first, first, first]


def _seed(conn):
    for hid, name in ((WRAITH, "Wraith"), (SOLO, "Solo")):
        conn.execute("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, ?, ?)",
                     (hid, name, WHEN))
    for aid, name, slot in ABILITIES:
        conn.execute("INSERT INTO abilities(ability_id, name, ability_type, image_url,"
                     " fetched_at) VALUES (?, ?, ?, ?, ?)",
                     (aid, name, slot, f"http://img/a{aid}.png", WHEN))
    conn.execute("INSERT INTO tracked_accounts(account_id, is_self, added_at)"
                 " VALUES (?, 1, ?)", (ME, WHEN))
    conn.execute("INSERT INTO user_accounts(user_id, account_id, is_self, added_at)"
                 " VALUES (1, ?, 1, ?)", (ME, WHEN))
    conn.commit()


@pytest.fixture
def skill_db(tmp_path, monkeypatch):
    path = tmp_path / "skill.db"
    conn = connect(path)
    migrate(conn)
    _seed(conn)
    monkeypatch.setenv("DEADLOCK_DB", str(path))
    return conn


def test_empty_state_for_unplayed_hero(skill_db):
    out = service.hero_skill_order(skill_db, make_scope(), SOLO)
    own = {key: out[key] for key in ("hero_id", "games", "opening", "first_maxed", "split")}
    assert own == {"hero_id": SOLO, "games": 0, "opening": None,
                   "first_maxed": None, "split": None}


def test_overall_opening_and_first_maxed_are_decorated(skill_db):
    # Three Wraith games, all opening Q W E R with Q maxed first.
    for mid in range(100, 103):
        _add_match(skill_db, mid, won=True)
        _add_skill(skill_db, mid, _maxed(Q, W, E, R))
    skill_db.commit()

    out = service.hero_skill_order(skill_db, make_scope(), WRAITH)
    assert out["games"] == 3
    assert [a["ability_name"] for a in out["opening"]["sequence"]] == [
        "Splatter", "Card Trick", "Fixation", "Smoke Bomb"]
    assert out["opening"]["games"] == 3
    assert out["first_maxed"]["ability"]["ability_name"] == "Splatter"
    assert out["first_maxed"]["ability"]["image_url"] == "http://img/a10.png"
    assert out["split"] is None                      # all wins -> no losses side


def test_split_shows_when_each_side_meets_floor(skill_db):
    mid = 200
    for _ in range(VERDICT_FLOOR):                   # wins: max Q first
        _add_match(skill_db, mid, won=True)
        _add_skill(skill_db, mid, _maxed(Q, W, E, R))
        mid += 1
    for _ in range(VERDICT_FLOOR):                   # losses: max W first
        _add_match(skill_db, mid, won=False)
        _add_skill(skill_db, mid, _maxed(W, Q, E, R))
        mid += 1
    skill_db.commit()

    out = service.hero_skill_order(skill_db, make_scope(), WRAITH)
    assert out["split"] is not None
    assert out["split"]["wins"]["first_maxed"]["ability"]["ability_name"] == "Splatter"
    assert out["split"]["losses"]["first_maxed"]["ability"]["ability_name"] == "Card Trick"
    assert out["split"]["wins"]["games"] == VERDICT_FLOOR


def test_endpoint_matches_service(skill_db):
    for mid in range(300, 303):
        _add_match(skill_db, mid, won=True)
        _add_skill(skill_db, mid, _maxed(Q, W, E, R))
    skill_db.commit()

    client = TestClient(app)
    body = client.get("/api/hero-skill-order", params={"hero_id": WRAITH}).json()
    assert body == service.hero_skill_order(skill_db, make_scope(), WRAITH)


def test_cli_renders_without_verdict(skill_db, capsys):
    for mid in range(400, 403):
        _add_match(skill_db, mid, won=True)
        _add_skill(skill_db, mid, _maxed(Q, W, E, R))
    skill_db.commit()

    cli.main(["skill-order", "--hero", str(WRAITH), "--db", str(skill_db.execute(
        "PRAGMA database_list").fetchone()[2])])
    out = capsys.readouterr().out
    assert "Splatter" in out and "Opening (first 4)" in out
    assert "Verdict" not in out                       # descriptive, never a verdict


# ── Ability paths and the population (slice 3.5; scenarios 104-111) ───────────

NAMES = {ability_id: name for ability_id, name, _ in ABILITIES}
OLD_ERA, NEW_ERA = 101, 102      # clear of the ids the migrations seed


def _play(conn, match_id, player, maxed, *, badge=BADGE, mode="1", won=True, era=None,
          when=WHEN, start=600):
    """One game on Wraith by `player`: all four unlocked by 0:30, then the `maxed`
    abilities maxed in that order, 300 s apart."""
    conn.execute(
        "INSERT INTO matches(match_id, start_time, duration_s, game_mode, winning_team,"
        " era_id, average_badge_team0, average_badge_team1, raw_json, ingested_at)"
        " VALUES (?, ?, 1800, ?, 0, ?, ?, ?, '{}', ?)",
        (match_id, when, mode, era, badge, badge, WHEN))
    conn.execute("INSERT INTO match_players(match_id, player_slot, account_id, hero_id,"
                 " team, won) VALUES (?, 1, ?, ?, 0, ?)", (match_id, player, WRAITH, int(won)))
    points = [(Q, 0), (W, 10), (E, 20), (R, 30)]
    for i, ability in enumerate(maxed):
        points += [(ability, start + i * 300 - 10)] * 2 + [(ability, start + i * 300)]
    conn.executemany(
        "INSERT INTO ability_events(match_id, player_slot, account_id, hero_id, ability_id,"
        " point_number, game_time_s) VALUES (?, 1, ?, ?, ?, ?, ?)",
        [(match_id, player, WRAITH, a, n, t) for n, (a, t) in enumerate(points, start=1)])


def _population(conn, players=BASELINE_FLOOR, maxed=(Q, W, E), first_match=1000, **kw):
    for i in range(players):
        _play(conn, first_match + i, 5000 + first_match + i, maxed, **kw)
    conn.commit()


def _names(path):
    return [a["ability_name"] for a in path["abilities"]]


def _order(conn, **scope):
    return service.hero_skill_order(conn, make_scope(**scope), WRAITH)


def test_own_path_sits_beside_the_populations(skill_db):
    # Scenario 104.
    for i in range(VERDICT_FLOOR):
        _play(skill_db, i + 1, ME, (W, Q, R), start=700)
    _population(skill_db)

    out = _order(skill_db)

    [mine] = out["path"]["paths"]
    assert (_names(mine), mine["games"]) == (["Card Trick", "Splatter"], VERDICT_FLOOR)
    assert mine["third"]["ability"]["ability_name"] == "Smoke Bomb"
    population = out["population"]
    [theirs] = population["paths"]
    assert (population["reason"], population["has_common"]) == (None, True)
    assert (_names(theirs), theirs["games"], theirs["players"], theirs["share"]) == \
        (["Splatter", "Card Trick"], BASELINE_FLOOR, BASELINE_FLOOR, 1.0)
    assert theirs["third"] == {"ability": {"ability_id": E, "ability_name": "Fixation",
                                           "ability_type": "signature",
                                           "image_url": "http://img/a30.png"},
                               "games": BASELINE_FLOOR, "considered": BASELINE_FLOOR}
    # Scenario 111: my games are not in the population.
    assert population["games"] == BASELINE_FLOOR
    assert not {"wins", "winrate", "verdict"} & (set(theirs) | set(population))


def test_timing_puts_both_sides_on_one_row(skill_db):
    for i in range(VERDICT_FLOOR):
        _play(skill_db, i + 1, ME, (W, Q), start=700)
    _population(skill_db)

    rows = {row["ability"]["ability_id"]: row for row in _order(skill_db)["timing"]}

    assert rows[W]["you"]["maxed"] == {"median_s": 700.0, "games": VERDICT_FLOOR}
    assert rows[W]["population"]["maxed"] == {"median_s": 900.0, "games": BASELINE_FLOOR}
    assert rows[W]["you"]["unlocked"] == {"median_s": 10.0, "games": VERDICT_FLOOR}
    assert rows[R]["population"]["maxed"] == {"median_s": None, "games": 0}   # unknown, never 0
    assert [r["ability"]["ability_id"] for r in _order(skill_db)["timing"]][:2] == [W, Q]


def test_no_common_path_in_the_population(skill_db):
    # Scenario 105.
    pairs = [(a, b) for a in (Q, W, E, R) for b in (Q, W, E, R) if a != b]
    for i, pair in enumerate(pairs):
        _population(skill_db, 3, pair, first_match=1000 + 10 * i)
    population = _order(skill_db)["population"]
    assert (population["reason"], population["has_common"]) == (None, False)
    assert [p["games"] for p in population["paths"]] == [3, 3, 3]


def test_games_with_a_tied_order_are_counted_apart(skill_db):
    # Scenario 106.
    _population(skill_db)
    _play(skill_db, 1, 77, (Q, W))
    skill_db.execute("UPDATE ability_events SET game_time_s = 600 WHERE match_id = 1"
                     " AND point_number > 4")
    skill_db.commit()
    population = _order(skill_db)["population"]
    assert (population["games"], population["qualifying"], population["order_unknown"]) == \
        (BASELINE_FLOOR + 1, BASELINE_FLOOR, 1)


def test_a_thin_population_is_hidden(skill_db):
    # Scenario 107. Thirty more games by one of them don't add a player.
    _population(skill_db, BASELINE_FLOOR - 1)
    for i in range(BASELINE_FLOOR):
        _play(skill_db, 2000 + i, 6000, (Q, W))
    skill_db.commit()
    out = _order(skill_db)
    population = out["population"]
    assert (population["reason"], population["players"], population["floor"]) == \
        ("too_few_players", BASELINE_FLOOR - 1, BASELINE_FLOOR)
    assert (population["paths"], population["has_common"]) == ([], None)
    assert out["timing"] == []


def test_a_rank_range_without_ranked_matches_says_why(skill_db):
    # Scenario 108: badge 0 and NULL both mean no recorded rank.
    _population(skill_db, badge=0)
    _population(skill_db, 4, first_match=3000, badge=None)
    _play(skill_db, 1, ME, (Q, W), badge=0)       # mine is not one of the hero's others
    skill_db.commit()

    population = _order(skill_db, badge_min=50, badge_max=59)["population"]
    assert (population["reason"], population["players"]) == ("too_few_players", 0)
    assert population["unranked_games_left_out"] == BASELINE_FLOOR + 4
    assert population["brackets"] == []

    # A range from 0 keeps the badge-0 games, so only the NULL ones are left out.
    low = _order(skill_db, badge_min=0, badge_max=59)["population"]
    assert (low["reason"], low["ranked_games"], low["unranked_games_left_out"]) == (None, 0, 4)
    assert _order(skill_db)["population"]["unranked_games_left_out"] == 0


def test_no_bracket_to_compare_with_is_named(skill_db):
    # Scenario 108: this account has no rank, so there is no bracket above it.
    _population(skill_db)
    population = _order(skill_db, compare_to="bracket-above")["population"]
    assert (population["reason"], population["comparison_reason"]) == ("no_comparison", "no_rank")
    assert population["paths"] == []


def test_comparing_upward_changes_only_the_population(skill_db, monkeypatch):
    # The bracket above is badges 60-69.
    for i in range(VERDICT_FLOOR):
        _play(skill_db, i + 1, ME, (W, Q))
    _population(skill_db, badge=65)
    _population(skill_db, first_match=3000, badge=55, maxed=(E, R))
    monkeypatch.setattr(service, "_bracket_above_me",
                        lambda conn, scope: ResolvedComparison((60, 69)))
    out = _order(skill_db, compare_to="bracket-above")
    assert out["path"]["qualifying"] == VERDICT_FLOOR
    assert out["population"]["qualifying"] == BASELINE_FLOOR
    assert _names(out["population"]["paths"][0]) == ["Splatter", "Card Trick"]


def test_too_few_games_of_my_own(skill_db):
    # Scenario 109.
    _play(skill_db, 1, ME, (Q, W))
    _play(skill_db, 2, ME, (Q, W))
    _play(skill_db, 3, ME, (Q,))                  # never maxed a second ability
    _population(skill_db)
    out = _order(skill_db)
    assert (out["path"]["qualifying"], out["path"]["floor"], out["path"]["games_needed"]) == \
        (2, VERDICT_FLOOR, 3)
    assert (out["path"]["paths"], out["path"]["too_short"]) == ([], 1)
    assert len(out["population"]["paths"]) == 1


def test_population_shows_for_a_hero_i_have_no_ability_data_on(skill_db):
    _population(skill_db)
    out = _order(skill_db)
    assert out["games"] == 0 and out["path"]["games_needed"] == VERDICT_FLOOR
    assert out["population"]["reason"] is None and out["timing"]


def test_population_names_its_eras_and_ranks(skill_db):
    # Scenario 110.
    for era, label, start in ((OLD_ERA, "Old", "2026-01-01T00:00:00Z"),
                              (NEW_ERA, "New", "2026-06-01T00:00:00Z")):
        skill_db.execute("INSERT INTO patch_eras(era_id, label, started_at) VALUES (?, ?, ?)",
                         (era, label, start))
    _population(skill_db, badge=55, era=NEW_ERA)
    _population(skill_db, 5, first_match=2000, badge=0, era=NEW_ERA)
    _population(skill_db, 7, first_match=3000, badge=35, era=OLD_ERA)

    population = _order(skill_db, era_ids=str(NEW_ERA))["population"]
    assert (population["qualifying"], population["ranked_games"]) == \
        (BASELINE_FLOOR + 5, BASELINE_FLOOR)
    assert (population["all_time"], [e["label"] for e in population["eras"]]) == (False, ["New"])
    assert [(b["badge_min"], b["badge_max"]) for b in population["brackets"]] == [(50, 59)]

    everything = _order(skill_db)["population"]
    assert everything["all_time"] is True
    assert [b["badge_min"] for b in everything["brackets"]] == [30, 50]


def test_population_keeps_to_the_mode(skill_db):
    _population(skill_db)
    _population(skill_db, 3, first_match=3000, mode="4")
    assert _order(skill_db)["population"]["games"] == BASELINE_FLOOR
    assert _order(skill_db, game_mode="4")["population"]["games"] == 3


def test_split_is_unchanged_by_the_population(skill_db):
    # Scenario 111.
    for i in range(VERDICT_FLOOR):
        _play(skill_db, i + 1, ME, (Q, W))
        _play(skill_db, i + 50, ME, (W, Q), won=False)
    skill_db.commit()
    before = _order(skill_db)["split"]
    _population(skill_db)
    after = _order(skill_db)["split"]
    assert before == after and set(after["wins"]) == {"games", "opening", "first_maxed"}


def test_no_account_has_no_comparison(empty_db_path):
    out = TestClient(app).get("/api/hero-skill-order", params={"hero_id": WRAITH}).json()
    assert (out["games"], out["population"], out["timing"]) == (0, None, [])
    assert out["path"]["paths"] == []
