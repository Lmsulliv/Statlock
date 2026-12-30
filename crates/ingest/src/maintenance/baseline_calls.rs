//! One baseline request: its URL, and swapping its rows in when it succeeds.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tracker::http::{BASE_URL, HttpGet, archive_response, rate_limit_wait_s};
use tracker::time::{Clock, to_iso};

use super::after;
use super::baselines::{
    BASELINE_RATE_LIMIT_PAUSE_S, BASELINE_RETRY_BASE_S, BASELINE_RETRY_CAP_S, DECADE_BRACKETS, EraSpan, pause_baselines,
};
use crate::{Result, is_constraint_violation};

/// The analytics endpoints, by the names stored in `baseline_fetch_failures`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Endpoint {
    /// Matchups between two heroes.
    Counter,
    /// Purchases of each item by each hero.
    Item,
    /// Games each hero played.
    Hero,
}

impl Endpoint {
    pub fn name(self) -> &'static str {
        match self {
            Endpoint::Counter => "hero-counter-stats",
            Endpoint::Item => "item-stats",
            Endpoint::Hero => "hero-stats",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [Endpoint::Counter, Endpoint::Item, Endpoint::Hero].into_iter().find(|endpoint| endpoint.name() == name)
    }
}

/// One analytics request within an era span, and the unit of retry.
#[derive(Debug, Clone, Copy)]
pub struct BaselineCall {
    pub span: EraSpan,
    pub endpoint: Endpoint,
    /// Always 0 for hero totals, whose one call covers every bracket.
    pub badge_min: i64,
    /// Matchups between lane opponents only. Always false for the other endpoints.
    pub same_lane: bool,
}

/// What became of one call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallOutcome {
    Stored,
    /// The old rows stay, and a retry is scheduled.
    Failed,
    /// The same, after no response at all.
    Unreachable,
    /// A 429. It says nothing about this call: every baseline call must stop, because
    /// the quota is shared with match-history and pushing on would block discovery.
    RateLimited,
}

impl BaselineCall {
    /// Every call one era span needs: per bracket all matchups, lane matchups and
    /// items, then one call for the hero totals of every bracket.
    pub fn all_for(span: EraSpan) -> Vec<Self> {
        let per_bracket = [(Endpoint::Counter, false), (Endpoint::Counter, true), (Endpoint::Item, false)];
        let mut calls: Vec<Self> = DECADE_BRACKETS
            .iter()
            .flat_map(|&(badge_min, _)| {
                per_bracket.map(|(endpoint, same_lane)| BaselineCall { span, endpoint, badge_min, same_lane })
            })
            .collect();
        calls.push(BaselineCall { span, endpoint: Endpoint::Hero, badge_min: 0, same_lane: false });
        calls
    }

    fn badge_max(&self) -> i64 {
        decade_bracket(self.badge_min).map_or(self.badge_min, |(_, max)| max)
    }

    /// The dates are always sent: without them the API answers for the last 30 days,
    /// which would be stored under an older era's label. `game_mode` takes a name here,
    /// unlike match metadata; the number 1 is a 400 (docs/api-findings.md).
    pub fn url(&self) -> String {
        let endpoint = self.endpoint.name();
        let dates = format!("min_unix_timestamp={}&max_unix_timestamp={}", self.span.min_unix, self.span.max_unix);
        let badges = format!("min_average_badge={}&max_average_badge={}", self.badge_min, self.badge_max());
        let query = match self.endpoint {
            // The API's default for same_lane_filter is true, so it is always sent.
            Endpoint::Counter => format!("{dates}&{badges}&game_mode=normal&same_lane_filter={}", self.same_lane),
            // One row per hero and item, with the hero id in the `bucket` field.
            Endpoint::Item => format!("bucket=hero&{dates}&{badges}&game_mode=normal"),
            // One row per hero and badge. No badge filter: it would drop matches.
            Endpoint::Hero => format!("bucket=avg_badge&{dates}&game_mode=normal"),
        };
        format!("{BASE_URL}/v1/analytics/{endpoint}?{query}")
    }

    fn failure_key(&self) -> (i64, &'static str, i64, bool) {
        (self.span.era_id, self.endpoint.name(), self.badge_min, self.same_lane)
    }

