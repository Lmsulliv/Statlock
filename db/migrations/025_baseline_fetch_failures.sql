-- Schema v25: remember which baseline calls failed, so just those are retried.
--
-- One row per failed (era, endpoint, badge bracket, lane variant) call. A later
-- success deletes the row; another failure bumps attempts and pushes
-- next_retry_at out (exponential backoff). Without this, a 504 on one bracket
-- left a hole until the whole era came due again, up to a month later.
CREATE TABLE baseline_fetch_failures (
    era_id        INTEGER NOT NULL,   -- patch_eras.era_id, or 0 = all-time (so no FK)
    endpoint      TEXT NOT NULL,      -- 'hero-counter-stats' | 'item-stats'
    badge_min     INTEGER NOT NULL,   -- lower edge of the decade bracket
    same_lane     INTEGER NOT NULL,   -- 0/1; always 0 for item-stats
    attempts      INTEGER NOT NULL,
    next_retry_at TEXT NOT NULL,      -- ISO 8601 UTC
    PRIMARY KEY (era_id, endpoint, badge_min, same_lane)
);

-- Queue the holes the old code already left: brackets with no rows in an era
-- that is marked refreshed. Badge 0-9 is skipped because the API answers it with
-- a valid empty list. Any other bracket that turns out to be genuinely empty
-- costs one request, then clears itself.
WITH RECURSIVE
    brackets(badge_min) AS (
        SELECT 10 UNION ALL SELECT badge_min + 10 FROM brackets WHERE badge_min < 110
    ),
    calls(endpoint, same_lane) AS (
        VALUES ('hero-counter-stats', 0), ('hero-counter-stats', 1), ('item-stats', 0)
    ),
    latest(snapshot_id) AS (SELECT MAX(snapshot_id) FROM baseline_snapshots),
    present(era_id, endpoint, badge_min, same_lane) AS (
        SELECT DISTINCT era_id, 'hero-counter-stats', badge_min, same_lane
        FROM baseline_hero_matchups WHERE snapshot_id = (SELECT snapshot_id FROM latest)
        UNION ALL
        SELECT DISTINCT era_id, 'item-stats', badge_min, 0
        FROM baseline_hero_item_stats WHERE snapshot_id = (SELECT snapshot_id FROM latest)
    )
INSERT INTO baseline_fetch_failures
    (era_id, endpoint, badge_min, same_lane, attempts, next_retry_at)
SELECT s.era_id, c.endpoint, b.badge_min, c.same_lane, 0, '1970-01-01T00:00:00+00:00'
FROM baseline_refresh_state s CROSS JOIN brackets b CROSS JOIN calls c
WHERE (s.era_id, c.endpoint, b.badge_min, c.same_lane) NOT IN (SELECT * FROM present);
