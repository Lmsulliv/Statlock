"""Which stats each game mode actually reports.

Some modes send a stat as a placeholder 0 instead of measuring it. Street
Brawl does this for `denies` (docs/api-findings.md, "Street Brawl"). A 0 is a
claim and a NULL is an admission, so ingest stores such a stat as NULL, and the
API flags it as not tracked. This table is the one place both sides read that
from: ingest must not import api, and api must not hard-code its own copy.
"""

STREET_BRAWL = "4"

# game_mode (text, the matches.game_mode convention) -> stats it does not report.
UNREPORTED_STATS: dict[str, frozenset[str]] = {
    STREET_BRAWL: frozenset({"denies"}),
}


def unreported_stats(game_mode) -> frozenset[str]:
    """The stats `game_mode` does not report. Accepts the API's int or the
    stored text form; an unknown or missing mode reports everything."""
    if game_mode is None:
        return frozenset()
    return UNREPORTED_STATS.get(str(game_mode), frozenset())


def reports(game_mode, stat: str) -> bool:
    """True when `game_mode` really measures `stat`."""
    return stat not in unreported_stats(game_mode)
