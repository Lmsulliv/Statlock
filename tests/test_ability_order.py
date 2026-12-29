"""Pure skill-order aggregation (stats.ability_order): opening sequence, first-
maxed ability, and the wins/losses split gating. No DB/HTTP, no verdict math."""
from stats import BASELINE_FLOOR, VERDICT_FLOOR
from stats.ability_order import (
    COMMON_SHARE, Game, PathGame, ability_timings, enough_players, path_summary, summarize,
)

# Ability ids used across the games.
Q, W, E, R = 1, 2, 3, 4


def _game(won, points):
    return Game(won=won, points=tuple(points))


def _maxed_seq(first, *rest):
    """A full game: `first` reaches level 4 (maxed first), the rest fill in."""
    return [first, first, first, first, *rest]


def test_modal_opening_is_most_common_first_four():
    games = [
        _game(True, [Q, W, Q, E, R]),
        _game(False, [Q, W, Q, E, W]),   # same opening Q W Q E
        _game(True, [W, Q, W, E, R]),    # different opening
    ]
    out = summarize(games)
    assert out["opening"]["sequence"] == [Q, W, Q, E]
    assert out["opening"]["games"] == 2 and out["opening"]["considered"] == 3


def test_first_maxed_is_ability_reaching_level_four_first():
    games = [_game(True, _maxed_seq(Q, W, E, R)),      # Q maxed first
             _game(True, _maxed_seq(Q, W, E, R)),
             _game(False, _maxed_seq(W, Q, E, R))]     # W maxed first
    out = summarize(games)
    assert out["first_maxed"]["ability_id"] == Q
    assert out["first_maxed"]["games"] == 2 and out["first_maxed"]["considered"] == 3


def test_split_hidden_below_floor_on_either_side():
    # Plenty of wins, but only one loss -> the split must stay hidden.
    games = [_game(True, [Q, W, E, R]) for _ in range(VERDICT_FLOOR + 2)]
    games.append(_game(False, [W, Q, E, R]))
    out = summarize(games)
    assert out["split"] is None
    assert out["games"] == VERDICT_FLOOR + 3        # overall still reported


def test_split_shown_when_each_side_meets_floor():
    games = ([_game(True, [Q, W, E, R]) for _ in range(VERDICT_FLOOR)]
             + [_game(False, [W, Q, E, R]) for _ in range(VERDICT_FLOOR)])
    out = summarize(games)
    assert out["split"] is not None
    assert out["split"]["wins"]["opening"]["sequence"] == [Q, W, E, R]
    assert out["split"]["losses"]["opening"]["sequence"] == [W, Q, E, R]
    assert out["split"]["wins"]["games"] == VERDICT_FLOOR


def test_tolerates_short_game_and_more_than_four_abilities():
    games = [
        _game(True, [Q, W]),                       # short: no full opening, none maxed
        _game(True, _maxed_seq(Q, W, E, R, 5, 6)), # 6 distinct abilities, Q maxed first
    ]
    out = summarize(games)
    # Only the second game qualifies for either fact.
    assert out["opening"]["considered"] == 1 and out["opening"]["sequence"] == [Q, Q, Q, Q]
    assert out["first_maxed"]["considered"] == 1 and out["first_maxed"]["ability_id"] == Q
    assert out["games"] == 2


def test_empty_games_yields_nulls():
    out = summarize([])
    assert out["games"] == 0
    assert out["opening"] is None and out["first_maxed"] is None and out["split"] is None


# ── Ability paths (slice 3.5; scenarios 104-109 in docs/presentation-spec.md) ──

def _path_game(*maxed, player=1, start=100, step=100, times=None):
    """A game that maxes the given abilities in order, `step` seconds apart. Every
    ability is unlocked at 0 and gets its middle points just before it is maxed.
    `times` overrides when each is maxed."""
    times = times or [start + i * step for i in range(len(maxed))]
    points = [(a, 0) for a in (Q, W, E, R)]
    for ability, at in zip(maxed, times):
        points += [(ability, None if at is None else at - 1)] * 2 + [(ability, at)]
    return PathGame(account_id=player, points=tuple(points))


def test_a_path_is_the_first_two_maxed_in_order():
    out = path_summary([
        _path_game(Q, W, E, R, player=1),
        _path_game(Q, W, R, player=2),           # same path, another third
        _path_game(Q, W, player=2),              # same path, no third
        _path_game(W, Q, E, player=3),           # the other order is another path
        _path_game(Q, player=4),                 # one maxed: no path
        PathGame(account_id=5, points=((Q, 0),)),
    ])
    assert (out["games"], out["qualifying"], out["too_short"], out["order_unknown"]) == (6, 4, 2, 0)
    assert out["players"] == 3                   # only players with a path
    top, other = out["paths"]
    assert (top["abilities"], top["games"], top["players"], top["share"]) == ([Q, W], 3, 2, 0.75)
    assert top["third"] == {"ability_id": E, "games": 1, "considered": 2}
    assert (other["abilities"], other["games"]) == ([W, Q], 1)


