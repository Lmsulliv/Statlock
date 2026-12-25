"""The across-all-your-heroes block and games_needed (presentation-spec acceptance
scenarios 56-62; the rendered half is in AcrossHeroes.test.tsx).

Uses test_habits' small world. A game here is described by its death times, so
`deaths` and the kill_events rows always agree unless a test breaks that on purpose.
"""
import pytest
from fastapi.testclient import TestClient

from api.app import app
from stats import (
    BASELINE_FLOOR,
    VERDICT_CLEAR_STRENGTH,
    VERDICT_CLEAR_WEAKNESS,
    VERDICT_FLOOR,
    VERDICT_NOT_ENOUGH_DATA,
    VERDICT_REASON_NO_COMPARISON,
    VERDICT_REASON_THIN_BASELINE,
    wilson_interval,
)
from stats.laning import LANE_END_S
from tests.test_habits import (
    ENEMY_HERO,
    FIELD,
    HAZE,
    IVY,
    ME,
    WHEN,
    digest,
    world,  # noqa: F401  (the fixture)
)

WRAITH, ABRAMS = 10, 11
EARLY, LATE = 300, 900
ROUND = 1e-4


@pytest.fixture(autouse=True)
def _more_heroes(world):
    """The four-hero player needs two more heroes than the shared world has."""
    for hid, name in ((WRAITH, "Wraith"), (ABRAMS, "Abrams")):
        world.conn.execute("INSERT INTO heroes(hero_id, name, fetched_at) VALUES (?, ?, ?)",
                           (hid, name, WHEN))
    world.conn.commit()


def play(world, hero, *times, account=ME, deaths=None, duration=1800, net_worth=30000):
    """One analyzed game with a death at each of `times`; returns its match id.
    `deaths` overrides the recorded total, to make the death records incomplete."""
    mid = world.match(hero, account=account, net_worth=net_worth,
                      deaths=len(times) if deaths is None else deaths)
    world.conn.execute("UPDATE matches SET duration_s = ? WHERE match_id = ?", (duration, mid))
    for t in times:
        world.conn.execute("INSERT INTO kill_events(match_id, game_time_s, victim_slot,"
                           " killer_slot) VALUES (?, ?, 1, 2)", (mid, t))
    world.conn.commit()
    return mid


def summary_game(world, match_id, hero):
    """A game known only from match history: deaths, but no death times."""
    world.conn.execute(
        "INSERT INTO account_match_summaries(account_id, match_id, hero_id, start_time,"
        " game_mode, won, deaths, net_worth, duration_s, fetched_at)"
        " VALUES (?, ?, ?, ?, '1', 0, 4, 30000, 1800, ?)", (ME, match_id, hero, WHEN, WHEN))
    world.conn.commit()


def field_games(world, hero, early, late):
    for i in range(early + late):
        play(world, hero, EARLY if i < early else LATE, account=FIELD)


def six_games_on_four_heroes(world):
    """3 + 1 + 1 + 1 games; 4 of the 6 have an early death."""
    play(world, HAZE, EARLY)
    play(world, HAZE, EARLY, 400, LATE)
    play(world, HAZE, LATE)
    play(world, IVY, EARLY)
    play(world, WRAITH, EARLY)
    play(world, ABRAMS)


def block(**params):
    return digest(**params)["across_heroes"]


def early(**params):
    return block(**params)["early_deaths"]


def get(path, **params):
    return TestClient(app).get(path, params=params).json()


# ── Scenario 56: a few games on many heroes ──────────────────────────────────

def test_six_games_on_four_heroes_are_pooled(world):
    field_games(world, HAZE, early=20, late=10)
    field_games(world, IVY, early=10, late=10)
    six_games_on_four_heroes(world)

    got = block()
    assert (got["games"], got["heroes"], got["provisional"]) == (6, 4, False)

    [overall] = [r for r in get("/api/performance")["rows"] if r["scope"] == "overall"]
    rows = {m["key"]: m for m in overall["metrics"]}
    assert got["metrics"] == [rows["deaths"], rows["net_worth_per_min"]]
    for metric in got["metrics"]:
        assert metric["games"] == 6 and metric["baseline_games"] == 50
        assert metric["ci_low"] is not None and metric["ci_high"] is not None

    low, high = wilson_interval(4, 6)
    share = got["early_deaths"]
    assert (share["games"], share["games_with"]) == (6, 4)
    assert share["rate"] == pytest.approx(4 / 6, abs=ROUND)
    assert (share["ci_low"], share["ci_high"]) == (
        pytest.approx(low, abs=ROUND), pytest.approx(high, abs=ROUND))
    assert (share["baseline_rate"], share["baseline_games"]) == (0.6, 50)
    assert share["games_needed"] == 0


def test_a_player_with_no_games_has_no_block(world):
    field_games(world, HAZE, early=1, late=0)
    assert block() is None


