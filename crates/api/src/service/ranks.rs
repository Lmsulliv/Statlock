//! Rank tiers, rank systems and ranked seasons.
//!
//! The same badge names different ranks in the two systems (55 is Ritualist 5 in the
//! legacy one and Mystic 5 in the seasonal one), so a badge is only ever named together
//! with its system.

use std::collections::BTreeMap;

use chrono::{DateTime, TimeDelta, Utc};
use serde::Serialize;
use tracker::time::parse_instant;

use super::scoping::{drop_account_settings, eras_with_ends, with_window};
use crate::queries::{RankTier, Season};
use crate::scope::Scope;
use crate::{Ctx, Result, queries};

const RANK_ART_BASE: &str = "https://assets-bucket.deadlock-api.com/assets-api-res/images/ranks";
const SEASONAL: &str = "seasonal";
const LEGACY: &str = "legacy";

/// The badge art of a tier. Each system has its own on the CDN (api-findings, spike 15),
/// and the URL follows from (system, tier), so it isn't stored.
pub fn rank_badge_url(tier: i64, rank_system: &str) -> String {
    if rank_system == SEASONAL {
        format!("{RANK_ART_BASE}/rank{tier:02}_lg.png")
    } else {
        format!("{RANK_ART_BASE}/rank{tier}/badge_lg.png")
    }
}

/// A badge as a rank people recognize, in one rank system.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rank {
    pub badge: i64,
    pub tier: i64,
    pub subtier: i64,
    pub name: Option<String>,
    pub color: Option<String>,
    pub badge_url: String,
    pub rank_system: String,
}

fn find_tier<'a>(tiers: &'a [RankTier], rank_system: &str, badge: i64) -> Option<&'a RankTier> {
    tiers.iter().find(|row| row.rank_system == rank_system && row.tier == badge.div_euclid(10))
}

/// The name of the tier a badge is in.
pub fn badge_tier_name(tiers: &[RankTier], rank_system: &str, badge: i64) -> Option<String> {
    find_tier(tiers, rank_system, badge).map(|row| row.name.clone())
}

pub fn resolve_badge(badge: i64, rank_system: &str, tiers: &[RankTier]) -> Rank {
    let row = find_tier(tiers, rank_system, badge);
    let tier = badge.div_euclid(10);
    Rank {
        badge,
        tier,
        subtier: badge.rem_euclid(10),
        name: row.map(|r| r.name.clone()),
        color: row.and_then(|r| r.color.clone()),
        badge_url: rank_badge_url(tier, rank_system),
        rank_system: rank_system.to_string(),
    }
}

/// Where the season an instant falls in is in the list, or None before the first one.
/// The ONLY code that interprets season dates. `seasons` is ordered oldest first.
fn season_index(seasons: &[Season], at: DateTime<Utc>) -> Result<Option<usize>> {
    let mut found = None;
    for (i, season) in seasons.iter().enumerate() {
        if parse_instant(&season.started_at)? > at {
            break;
        }
        found = Some(i);
    }
    Ok(found)
}

pub fn season_for(seasons: &[Season], at: DateTime<Utc>) -> Result<Option<&Season>> {
    Ok(season_index(seasons, at)?.map(|i| &seasons[i]))
}

/// The seasons from the one `first` falls in to the one `last` falls in, oldest first.
/// No `first`, or one before every season, means from the start.
pub fn seasons_between(seasons: &[Season], first: Option<DateTime<Utc>>, last: DateTime<Utc>) -> Result<&[Season]> {
    let Some(end) = season_index(seasons, last)? else { return Ok(&[]) };
    let start = match first {
        Some(at) => season_index(seasons, at)?.unwrap_or(0),
        None => 0,
    };
    Ok(seasons.get(start..=end).unwrap_or_default())
}

/// The seasons that whole eras overlap, oldest first; None is all time.
pub fn seasons_of_eras(ctx: &Ctx<'_>, era_ids: Option<&[i64]>) -> Result<Vec<Season>> {
    let seasons = queries::list_ranked_seasons(ctx.conn)?;
    let Some(era_ids) = era_ids else {
        return Ok(seasons_between(&seasons, None, ctx.now)?.to_vec());
    };
    let mut covered = Vec::new();
    for era in eras_with_ends(ctx, era_ids)? {
        let last = match &era.ended_at {
            // An era ends the instant the next begins, so that instant isn't part of it.
            Some(end) => parse_instant(end)? - TimeDelta::microseconds(1),
            None => ctx.now,
        };
        covered.extend_from_slice(seasons_between(&seasons, Some(parse_instant(&era.started_at)?), last)?);
    }
    Ok(covered)
}

/// A tier's name, and what an older ladder called it until `renamed_at`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TierName {
    pub name: Option<String>,
    pub earlier_name: Option<String>,
    pub renamed_at: Option<String>,
}

