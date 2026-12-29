//! The WHERE clauses a scope turns into, shared so that no query can honour one half of
//! a scope and miss the other.

use rusqlite::types::Value;
use tracker::db::placeholders;

use crate::scope::{Scope, is_full_range};

/// A piece of SQL with its parameters, in order. Clauses start with " AND ", so they can
/// follow any WHERE.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sql {
    pub text: String,
    pub params: Vec<Value>,
}

impl Sql {
    pub fn new(text: impl Into<String>, params: impl IntoIterator<Item = Value>) -> Self {
        Sql { text: text.into(), params: params.into_iter().collect() }
    }

    /// Append another piece, parameters included.
    pub fn push(&mut self, piece: Sql) -> &mut Self {
        self.text.push_str(&piece.text);
        self.params.extend(piece.params);
        self
    }

    /// Append text that has no parameters.
    pub fn push_text(&mut self, text: &str) -> &mut Self {
        self.text.push_str(text);
        self
    }
}

/// `AND column IN (...)`, or no filter for None. An empty list matches nothing.
pub fn id_in(ids: Option<&[i64]>, column: &str) -> Sql {
    match ids {
        None => Sql::default(),
        Some(ids) => {
            Sql::new(format!(" AND {column} IN ({})", placeholders(ids.len())), ids.iter().map(|id| (*id).into()))
        }
    }
}

/// When a PERSONAL row was played: the era selection AND the date window. `alias` is the
/// table with era_id and start_time (matches, or the v_account_matches view). A bare
/// 'YYYY-MM-DD' sorts before every start_time on that day, so the whole day is included.
pub fn time_clause(scope: &Scope, alias: &str) -> Sql {
    let mut sql = id_in(scope.era_ids.as_deref(), &format!("{alias}.era_id"));
    if let Some(day) = scope.date_from() {
        sql.push(Sql::new(format!(" AND {alias}.start_time >= ?"), [day.to_string().into()]));
    }
    sql
}

/// The LIVE baselines' counterpart: whole eras, never the window's dates.
pub fn baseline_time_clause(scope: &Scope, alias: &str) -> Sql {
    id_in(scope.baseline_era_ids(), &format!("{alias}.era_id"))
}

/// The eras to sum on the STORED baseline side. All-time is its own stored row, era 0.
pub fn stored_baseline_era_ids(scope: &Scope) -> Vec<i64> {
    scope.baseline_era_ids().map_or_else(|| vec![0], <[i64]>::to_vec)
}

/// The personal badge filter. `team_column` is the player's team and `badge_table` the
/// alias with average_badge_team0/1. Summary rows in v_account_matches have no badge, so
/// a narrowed range leaves them out.
pub fn badge_clause(scope: &Scope, team_column: &str, badge_table: &str) -> Sql {
    badge_between((scope.badge_min, scope.badge_max), team_column, badge_table)
}

/// The LIVE baselines' counterpart: the comparison group's range. Without a bracket to
/// compare with it matches no rows, which callers read as "no baseline".
pub fn baseline_badge_clause(scope: &Scope, team_column: &str, badge_table: &str) -> Sql {
    match scope.baseline_badges() {
        Some(badges) => badge_between(badges, team_column, badge_table),
        None => Sql::new(" AND 0", []),
    }
}

fn badge_between((badge_min, badge_max): (i64, i64), team_column: &str, badge_table: &str) -> Sql {
    if is_full_range(badge_min, badge_max) {
        return Sql::default();
    }
    Sql::new(
        format!(
            " AND (CASE WHEN {team_column} = 0 THEN {badge_table}.average_badge_team0 \
             ELSE {badge_table}.average_badge_team1 END) BETWEEN ? AND ?"
        ),
        [badge_min.into(), badge_max.into()],
    )
}
