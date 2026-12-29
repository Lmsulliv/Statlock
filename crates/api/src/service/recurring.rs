//! Recurring teammates and opponents.

use serde::Serialize;
use stats::recurring::{CoPlayer, MIN_CO_OCCURRENCE, split_recurring};

use super::common::StatFields;
use super::scoping::resolved;
use super::tilt::OwnRecord;
use crate::queries::results::{account_results, recurring_co_players};
use crate::scope::Scope;
use crate::{Ctx, Result, queries};

/// The account's record WITH a teammate or AGAINST an opponent.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CoPlayerRow {
    pub account_id: i64,
    pub display_name: Option<String>,
    pub games: i64,
    pub wins: i64,
    #[serde(flatten)]
    pub stats: StatFields,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecurringPlayers {
    pub teammates: Vec<CoPlayerRow>,
    pub opponents: Vec<CoPlayerRow>,
    pub overall: OwnRecord,
    pub min_co_occurrence: i64,
    pub hero_id: Option<i64>,
}

/// The players who keep sharing the account's matches, each judged against the account's
/// own win rate over the same matches (on `hero_id` alone, if given). Names are the ones
/// the viewer, `user_id`, may see.
pub fn recurring_players(
    ctx: &Ctx<'_>,
    scope: &Scope,
    hero_id: Option<i64>,
    user_id: Option<i64>,
) -> Result<RecurringPlayers> {
    let mut out = RecurringPlayers {
        teammates: Vec::new(),
        opponents: Vec::new(),
        overall: OwnRecord::default(),
        min_co_occurrence: MIN_CO_OCCURRENCE,
        hero_id,
    };
    let Some(scope) = resolved(ctx, scope)? else { return Ok(out) };

    // Never lane-filtered: the in-lane toggle picks which co-players count, not which
    // matches I played. Full metadata only, because summaries don't know co-players.
    out.overall = OwnRecord::of(&account_results(ctx.conn, &scope, hero_id, true)?);

    let split = split_recurring(recurring_co_players(ctx.conn, &scope, hero_id)?, MIN_CO_OCCURRENCE);
    let ids: Vec<i64> = split.teammates.iter().chain(&split.opponents).map(|co| co.account_id).collect();
    let names = queries::resolve_names(ctx.conn, &ids, user_id)?;
    let judged = |players: Vec<CoPlayer>| -> Vec<CoPlayerRow> {
        players
            .into_iter()
            .map(|co| CoPlayerRow {
                account_id: co.account_id,
                display_name: names.get(&co.account_id).cloned(),
                games: co.games,
                wins: co.wins,
                stats: out.overall.compare(co.wins, co.games),
            })
            .collect()
    };
    let (teammates, opponents) = (judged(split.teammates), judged(split.opponents));
    Ok(RecurringPlayers { teammates, opponents, ..out })
}