    /// Make the call and, only if it succeeds, swap its rows.
    ///
    /// Nothing is left uncommitted when this returns. The next request waits 5 s or more
    /// for its turn, and an open transaction would hold SQLite's one write lock for all
    /// of it, failing every API write in the meantime.
    pub fn fetch(
        &self,
        conn: &Connection,
        client: &dyn HttpGet,
        snapshot_id: i64,
        clock: &dyn Clock,
    ) -> Result<CallOutcome> {
        let url = self.url();
        let response = client.get(&url);
        let now = clock.now();
        let response = match response {
            Ok(response) => response,
            Err(e) => {
                tracing::warn!("baselines: network error from {url} ({e}); will retry");
                self.record_failure(conn, now)?;
                return Ok(CallOutcome::Unreachable);
            }
        };
        archive_response(conn, &url, response.status, &response.body, &to_iso(now))?;
        if response.status == 429 {
            pause_baselines(conn, rate_limit_wait_s(&response, BASELINE_RATE_LIMIT_PAUSE_S), now)?;
            return Ok(CallOutcome::RateLimited);
        }
        if response.status != 200 {
            tracing::warn!("baselines: HTTP {} from {url}; will retry", response.status);
            self.record_failure(conn, now)?;
            return Ok(CallOutcome::Failed);
        }
        match self.store(conn, snapshot_id, &response.body, &to_iso(now)) {
            Ok(()) => Ok(CallOutcome::Stored),
            // A row the tables refuse is as unusable as a body that does not parse.
            Err(StoreError::Db(e)) if !is_constraint_violation(&e) => Err(e.into()),
            Err(e) => {
                tracing::warn!("baselines: unusable 200 body from {url} ({e}); will retry");
                self.record_failure(conn, now)?;
                Ok(CallOutcome::Failed)
            }
        }
    }

    /// Replace this call's rows and clear its failure, in one transaction, so readers
    /// see either the old rows or the new ones. An empty list is a valid "no data".
    fn store(&self, conn: &Connection, snapshot_id: i64, body: &str, fetched_at: &str) -> StoreResult<()> {
        let tx = conn.unchecked_transaction()?;
        match self.endpoint {
            Endpoint::Counter => self.replace_matchups(&tx, snapshot_id, &parse_rows(body)?, fetched_at)?,
            Endpoint::Item => self.replace_items(&tx, snapshot_id, &parse_rows(body)?, fetched_at)?,
            Endpoint::Hero => self.replace_hero_totals(&tx, snapshot_id, &sum_by_bracket(body)?, fetched_at)?,
        }
        tx.execute(
            "DELETE FROM baseline_fetch_failures
              WHERE era_id = ? AND endpoint = ? AND badge_min = ? AND same_lane = ?",
            self.failure_key(),
        )?;
        tx.commit()?;
        Ok(())
    }