def test_clear_most_common_path():
    # Scenario 104: exactly at the line still counts as common.
    games = [_path_game(Q, W, player=i) for i in range(25)]
    others = [(a, b) for a in (Q, W, E, R) for b in (Q, W, E, R) if a != b and (a, b) != (Q, W)]
    games += [_path_game(*others[i % len(others)], player=100 + i) for i in range(75)]
    out = path_summary(games)
    assert out["paths"][0]["share"] == COMMON_SHARE and out["has_common"] is True
    assert len(out["paths"]) == 3                # the rest are left out


def test_no_common_path_still_lists_the_most_frequent():
    # Scenario 105.
    pairs = [(a, b) for a in (Q, W, E, R) for b in (Q, W, E, R) if a != b]
    out = path_summary([_path_game(*pair, player=i) for i, pair in enumerate(pairs * 3)])
    assert out["has_common"] is False
    assert [p["games"] for p in out["paths"]] == [3, 3, 3]


def test_same_second_maxes_count_toward_no_path():
    # Scenario 106: the first two tie, or the second ties the third.
    out = path_summary([
        _path_game(Q, W, E, times=[100, 100, 200]),
        _path_game(Q, W, E, times=[100, 200, 200]),
        _path_game(Q, W, times=[100, None]),     # a missing time is no order either
        _path_game(Q, W, E),
    ])
    assert (out["qualifying"], out["order_unknown"], out["too_short"]) == (1, 3, 0)


def test_a_tie_that_leaves_the_path_clear_still_counts():
    # Scenario 106. Third and fourth tie: the path is known, the third is not.
    out = path_summary([_path_game(Q, W, E, R, times=[100, 200, 300, 300])])
    assert (out["qualifying"], out["order_unknown"]) == (1, 0)
    assert out["paths"][0]["third"] is None
    # Points banked in one second for different abilities don't blur when Q is maxed,
    # whichever way the ordinal happened to break the tie.
    banked = [(Q, 0), (Q, 50), (W, 50), (Q, 50), (W, 60), (W, 60), (Q, 90), (W, 90 + 5)]
    flipped = [(Q, 0), (W, 50), (Q, 50), (Q, 50), (W, 60), (W, 60), (Q, 90), (W, 90 + 5)]
    for points in (banked, flipped):
        out = path_summary([PathGame(account_id=1, points=tuple(points))])
        assert out["paths"][0]["abilities"] == [Q, W]


def test_equal_paths_list_the_one_with_more_players_first():
    games = ([_path_game(W, Q, player=i) for i in range(1, 5)]
             + [_path_game(Q, W, player=9) for _ in range(4)])
    assert [p["players"] for p in path_summary(games)["paths"]] == [4, 1]


def test_anonymized_players_add_games_but_no_player():
    out = path_summary([_path_game(Q, W, player=0), _path_game(Q, W, player=None),
                        _path_game(Q, W, player=3)])
    assert (out["qualifying"], out["players"], out["unidentified_games"]) == (3, 1, 2)


def test_the_population_floor_counts_players():
    # Scenario 107.
    assert enough_players(BASELINE_FLOOR) and not enough_players(BASELINE_FLOOR - 1)


def test_no_games_has_no_path():
    out = path_summary([])
    assert (out["games"], out["qualifying"], out["paths"], out["has_common"]) == (0, 0, [], False)


def test_timing_is_the_median_and_covers_only_games_that_got_there():
    games = [_path_game(Q, W, start=s) for s in (100, 200, 900)] + [_path_game(Q, start=300)]
    out = ability_timings(games, floor=3)
    assert out[Q]["maxed"] == {"median_s": 250.0, "games": 4}
    assert out[W]["maxed"] == {"median_s": 300.0, "games": 3}
    assert out[Q]["unlocked"] == {"median_s": 0.0, "games": 4}
    assert out[E]["maxed"] == {"median_s": None, "games": 0}


def test_timing_below_the_floor_is_unknown_but_keeps_its_count():
    out = ability_timings([_path_game(Q, W), _path_game(Q, W)], floor=3)
    assert out[Q]["maxed"] == {"median_s": None, "games": 2}


def test_timing_leaves_out_a_point_with_no_time():
    out = ability_timings([_path_game(Q, W, times=[100, None]), _path_game(Q, W)], floor=1)
    assert out[W]["maxed"]["games"] == 1
