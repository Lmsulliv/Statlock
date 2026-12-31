//! What the stored matchup and item baselines rest on: which rows make up all-time, and
//! which ranks are missing. Those tables are bare lists that can't carry it.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::items::{RankBracket, cached_buy_rate_brackets, decades, missing_brackets, rank_bracket};
use super::ranks::{seasons_of_eras, tier_names};
use super::scoping::resolve_scope;
use crate::queries;
use crate::queries::items::Bracket;
use crate::queries::stored::{ALL_TIME, StoredEras, matchup_brackets};
use crate::scope::Scope;
use crate::{Ctx, Result};

/// Ranks that are absent but expected, because their call failed or is still to be made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MissingRanks {
    #[serde(flatten)]
    pub bracket: RankBracket,
    /// In how many of the baseline's eras.
    pub eras: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct StoredCoverage {
    /// The scope is all-time, but the rows stored for it have gaps, so it is the sum of the
    /// eras instead.
    pub all_time_from_eras: bool,
    /// Where that sum starts: older games belong to no era.
    pub since: Option<String>,
    /// How many eras are added up. 1 for the all-time rows.
    pub eras: i64,
    pub missing: Vec<MissingRanks>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct BaselineCoverage {
    pub matchups: StoredCoverage,
    pub items: StoredCoverage,
}

pub fn baseline_coverage(ctx: &Ctx<'_>, scope: &Scope) -> Result<BaselineCoverage> {
    let scope = resolve_scope(ctx, scope)?;
    let snapshot = queries::latest_snapshot_id(ctx.conn)?;
    let (Some(snapshot), Some(badges)) = (snapshot, scope.baseline_badges()) else {
        return Ok(BaselineCoverage::default());
    };
    Ok(BaselineCoverage {
        matchups: matchup_coverage(ctx, &scope, snapshot, badges)?,
        items: item_coverage(ctx, &scope, snapshot)?,
    })
}

fn matchup_coverage(ctx: &Ctx<'_>, scope: &Scope, snapshot: i64, badges: (i64, i64)) -> Result<StoredCoverage> {
    let eras = StoredEras::of(ctx.conn, scope)?;
    let stored = matchup_brackets(ctx.conn, snapshot, &eras.candidates(), badges, scope.in_lane)?;
    let era_ids = eras.choose(&[&stored]);
    let failed = queries::items::failed_matchup_calls(ctx.conn, scope.in_lane)?;
    let fetched = queries::items::fetched_baseline_eras(ctx.conn)?;

    let expected = era_ids.iter().flat_map(|era_id| decades(badges).map(move |(low, high)| (*era_id, low, high)));
    let missing = expected
        // The API has no matchups for games without a recorded rank.
        .filter(|(era_id, low, _)| *low >= 10 && !stored.contains(&(*era_id, *low)))
        .filter(|(era_id, low, _)| failed.contains(&(*era_id, *low)) || !fetched.contains(era_id))
        .map(|(era_id, badge_min, badge_max)| Bracket { era_id, badge_min, badge_max });
    described(ctx, scope, &era_ids, missing.collect())
}

fn item_coverage(ctx: &Ctx<'_>, scope: &Scope, snapshot: i64) -> Result<StoredCoverage> {
    let brackets = cached_buy_rate_brackets(ctx, scope, snapshot)?;
    let missing = missing_brackets(ctx, scope, &brackets)?.into_keys().filter(|bracket| bracket.badge_min >= 10);
    described(ctx, scope, &brackets.era_ids, missing.collect())
}

fn described(ctx: &Ctx<'_>, scope: &Scope, era_ids: &[i64], missing: BTreeSet<Bracket>) -> Result<StoredCoverage> {
    let all_time_from_eras = scope.baseline_era_ids().is_none() && era_ids != [ALL_TIME];
    let first_era = queries::list_eras(ctx.conn)?.into_iter().next();
    let names = tier_names(ctx, &seasons_of_eras(ctx, scope.baseline_era_ids())?)?;
    let mut eras_without: BTreeMap<(i64, i64), i64> = BTreeMap::new();
    for bracket in missing {
        *eras_without.entry((bracket.badge_min, bracket.badge_max)).or_default() += 1;
    }
    Ok(StoredCoverage {
        all_time_from_eras,
        since: first_era.filter(|_| all_time_from_eras).map(|era| era.started_at),
        eras: era_ids.len() as i64,
        missing: eras_without
            .into_iter()
            .map(|((low, high), eras)| MissingRanks { bracket: rank_bracket(&names, low, high), eras })
            .collect(),
    })
}
