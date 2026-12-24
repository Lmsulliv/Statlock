"""The scope selector, server-side.

Every analytical query carries the same scope (presentation-spec "scope
selector"): which account, which eras, which rank range, the minimum games to
show a row, and which game mode. Encoding it in one immutable object means the
API and the CLI parse identical inputs into identical queries, so a bookmarked
URL renders the same numbers anywhere (acceptance scenario 4).
"""
from dataclasses import dataclass
from datetime import date, datetime, time, timezone
from typing import Literal

# Full numeric badge range (api-findings: badge = tier*10 + subtier, 0..116).
FULL_BADGE_MIN = 0
FULL_BADGE_MAX = 116

# game_mode is stored as TEXT on matches (ingest/parse.py). "1" = Normal,
# "4" = Street Brawl (docs/api-findings.md). Matchup/item analysis is only
# meaningful for the standard mode, so Normal is the default and Brawl never
# mixes in unless explicitly requested.
GAME_MODE_NORMAL = "1"

DEFAULT_MIN_GAMES = 3

# The date-window presets (presentation-spec "Date window"). The request carries
# only the name; api.service turns it into dates against the clock and the data.
DateWindow = Literal["last-30-days", "last-90-days", "since-return"]
SINCE_RETURN = "since-return"
FIXED_WINDOW_DAYS = {"last-30-days": 30, "last-90-days": 90}

# Who the population baselines describe (presentation-spec "Comparison group").
# None -> the scope's own rank range. The request carries only the name;
# api.service turns it into a bracket from the account's current rank.
CompareTo = Literal["bracket-above"]


@dataclass(frozen=True)
class ResolvedComparison:
    """The bracket above, after the server has looked up the account's rank."""
    badges: tuple[int, int] | None   # None -> there is no bracket to compare with
    reason: str | None = None        # why: 'top_bracket' | 'no_rank' | 'street_brawl'


@dataclass(frozen=True)
class ResolvedWindow:
    """A date window after the server has worked out what it means today."""
    date_from: str | None   # first UTC day included, 'YYYY-MM-DD'; None = no date filter
    date_to: str            # today (UTC); every window runs to now
    # Whole eras the population baselines cover; None -> the all-time baseline.
    baseline_era_ids: tuple[int, ...] | None
    reason: str | None = None   # why date_from is None: 'no_break' | 'untracked'


@dataclass(frozen=True)
class Scope:
    account_id: int | None = None          # None -> resolve to the is_self account
    era_ids: tuple[int, ...] | None = None  # None -> all-time (no era filter)
    badge_min: int = FULL_BADGE_MIN
    badge_max: int = FULL_BADGE_MAX
    min_games: int = DEFAULT_MIN_GAMES
    game_mode: str = GAME_MODE_NORMAL
    in_lane: bool = False                   # True -> restrict to your lane pair
    date_window: DateWindow | None = None   # the preset asked for; None -> any time
    resolved_window: ResolvedWindow | None = None  # filled in by api.service
    compare_to: CompareTo | None = None     # None -> baselines cover the rank range
    resolved_comparison: ResolvedComparison | None = None  # filled in by api.service

    @property
    def date_from(self) -> str | None:
        """First UTC day of the personal date filter, or None for no filter."""
        return self.resolved_window.date_from if self.resolved_window else None

    @property
    def baseline_era_ids(self) -> tuple[int, ...] | None:
        """The eras every population baseline covers; None -> all-time. Without a
        window that is the era selection itself. With one it is each selected era
        the window overlaps, in full: stored baselines exist only per era, and the
        live ones follow the same rule (presentation-spec "Date window")."""
        return self.resolved_window.baseline_era_ids if self.resolved_window else self.era_ids

    @property
    def baseline_badges(self) -> tuple[int, int] | None:
        """The badge range every population baseline covers: the scope's own, or
        the bracket above when comparing upward. None -> no bracket to compare
        with, so no baseline at all. Personal queries never read this."""
        if self.resolved_comparison is not None:
            return self.resolved_comparison.badges
        return self.badge_min, self.badge_max

    @property
    def is_full_badge_range(self) -> bool:
        """Whole ladder selected (see is_full_range)."""
        return is_full_range(self.badge_min, self.badge_max)