    fn replace_matchups(
        &self,
        conn: &Connection,
        snapshot_id: i64,
        rows: &[CounterRow],
        fetched_at: &str,
    ) -> rusqlite::Result<()> {
        conn.execute(
            "DELETE FROM baseline_hero_matchups
              WHERE snapshot_id = ? AND era_id = ? AND badge_min = ? AND same_lane = ?",
            (snapshot_id, self.span.era_id, self.badge_min, self.same_lane),
        )?;
        let mut insert = conn.prepare_cached(
            "INSERT INTO baseline_hero_matchups
               (snapshot_id, hero_id, enemy_hero_id, era_id, badge_min, badge_max,
                same_lane, wins, matches, fetched_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )?;
        for row in rows {
            insert.execute((
                snapshot_id,
                row.hero_id,
                row.enemy_hero_id,
                self.span.era_id,
                self.badge_min,
                self.badge_max(),
                self.same_lane,
                row.wins,
                row.matches_played,
                fetched_at,
            ))?;
        }
        Ok(())
    }

    fn replace_items(
        &self,
        conn: &Connection,
        snapshot_id: i64,
        rows: &[ItemRow],
        fetched_at: &str,
    ) -> rusqlite::Result<()> {
        conn.execute(
            "DELETE FROM baseline_hero_item_stats WHERE snapshot_id = ? AND era_id = ? AND badge_min = ?",
            (snapshot_id, self.span.era_id, self.badge_min),
        )?;
        let mut insert = conn.prepare_cached(
            "INSERT INTO baseline_hero_item_stats
               (snapshot_id, hero_id, item_id, era_id, badge_min, badge_max,
                wins, matches, avg_purchase_s, fetched_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )?;
        for row in rows {
            insert.execute((
                snapshot_id,
                row.hero_id,
                row.item_id,
                self.span.era_id,
                self.badge_min,
                self.badge_max(),
                row.wins,
                row.matches,
                row.avg_buy_time_s,
                fetched_at,
            ))?;
        }
        Ok(())
    }

    fn replace_hero_totals(
        &self,
        conn: &Connection,
        snapshot_id: i64,
        totals: &HeroTotals,
        fetched_at: &str,
    ) -> rusqlite::Result<()> {
        conn.execute(
            "DELETE FROM baseline_hero_totals WHERE snapshot_id = ? AND era_id = ?",
            (snapshot_id, self.span.era_id),
        )?;
        let mut insert = conn.prepare_cached(
            "INSERT INTO baseline_hero_totals
               (snapshot_id, hero_id, era_id, badge_min, badge_max, wins, matches, fetched_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )?;
        for (&(hero_id, (badge_min, badge_max)), &(wins, matches)) in totals {
            insert.execute((
                snapshot_id,
                hero_id,
                self.span.era_id,
                badge_min,
                badge_max,
                wins,
                matches,
                fetched_at,
            ))?;
        }
        Ok(())
    }

    /// Schedule a retry. Exponential backoff: each failure in a row doubles the wait, up
    /// to a cap, so a query the server can't finish isn't sent over and over.
    fn record_failure(&self, conn: &Connection, now: DateTime<Utc>) -> rusqlite::Result<()> {
        let (era_id, endpoint, badge_min, same_lane) = self.failure_key();
        let earlier: Option<i64> = conn
            .query_row(
                "SELECT attempts FROM baseline_fetch_failures
                  WHERE era_id = ? AND endpoint = ? AND badge_min = ? AND same_lane = ?",
                self.failure_key(),
                |row| row.get(0),
            )
            .optional()?;
        let earlier = earlier.unwrap_or(0);
        let delay_s = (BASELINE_RETRY_BASE_S * 2_f64.powi(earlier.min(30) as i32)).min(BASELINE_RETRY_CAP_S);
        conn.execute(
            "INSERT OR REPLACE INTO baseline_fetch_failures
               (era_id, endpoint, badge_min, same_lane, attempts, next_retry_at)
             VALUES (?, ?, ?, ?, ?, ?)",
            (era_id, endpoint, badge_min, same_lane, earlier + 1, to_iso(after(now, delay_s))),
        )?;
        Ok(())
    }
}

/// Why a 200 was not stored. Only an unusable body is worth a retry later.
#[derive(Debug, thiserror::Error)]
enum StoreError {
    #[error(transparent)]
    Db(#[from] rusqlite::Error),
    #[error("{0}")]
    Body(String),
}

type StoreResult<T> = std::result::Result<T, StoreError>;

#[derive(Deserialize)]
struct CounterRow {
    hero_id: i64,
    enemy_hero_id: i64,
    wins: i64,
    matches_played: i64,
}

#[derive(Deserialize)]
struct ItemRow {
    #[serde(rename = "bucket")]
    hero_id: i64,
    item_id: i64,
    wins: i64,
    matches: i64,
    avg_buy_time_s: Option<f64>,
}

#[derive(Deserialize)]
struct HeroRow {
    hero_id: i64,
    #[serde(rename = "bucket")]
    badge: i64,
    wins: i64,
    matches: i64,
}

type Bracket = (i64, i64);
/// (hero, bracket) -> (wins, matches)
type HeroTotals = BTreeMap<(i64, Bracket), (i64, i64)>;

/// A 200 only says the request succeeded: these endpoints sometimes answer with an
/// empty or truncated body.
fn parse_rows<T: DeserializeOwned>(body: &str) -> StoreResult<Vec<T>> {
    serde_json::from_str(body).map_err(|e| StoreError::Body(e.to_string()))
}

fn decade_bracket(badge: i64) -> Option<Bracket> {
    DECADE_BRACKETS.into_iter().find(|&(min, max)| (min..=max).contains(&badge))
}

fn sum_by_bracket(body: &str) -> StoreResult<HeroTotals> {
    let mut totals = HeroTotals::new();
    for row in parse_rows::<HeroRow>(body)? {
        let bracket = decade_bracket(row.badge)
            .ok_or_else(|| StoreError::Body(format!("badge {} is outside every bracket", row.badge)))?;
        let (wins, matches) = totals.entry((row.hero_id, bracket)).or_default();
        *wins += row.wins;
        *matches += row.matches;
    }
    Ok(totals)
}
