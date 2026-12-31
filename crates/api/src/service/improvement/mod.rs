//! The improvement digest: matchups, items and habits that earned a verdict, with a short
//! summary that picks what to show first.

mod across_heroes;
mod digest;
mod habits;
mod summary;
mod win_conditions;

use serde::Serialize;

pub use across_heroes::{AcrossHeroes, EarlyDeathShare, cached_baseline_early_deaths};
pub use digest::{Comparisons, Digest, DigestEntry, DigestLists, ItemEntry, MatchupEntry, improvement};
pub use habits::{HabitEntry, HabitGroup, Report};
pub use summary::{Summary, SummaryEntry, SummaryItem, SummarySide};
pub use win_conditions::{ConditionSide, WinCondition, win_conditions};

use crate::scope::Scope;
use crate::{Ctx, Result, queries};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Improvement {
    #[serde(flatten)]
    pub digest: Digest,
    pub summary: Summary,
    pub across_heroes: Option<AcrossHeroes>,
}

/// The digest plus what the screens open with. `hero_id` narrows everything except the
/// block pooled across heroes.
pub fn improvement_with_summary(ctx: &Ctx<'_>, scope: &Scope, hero_id: Option<i64>) -> Result<Improvement> {
    let digest = improvement(ctx, scope, hero_id)?;
    let summary = summary::summarize(&digest, &queries::hero_names(ctx.conn)?);
    Ok(Improvement { digest, summary, across_heroes: across_heroes::across_heroes(ctx, scope)? })
}
