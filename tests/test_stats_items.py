"""Slice 3.4: the popular-items rule (data-model.md, "Popular items bought less often")."""
import pytest

from stats import wilson_interval
from stats.items import (
    CLEARLY_LESS_RATIO, MIN_GAMES_TO_COMPARE, POPULAR_SHARE, bought_clearly_less,
    games_to_compare, is_popular,
)


def test_popular_starts_at_the_threshold():
    assert is_popular(POPULAR_SHARE)
    assert not is_popular(POPULAR_SHARE - 0.0001)
    assert not is_popular(None)          # unknown is not popular, and not zero either


@pytest.mark.parametrize("games, needed", [(0, 10), (9, 1), (10, 0), (300, 0)])
def test_games_to_compare(games, needed):
    assert MIN_GAMES_TO_COMPARE == 10
    assert games_to_compare(games) == needed


def test_never_bought_is_clearly_less_once_there_are_enough_games():
    assert bought_clearly_less(0, MIN_GAMES_TO_COMPARE, POPULAR_SHARE)
    # No verdict below the minimum, however large the gap looks.
    assert not bought_clearly_less(0, MIN_GAMES_TO_COMPARE - 1, 0.95)
    assert not bought_clearly_less(0, 0, 0.95)


def test_a_gap_the_interval_does_not_rule_out_is_not_listed():
    # 2 of 10 is half of 40%, but its interval reaches past 40%.
    assert 2 / 10 <= CLEARLY_LESS_RATIO * 0.4 and wilson_interval(2, 10)[1] > 0.4
    assert not bought_clearly_less(2, 10, 0.4)


def test_a_certain_but_small_gap_is_not_listed():
    # 400 of 1000 against 50%: chance is ruled out, but the gap is small.
    assert wilson_interval(400, 1000)[1] < 0.5
    assert not bought_clearly_less(400, 1000, 0.5)
    assert bought_clearly_less(250, 1000, 0.5)          # exactly half counts


def test_buying_more_is_never_less():
    assert not bought_clearly_less(100, 100, 0.5)
