"""Spike 16: can hero-stats supply the buy-rate denominator? (slice 3.1)

A buy rate is (matches where the hero bought the item) / (matches the hero
played). The numerator, item-stats, is fetched per decade bracket with
min/max_average_badge. This checks whether ONE hero-stats?bucket=avg_badge call,
summed into decades, gives the same per-hero totals as hero-stats called with
that same badge filter.

Decision rule, fixed before running: use the bucketed call only if every bracket
agrees within 1% for every hero with at least 1,000 games; otherwise make one
call per bracket.

15 requests, spaced by _api.get. Run with the ingest worker stopped: the two keep
separate rate-limit stamps. Re-analyse saved bodies with --offline.

    python spikes/16_hero_totals.py [--offline]
"""
import json
import sys
from collections import defaultdict
from urllib.parse import urlencode

from _api import OUT, get, save_raw

BASE = "https://api.deadlock-api.com"
ERA_11 = {"min_unix_timestamp": 1780531200, "max_unix_timestamp": 1781136000}
ALL_TIME = {"min_unix_timestamp": 0, "max_unix_timestamp": 1781136000}
DECADES = [(t * 10, t * 10 + 9) for t in range(1, 11)] + [(110, 116)]   # 0-9 is empty
MIN_GAMES = 1000
TOLERANCE = 0.01


def url(endpoint: str, **params) -> str:
    return f"{BASE}/v1/analytics/{endpoint}?{urlencode({**params, 'game_mode': 'normal'})}"


def requests() -> dict[str, str]:
    calls = {
        "16_openapi.json": f"{BASE}/openapi.json",
        "16_hero_bucketed.json": url("hero-stats", bucket="avg_badge", **ERA_11),
    }
    for low, high in DECADES:
        calls[f"16_hero_{low}.json"] = url(
            "hero-stats", min_average_badge=low, max_average_badge=high, **ERA_11)
    calls["16_hero_bucketed_all_time.json"] = url("hero-stats", bucket="avg_badge", **ALL_TIME)
    calls["16_counter_all_lanes.json"] = url(
        "hero-counter-stats", min_average_badge=60, max_average_badge=69,
        same_lane_filter="false", **ERA_11)
    return calls


def fetch() -> None:
    for name, target in requests().items():
        status, body = get(target)
        print(f"  HTTP {status}")
        save_raw(name if status == 200 else f"{name}.http{status}", body)
        if status == 429:
            sys.exit("rate limited: stopping")


def load(name: str):
    path = OUT / name
    return json.loads(path.read_text(encoding="utf-8")) if path.exists() else None


def compare() -> None:
    bucketed: dict[tuple[int, int], int] = defaultdict(int)
    for row in load("16_hero_bucketed.json"):
        bucketed[(min(row["bucket"] // 10 * 10, 110), row["hero_id"])] += row["matches"]
    worst_overall = 0.0
    print("bracket | bracketed | bucketed | ratio | worst hero diff")
    for low, _high in DECADES:
        rows = load(f"16_hero_{low}.json")
        if rows is None:
            print(f"{low}: no data")
            continue
        totals = {r["hero_id"]: r["matches"] for r in rows}
        diffs = [abs(bucketed[(low, h)] / n - 1) for h, n in totals.items() if n >= MIN_GAMES]
        worst = max(diffs, default=0.0)
        worst_overall = max(worst_overall, worst)
        summed = sum(n for (b, _h), n in bucketed.items() if b == low)
        filtered = sum(totals.values())
        print(f"{low:>7} | {filtered:>9} | {summed:>8} | {summed / filtered:.4f} | {worst:.4f}")
    verdict = "BUCKETED" if worst_overall <= TOLERANCE else "PER BRACKET"
    print(f"worst diff {worst_overall:.4f} -> {verdict}")


if __name__ == "__main__":
    if "--offline" not in sys.argv:
        fetch()
    compare()