def test_no_account_has_no_block(world):
    world.conn.execute("DELETE FROM user_accounts")
    world.conn.execute("DELETE FROM tracked_accounts")
    world.conn.commit()
    assert block() is None


# ── Scenario 57: what the share counts, and against whom ─────────────────────

def test_a_game_counts_once_and_the_mark_itself_counts(world):
    play(world, HAZE, 100, 200, 300)
    play(world, IVY, LANE_END_S)
    play(world, WRAITH, LANE_END_S + 1)
    assert (early()["games_with"], early()["games"]) == (2, 3)


def test_someone_elses_early_death_is_not_mine(world):
    mid = play(world, HAZE)
    world.conn.execute("INSERT INTO kill_events(match_id, game_time_s, victim_slot,"
                       " killer_slot) VALUES (?, ?, 2, 1)", (mid, EARLY))
    world.conn.commit()
    assert early()["games_with"] == 0


def test_the_baseline_is_the_field_on_the_same_heroes_at_the_same_scope(world):
    field_games(world, HAZE, early=10, late=30)
    field_games(world, ENEMY_HERO, early=40, late=0)       # a hero I never played
    for _ in range(10):                                    # another rank bracket
        mid = play(world, HAZE, EARLY, account=FIELD)
        world.conn.execute("UPDATE matches SET average_badge_team0 = 90,"
                           " average_badge_team1 = 90 WHERE match_id = ?", (mid,))
    world.conn.commit()
    play(world, HAZE, EARLY)

    narrow = early(badge_min=50, badge_max=59)
    assert (narrow["baseline_rate"], narrow["baseline_games"]) == (0.25, 40)
    assert (early()["baseline_rate"], early()["baseline_games"]) == (0.4, 50)


@pytest.mark.parametrize("my_death, field_early, verdict", [
    (LATE, 27, VERDICT_CLEAR_STRENGTH),      # I never die early, the field nearly always
    (EARLY, 3, VERDICT_CLEAR_WEAKNESS),
])
def test_fewer_early_deaths_than_the_field_is_the_strength(world, my_death, field_early,
                                                           verdict):
    field_games(world, HAZE, early=field_early, late=BASELINE_FLOOR - field_early)
    for hero in (HAZE, HAZE, HAZE, IVY, WRAITH, ABRAMS):
        play(world, hero, my_death)
    assert early()["verdict"] == verdict
    assert early()["verdict_reason"] is None


def test_a_thin_baseline_gives_no_verdict(world):
    field_games(world, HAZE, early=BASELINE_FLOOR - 1, late=0)
    for hero in (HAZE, HAZE, HAZE, IVY, WRAITH, ABRAMS):
        play(world, hero, LATE)
    share = early()
    assert share["verdict"] == VERDICT_NOT_ENOUGH_DATA
    assert share["verdict_reason"] == VERDICT_REASON_THIN_BASELINE
    assert (share["baseline_rate"], share["baseline_games"]) == (1.0, BASELINE_FLOOR - 1)


# ── Scenario 58: provisional summaries have no death times ───────────────────

def test_all_provisional_games_leave_the_share_absent_not_zero(world):
    field_games(world, HAZE, early=20, late=10)
    for i, hero in enumerate((HAZE, HAZE, HAZE, IVY, WRAITH, ABRAMS)):
        summary_game(world, i + 1, hero)
    got = block()
    assert (got["games"], got["heroes"], got["provisional"]) == (6, 4, True)
    assert got["early_deaths"] is None
    deaths = got["metrics"][0]
    assert (deaths["key"], deaths["games"], deaths["mean"]) == ("deaths", 6, 4)


def test_a_partly_analyzed_history_uses_only_its_analyzed_games(world):
    play(world, HAZE, EARLY)
    play(world, IVY, LATE)
    for i in range(3):
        summary_game(world, i + 1, WRAITH)
    got = block()
    assert (got["games"], got["provisional"]) == (5, True)
    assert (got["early_deaths"]["games"], got["early_deaths"]["games_with"]) == (2, 1)


# ── Scenario 59: games that can't be judged ──────────────────────────────────

@pytest.mark.parametrize("unknown", [
    {"times": (), "deaths": 2},                   # deaths recorded, none of them listed
    {"times": (LATE,), "deaths": 2},              # one is missing: it may have been early
    {"times": (None, LATE)},                      # one has no time
    {"times": (EARLY,), "duration": LANE_END_S - 1},
    {"times": (), "duration": LANE_END_S - 1},
])
def test_an_unknown_game_is_left_out_on_both_sides(world, unknown):
    spec = dict(unknown)
    times = spec.pop("times")
    play(world, HAZE, LATE)
    play(world, HAZE, *times, **spec)
    field_games(world, HAZE, early=1, late=1)
    play(world, HAZE, *times, account=FIELD, **spec)
    share = early()
    assert (share["games"], share["games_with"]) == (1, 0)
    assert (share["baseline_games"], share["baseline_rate"]) == (2, 0.5)


