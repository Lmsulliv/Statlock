-- Schema v27: refetch the "overall" matchup baselines. No table changes.
--
-- hero-counter-stats defaults to same_lane_filter=true. The overall call left the
-- parameter out, so every same_lane = 0 row stored so far holds same-lane numbers.
-- Queue each stored overall bracket as a due retry rather than waiting up to a month
-- for its era to come due. The old rows stay readable until their replacement lands.
-- OR REPLACE: a call already backing off becomes due now, with a fresh backoff.
INSERT OR REPLACE INTO baseline_fetch_failures
    (era_id, endpoint, badge_min, same_lane, attempts, next_retry_at)
SELECT DISTINCT era_id, 'hero-counter-stats', badge_min, 0, 0, '1970-01-01T00:00:00+00:00'
FROM baseline_hero_matchups
WHERE same_lane = 0
  AND snapshot_id = (SELECT MAX(snapshot_id) FROM baseline_snapshots);
