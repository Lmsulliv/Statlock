"""Item statistics (docs/data-model.md, "Buy rate: the denominator")."""


def buy_rate(buyers: int | None, games: int) -> float | None:
    """Share of a hero's games in which an item was bought.

    None when it can't be known: no games, or buyers unknown (the API leaves out
    pairs under 20 matches, which is not the same as zero). Capped at 1 because the
    two counts come from separate calls that may have been made on different days.
    """
    if buyers is None or games <= 0:
        return None
    return min(buyers / games, 1.0)