def test_a_known_early_death_counts_even_when_other_records_are_missing(world):
    play(world, HAZE, EARLY, deaths=5)
    assert (early()["games"], early()["games_with"]) == (1, 1)


# ── Scenario 60: enough games on a hero ──────────────────────────────────────

def test_the_block_steps_aside_once_a_hero_reaches_the_floor(world):
    for _ in range(VERDICT_FLOOR - 1):
        play(world, HAZE, EARLY)
    play(world, IVY, EARLY)
    assert block()["games"] == VERDICT_FLOOR
    play(world, HAZE, EARLY)
    assert block() is None


def test_provisional_games_count_toward_the_floor(world):
    for i in range(VERDICT_FLOOR):
        summary_game(world, i + 1, HAZE)
    assert block() is None


def test_plenty_of_data_leaves_the_rest_of_the_digest_in_place(world):
    field_games(world, HAZE, early=5, late=BASELINE_FLOOR - 5)
    for n in range(12):
        play(world, HAZE, *([EARLY] * (6 + n % 2)))
    body = digest()
    assert body["across_heroes"] is None
    assert [e["key"] for e in body["summary"]["work_on"]["entries"]] == ["deaths"]
    assert [g["hero_id"] for g in body["habits"]] == [HAZE]


# ── Scenario 61: how many more games ─────────────────────────────────────────

def needed(rows, hero, key="deaths"):
    [row] = [r for r in rows if r["hero_id"] == hero]
    [metric] = [m for m in row["metrics"] if m["key"] == key]
    return metric["games_needed"]


def test_thin_hero_rows_say_how_many_games_are_missing(world):
    field_games(world, HAZE, early=BASELINE_FLOOR, late=0)     # enough to compare with
    field_games(world, IVY, early=BASELINE_FLOOR - 1, late=0)  # thin; Wraith has none
    for hero in (HAZE, HAZE, IVY, IVY, WRAITH, WRAITH):
        play(world, hero, EARLY)

    rows = get("/api/performance")["rows"]
    assert needed(rows, HAZE) == VERDICT_FLOOR - 2
    assert needed(rows, IVY) is None
    assert needed(rows, WRAITH) is None
    assert needed(rows, None) == 0                             # 6 games pooled

    records = {h["hero_id"]: h["games_needed"] for h in get("/api/hero-records")["heroes"]}
    assert records == dict.fromkeys((HAZE, IVY, WRAITH), VERDICT_FLOOR - 2)


def test_the_count_is_each_metrics_own_sample(world):
    """A summary knows its deaths but not its damage, so the two need different counts."""
    world.field(HAZE, deaths=5, player_damage=100)
    world.mine(HAZE, deaths=[1], player_damage=[90])
    summary_game(world, 1, HAZE)
    rows = get("/api/performance")["rows"]
    assert needed(rows, HAZE, "deaths") == VERDICT_FLOOR - 2
    assert needed(rows, HAZE, "player_damage") == VERDICT_FLOOR - 1


def test_laning_rows_carry_the_count_too(world):
    world.field(HAZE, lane_denies=5)
    world.mine(HAZE, lane_denies=[1, 2])
    assert needed(get("/api/laning"), HAZE, "denies") == VERDICT_FLOOR - 2


# ── Scenario 62: the filters around it ───────────────────────────────────────

def test_selecting_a_hero_leaves_the_block_unchanged(world):
    field_games(world, HAZE, early=20, late=10)
    six_games_on_four_heroes(world)
    assert block(hero_id=IVY) == block()


def test_no_bracket_above_shows_personal_numbers_without_a_baseline(world):
    field_games(world, HAZE, early=20, late=10)
    six_games_on_four_heroes(world)
    plain, above = block(), block(compare_to="bracket-above")
    share = above["early_deaths"]
    for key in ("games", "games_with", "rate", "ci_low", "ci_high"):
        assert share[key] == plain["early_deaths"][key]
    assert (share["baseline_rate"], share["baseline_games"]) == (None, 0)
    assert share["verdict_reason"] == VERDICT_REASON_NO_COMPARISON
    assert share["games_needed"] is None
    assert [m["mean"] for m in above["metrics"]] == [m["mean"] for m in plain["metrics"]]


def test_the_date_window_applies_to_the_share(world):
    play(world, HAZE, EARLY)
    old = play(world, IVY, EARLY)
    world.conn.execute("UPDATE matches SET start_time = '2020-01-01T00:00:00+00:00'"
                       " WHERE match_id = ?", (old,))
    world.conn.execute("UPDATE matches SET start_time = strftime('%Y-%m-%dT%H:%M:%S+00:00',"
                       " 'now') WHERE match_id != ?", (old,))
    world.conn.commit()
    assert early()["games"] == 2
    assert early(date_window="last-30-days")["games"] == 1