def is_full_range(badge_min: int, badge_max: int) -> bool:
    """The whole ladder. When true, the badge predicate is dropped so matches
    with an unknown (NULL) average badge are still counted; a narrower range
    honestly excludes them (we can't claim their bracket)."""
    return badge_min <= FULL_BADGE_MIN and badge_max >= FULL_BADGE_MAX


def parse_era_ids(raw: str | None) -> tuple[int, ...] | None:
    """Parse the era_ids query param. Absent or "all" -> None (all-time).
    Otherwise a comma-separated list of integer era ids."""
    if raw is None:
        return None
    raw = raw.strip()
    if raw == "" or raw.lower() == "all":
        return None
    return tuple(int(part) for part in raw.split(",") if part.strip() != "")


def overlapped_era_ids(eras: list[dict], date_from: str,
                       selected: tuple[int, ...] | None) -> tuple[int, ...] | None:
    """Era ids that a window from `date_from` (UTC day) to now overlaps, limited
    to `selected` when eras are selected. `eras` is ordered by started_at, each
    era ending where the next begins.

    None means all-time: no eras are selected and the window reaches back before
    the first era, where no per-era baseline exists.

    Compared as datetimes, not text: era starts are stored with a "Z" suffix and
    match times with "+00:00", so text comparison breaks on an exact boundary."""
    window_start = datetime.combine(date.fromisoformat(date_from), time.min, timezone.utc)
    starts = [datetime.fromisoformat(era["started_at"]) for era in eras]
    if selected is None and (not starts or window_start < starts[0]):
        return None
    ends = [*starts[1:], None]
    return tuple(
        era["era_id"] for era, end in zip(eras, ends)
        if (end is None or end > window_start)
        and (selected is None or era["era_id"] in selected)
    )


def snap_badge_range(badge_min: int, badge_max: int) -> tuple[int, int]:
    """Snap a requested badge range outward to decade edges so the baseline
    containment predicate (api/queries.py) never splits a decade bracket. The
    brackets are [0,9],[10,19],…,[110,116] (ingest.maintenance.DECADE_BRACKETS);
    rank filtering is therefore decade-granular -- the finest clean partition the
    analytics badge filter supports (api-findings finding 6). Leaves the (0,116)
    full-range sentinel intact (116 -> 119 -> clamped to 116), so
    is_full_badge_range still holds for the whole ladder."""
    return (badge_min // 10) * 10, min((badge_max // 10) * 10 + 9, FULL_BADGE_MAX)


def bracket_above(badge: int) -> tuple[int, int] | None:
    """The decade bracket one above the one `badge` falls in, or None when it is
    already in the top one."""
    floor = (badge // 10 + 1) * 10
    return snap_badge_range(floor, floor) if floor <= FULL_BADGE_MAX else None


def make_scope(
    account_id: int | None = None,
    era_ids: str | None = None,
    badge_min: int = FULL_BADGE_MIN,
    badge_max: int = FULL_BADGE_MAX,
    min_games: int = DEFAULT_MIN_GAMES,
    game_mode: str = GAME_MODE_NORMAL,
    in_lane: bool = False,
    date_window: DateWindow | None = None,
    compare_to: CompareTo | None = None,
) -> Scope:
    """Build a Scope from raw request/CLI values (era_ids as a comma string).
    The badge range is snapped to decade edges (the only entry point that snaps;
    a directly-constructed Scope is taken as-is)."""
    badge_min, badge_max = snap_badge_range(badge_min, badge_max)
    return Scope(
        account_id=account_id,
        era_ids=parse_era_ids(era_ids),
        badge_min=badge_min,
        badge_max=badge_max,
        min_games=min_games,
        game_mode=game_mode,
        in_lane=in_lane,
        date_window=date_window,
        compare_to=compare_to,
    )
