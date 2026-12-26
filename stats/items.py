"""Item statistics (docs/data-model.md, "Buy rate: the denominator")."""
from stats import BASELINE_FLOOR

# Whether a hero can be placed in an item's buy-rate ranking, and if not, why.
RANK_RANKED = "ranked"
RANK_TOO_FEW_GAMES = "too_few_games"
RANK_FEW_PURCHASES = "few_purchases"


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
