//! Win/loss results, hero records and co-players.

use chrono::{DateTime, Utc};
use rusqlite::Connection;
use stats::recurring::CoPlayer;
use stats::sessions::{Decided, Timed};
use tracker::db::{get_instant, query_all};

use super::{Sql, badge_clause, id_in, time_clause};
use crate::scope::Scope;

type Rows<T> = rusqlite::Result<T>;

/// One of the account's matches with a known result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountResult {
    pub at: DateTime<Utc>,
    pub won: bool,
    /// Only known from a summary.
    pub provisional: bool,
}

impl Timed for AccountResult {
    fn played_at(&self) -> DateTime<Utc> {
        self.at
    }
}

impl Decided for AccountResult {
    fn won(&self) -> bool {
        self.won
    }
}

/// The account's scoped results, oldest first, on one hero if given. `full_only` leaves
/// out summaries, for a caller whose other numbers can't see them. A match with an
/// unknown result is always dropped, so that it never counts as a loss.
pub fn account_results(
    conn: &Connection,
    scope: &Scope,
    my_hero_id: Option<i64>,
    full_only: bool,
) -> Rows<Vec<AccountResult>> {
    let mut sql = Sql::new(
        "SELECT mp.start_time, mp.won, mp.source = 'summary' FROM v_account_matches mp \
         WHERE mp.account_id = ? AND mp.game_mode = ? AND mp.won IS NOT NULL",
        [scope.account_id.into(), scope.game_mode.clone().into()],
    );
    if full_only {
        sql.push_text(" AND mp.source = 'full'");
    }
    sql.push(time_clause(scope, "mp"))
        .push(badge_clause(scope, "mp.team", "mp"))
        .push(id_in(my_hero_id.as_ref().map(std::slice::from_ref), "mp.hero_id"))
        .push_text(" ORDER BY mp.start_time ASC, mp.match_id ASC");
    query_all(conn, &sql.text, &sql.params, |row| {
        Ok(AccountResult { at: get_instant(row, "start_time")?, won: row.get(1)?, provisional: row.get(2)? })
    })
}

/// The heroes the account played in this game mode, whatever the rest of the scope says.
pub fn played_hero_ids(conn: &Connection, scope: &Scope) -> Rows<Vec<i64>> {
    query_all(
        conn,
        "SELECT DISTINCT hero_id FROM match_players mp JOIN matches m ON m.match_id = mp.match_id \
         WHERE mp.account_id = ? AND m.game_mode = ?",
        &[scope.account_id.into(), scope.game_mode.clone().into()],
        |row| row.get(0),
    )
}

/// The account's record on one hero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeroRecordRow {
    pub hero_id: i64,
    pub games: i64,
    pub wins: i64,
    /// At least one of the games is only known from a summary.
    pub provisional: bool,
}

pub fn hero_record_rows(conn: &Connection, scope: &Scope) -> Rows<Vec<HeroRecordRow>> {
    let mut sql = Sql::new(
        "SELECT mp.hero_id, COUNT(*), SUM(mp.won), MAX(mp.source = 'summary') FROM v_account_matches mp \
         WHERE mp.account_id = ? AND mp.game_mode = ? AND mp.won IS NOT NULL AND mp.hero_id IS NOT NULL",
        [scope.account_id.into(), scope.game_mode.clone().into()],
    );
    sql.push(time_clause(scope, "mp")).push(badge_clause(scope, "mp.team", "mp")).push_text(" GROUP BY mp.hero_id");
    query_all(conn, &sql.text, &sql.params, |row| {
        Ok(HeroRecordRow { hero_id: row.get(0)?, games: row.get(1)?, wins: row.get(2)?, provisional: row.get(3)? })
    })
}

/// Everyone who shared the account's scoped matches, once per side they were on.
///
/// Anonymized players are left out: they all have account id 0, so a lobby's worth of
/// strangers would look like one very frequent companion.
pub fn recurring_co_players(conn: &Connection, scope: &Scope, my_hero_id: Option<i64>) -> Rows<Vec<CoPlayer>> {
    let mut sql = Sql::new(
        "SELECT other.account_id, other.team = me.team AS same_team, COUNT(*), SUM(me.won) \
         FROM match_players me \
         JOIN match_players other ON other.match_id = me.match_id \
         AND other.account_id != me.account_id AND other.account_id != 0 \
         JOIN matches m ON m.match_id = me.match_id \
         WHERE me.account_id = ? AND m.game_mode = ?",
        [scope.account_id.into(), scope.game_mode.clone().into()],
    );
    sql.push(time_clause(scope, "m"))
        .push(badge_clause(scope, "me.team", "m"))
        .push(id_in(my_hero_id.as_ref().map(std::slice::from_ref), "me.hero_id"));
    if scope.in_lane {
        // Lanes 1-2, 3-4 and 5-6 are pairs. Teammates from the pair count too.
        sql.push_text(" AND (me.lane + 1) / 2 = (other.lane + 1) / 2");
    }
    sql.push_text(" GROUP BY other.account_id, same_team");
    query_all(conn, &sql.text, &sql.params, |row| {
        Ok(CoPlayer { account_id: row.get(0)?, same_team: row.get(1)?, games: row.get(2)?, wins: row.get(3)? })
    })
}
