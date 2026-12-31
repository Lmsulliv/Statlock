//! Win rate by position in a session and by loss streak.

use serde::Serialize;
use stats::sessions::{
    Bucket, LOSS_STREAK_CAP, SESSION_GAP_S, SESSION_INDEX_CAP, by_loss_streak, by_session_index, group_sessions,
};

use super::common::{Baseline, StatFields, round_rate, stat_fields};
use super::scoping::resolved;
use crate::queries::results::account_history;
use crate::scope::Scope;
use crate::{Ctx, Result};

/// The account's own record over the scoped matches: what its parts are compared with.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct OwnRecord {
    pub games: i64,
    pub wins: i64,
    pub winrate: Option<f64>,
}

impl OwnRecord {
    /// From whether each match was won.
    pub fn of(results: impl IntoIterator<Item = bool>) -> Self {
        let (games, wins) = results.into_iter().fold((0, 0), |(n, wins), won| (n + 1, wins + i64::from(won)));
        OwnRecord { games, wins, winrate: (games > 0).then(|| round_rate(wins as f64 / games as f64)) }
    }

    /// A part of this record, judged against the whole.
    pub fn compare(&self, wins: i64, games: i64) -> StatFields {
        stat_fields(wins, games, self.wins, self.games, Baseline::Own)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TiltBucket {
    /// True for the last bucket, which also holds everything above it.
    pub capped: bool,
    pub games: i64,
    pub wins: i64,
    pub label: String,
    #[serde(flatten)]
    pub stats: StatFields,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SessionIndexRow {
    /// 1 is the first game of a sitting.
    pub index: i64,
    #[serde(flatten)]
    pub bucket: TiltBucket,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LossStreakRow {
    /// Losses in a row right before the game.
    pub streak: i64,
    #[serde(flatten)]
    pub bucket: TiltBucket,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Tilt {
    pub by_session_index: Vec<SessionIndexRow>,
    pub by_loss_streak: Vec<LossStreakRow>,
    pub overall: OwnRecord,
    /// Sittings with at least one scoped match.
    pub sessions: usize,
    pub session_gap_hours: f64,
    pub provisional: bool,
}

fn index_label(bucket: &Bucket) -> String {
    format!("{}{}", bucket.value, if bucket.capped { "+" } else { "" })
}

fn streak_label(bucket: &Bucket) -> String {
    match (bucket.value, bucket.capped) {
        (n, true) => format!("{n}+ losses"),
        (1, false) => "1 loss".to_string(),
        (n, false) => format!("{n} losses"),
    }
}

/// How the account does later in a sitting, and after losses, against its usual self.
/// Summaries count: a result and a time are all this needs. Positions and streaks come
/// from everything the account played; the scope only picks which games are counted.
pub fn tilt(ctx: &Ctx<'_>, scope: &Scope) -> Result<Tilt> {
    let history = match resolved(ctx, scope)? {
        Some(scope) => account_history(ctx.conn, &scope)?,
        None => Vec::new(),
    };
    let sessions = group_sessions(&history, SESSION_GAP_S);
    let scoped = || history.iter().filter(|result| result.in_scope);
    let overall = OwnRecord::of(scoped().map(|result| result.won));
    let judged = |bucket: &Bucket, label: String| TiltBucket {
        capped: bucket.capped,
        games: bucket.games,
        wins: bucket.wins,
        label,
        stats: overall.compare(bucket.wins, bucket.games),
    };
    Ok(Tilt {
        by_session_index: by_session_index(&sessions, SESSION_INDEX_CAP)
            .iter()
            .map(|b| SessionIndexRow { index: b.value, bucket: judged(b, index_label(b)) })
            .collect(),
        by_loss_streak: by_loss_streak(&sessions, LOSS_STREAK_CAP)
            .iter()
            .map(|b| LossStreakRow { streak: b.value, bucket: judged(b, streak_label(b)) })
            .collect(),
        sessions: sessions.iter().filter(|session| session.iter().any(|result| result.in_scope)).count(),
        session_gap_hours: SESSION_GAP_S as f64 / 3600.0,
        provisional: scoped().any(|result| result.provisional),
        overall,
    })
}