/// The tier names for games played over the covered seasons (oldest first). The newest
/// ladder gives the name. With no season covered, the current ladder does.
pub fn tier_names(ctx: &Ctx<'_>, covered: &[Season]) -> Result<BTreeMap<i64, TierName>> {
    let seasons = queries::list_ranked_seasons(ctx.conn)?;
    let covered = if covered.is_empty() { seasons_between(&seasons, Some(ctx.now), ctx.now)? } else { covered };
    let (Some(oldest), Some(newest)) = (covered.first(), covered.last()) else { return Ok(BTreeMap::new()) };
    let renamed_at = seasons.iter().find(|s| s.rank_system == newest.rank_system).map(|s| s.started_at.clone());

    let tiers = queries::list_ranks(ctx.conn)?;
    let ladder = |system: &str| -> BTreeMap<i64, String> {
        tiers.iter().filter(|r| r.rank_system == system).map(|r| (r.tier, r.name.clone())).collect()
    };
    let mut earlier = ladder(&oldest.rank_system);
    Ok(ladder(&newest.rank_system)
        .into_iter()
        .map(|(tier, name)| {
            let earlier_name = earlier.remove(&tier).filter(|old| *old != name);
            let renamed_at = earlier_name.as_ref().and(renamed_at.clone());
            (tier, TierName { name: Some(name), earlier_name, renamed_at })
        })
        .collect())
}

/// One rank of an account over time, named in the system of its own season.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RankPoint {
    pub match_id: i64,
    pub start_time: String,
    #[serde(flatten)]
    pub rank: Rank,
    /// The season's slug.
    pub season: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SeasonEntry {
    #[serde(flatten)]
    pub season: Season,
    pub is_current: bool,
    /// The season's highest rank, the first time it was reached. None without games, and
    /// always for the legacy period, which isn't a selectable season.
    pub peak: Option<RankPoint>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RankTimeline {
    /// Oldest first. Ranks from before the first season are left out: no system names them.
    pub mmr_series: Vec<RankPoint>,
    /// The seasons that have started, newest first.
    pub seasons: Vec<SeasonEntry>,
    pub current_rank: Option<RankPoint>,
}

/// The rank-over-time block of the overview and the player profile.
pub fn rank_timeline(ctx: &Ctx<'_>, account_id: i64) -> Result<RankTimeline> {
    let seasons = queries::list_ranked_seasons(ctx.conn)?;
    let tiers = queries::list_ranks(ctx.conn)?;
    let mut series = Vec::new();
    for row in queries::mmr_series(ctx.conn, account_id)? {
        if let Some(season) = season_for(&seasons, parse_instant(&row.start_time)?)? {
            series.push(RankPoint {
                match_id: row.match_id,
                start_time: row.start_time,
                rank: resolve_badge(row.badge, &season.rank_system, &tiers),
                season: season.slug.clone(),
            });
        }
    }
    let started = season_index(&seasons, ctx.now)?.map_or(0, |current| current + 1);
    let entries = seasons[..started]
        .iter()
        .enumerate()
        .rev()
        .map(|(i, season)| SeasonEntry {
            season: season.clone(),
            is_current: i + 1 == started,
            peak: season_peak(season, &series),
        })
        .collect();
    Ok(RankTimeline { current_rank: series.last().cloned(), mmr_series: series, seasons: entries })
}

fn season_peak(season: &Season, series: &[RankPoint]) -> Option<RankPoint> {
    if season.rank_system != SEASONAL {
        return None;
    }
    let mut peak: Option<&RankPoint> = None;
    // Badge 0 is a calibration game, which has no rank yet.
    for point in series.iter().filter(|p| p.season == season.slug && p.rank.badge > 0) {
        if peak.is_none_or(|best| point.rank.badge > best.rank.badge) {
            peak = Some(point);
        }
    }
    peak.cloned()
}

/// The account's latest rank.
pub fn current_rank(ctx: &Ctx<'_>, account_id: Option<i64>) -> Result<Option<RankPoint>> {
    match account_id {
        Some(account_id) => Ok(rank_timeline(ctx, account_id)?.current_rank),
        None => Ok(None),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RankOption {
    pub tier: i64,
    #[serde(flatten)]
    pub name: TierName,
    pub color: Option<String>,
    pub badge_url: String,
}

/// The tiers for the rank selector, named for the eras the scope's baselines cover. One
/// entry per tier, because the badge filter only partitions cleanly by decade. The colors
/// are the same in both ladders, and the art is the legacy set the selector always used.
pub fn ranks(ctx: &Ctx<'_>, scope: &Scope) -> Result<Vec<RankOption>> {
    let scope = with_window(ctx, drop_account_settings(scope).0)?;
    let names = tier_names(ctx, &seasons_of_eras(ctx, scope.baseline_era_ids())?)?;
    let colors: BTreeMap<i64, Option<String>> =
        queries::list_ranks(ctx.conn)?.into_iter().map(|r| (r.tier, r.color)).collect();
    Ok(names
        .into_iter()
        .map(|(tier, name)| RankOption {
            tier,
            name,
            color: colors.get(&tier).cloned().flatten(),
            badge_url: rank_badge_url(tier, LEGACY),
        })
        .collect())
}
