"""Item statistics (docs/data-model.md, "Buy rate: the denominator")."""
from stats import BASELINE_FLOOR, wilson_interval

# Whether a hero can be placed in an item's buy-rate ranking, and if not, why.
RANK_RANKED = "ranked"
RANK_TOO_FEW_GAMES = "too_few_games"
RANK_FEW_PURCHASES = "few_purchases"

# The popular-items rule (docs/data-model.md, "Popular items bought less often").
POPULAR_SHARE = 0.4          # bought in at least this share of the hero's baseline games
CLEARLY_LESS_RATIO = 0.5     # the player's rate is at most this share of the population's
# Below 6 games even a never-bought item at POPULAR_SHARE has a 95% interval reaching
# past it, so nothing could be listed and an empty list would mean nothing.
MIN_GAMES_TO_COMPARE = 10


def buy_rate(buyers: int | None, games: int) -> float | None:
    """Share of a hero's games in which an item was bought.

    None when it can't be known: no games, or buyers unknown (the API leaves out
    pairs under 20 matches, which is not the same as zero). Capped at 1 because the
    two counts come from separate calls that may have been made on different days.
    """
    if buyers is None or games <= 0:
        return None
    return min(buyers / games, 1.0)


def rank_status(buyers: int | None, games: int) -> str:
    """Whether a hero's population buy rate is solid enough to rank.

    The game count is checked first: under BASELINE_FLOOR games the rate would be
    mostly noise, whatever the number of buyers. Unknown buyers mean "too rare to be
    reported", which must never be ranked as 0%.
    """
    if games < BASELINE_FLOOR:
        return RANK_TOO_FEW_GAMES
    if buyers is None:
        return RANK_FEW_PURCHASES
    return RANK_RANKED


def coverage_share(games_used: int, games_in_scope: int) -> float | None:
    """Share of the scope's games that a population figure rests on; None with none."""
    return games_used / games_in_scope if games_in_scope > 0 else None


def is_popular(population_rate: float | None) -> bool:
    """Whether a hero's players buy an item often enough to call it popular."""
    return population_rate is not None and population_rate >= POPULAR_SHARE


def games_to_compare(games: int) -> int:
    """How many more games on a hero before its popular items can be compared."""
    return max(0, MIN_GAMES_TO_COMPARE - games)


def bought_clearly_less(buyers: int, games: int, population_rate: float) -> bool:
    """Whether a player buys an item clearly less often than the population does.

    Two conditions, because they rule out different things. The 95% interval must lie
    wholly below the population rate, so chance doesn't explain the gap. The player's own
    rate must also be at most CLEARLY_LESS_RATIO of it, so that with many games a small
    but certain gap isn't listed.
    """
    if games_to_compare(games) > 0:
        return False
    _, high = wilson_interval(buyers, games)
    return high < population_rate and buyers / games <= CLEARLY_LESS_RATIO * population_rate
