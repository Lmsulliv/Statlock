-- Schema v23: the owner's manual Refresh cooldown clock.
--
-- Why: a signed-in owner can press Refresh (POST /api/accounts/{id}/refresh),
-- which files a discovery_requests row for the daemon (the v20 mailbox; the web
-- process still never calls the external API). Each press costs the daemon one
-- match-history call, so presses need a cooldown. Neither existing column can
-- hold it:
--   * discovery_requests rows are DELETED after the daemon's visit, so the
--     press time doesn't survive;
--   * a failed (non-200) visit never stamps sync_state.last_synced_at, so during
--     an upstream error spell every click would cost another call.
--
-- sync_state.refresh_requested_at: when an owner last pressed Refresh for this
-- account. Written by the WEB process only. NULL = never pressed, so no account
-- starts inside a cooldown. Keyed per account (not per user): co-owners share one
-- budget.
--
-- Purely additive: one ADD COLUMN, no table rebuild.

ALTER TABLE sync_state ADD COLUMN refresh_requested_at TEXT;
