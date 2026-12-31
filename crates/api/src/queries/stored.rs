//! Which stored rows an all-time baseline is read from.
//!
//! All-time has rows of its own, era 0, but they come from the API's largest queries, which
//! often time out. When a rank bracket is missing there that the eras do have, all-time is
//! the sum of the eras instead. It is always one or the other, so no game counts twice.

use std::collections::BTreeSet;

use rusqlite::{Connection, params};

use super::list_eras;
use crate::scope::Scope;

type Rows<T> = rusqlite::Result<T>;

/// The era id of the stored all-time rows.
pub const ALL_TIME: i64 = 0;

/// The eras a stored baseline may be read from: the scope's own, or for all-time every
/// current era. Rows of an era that was since removed are never read: its games belong to
/// another era now, and would count twice.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StoredEras {
    all_time: bool,
    ids: Vec<i64>,
}

impl StoredEras {
    pub fn of(conn: &Connection, scope: &Scope) -> Rows<Self> {
        Ok(match scope.baseline_era_ids() {
            Some(ids) => StoredEras { all_time: false, ids: ids.to_vec() },
            None => StoredEras { all_time: true, ids: list_eras(conn)?.into_iter().map(|era| era.era_id).collect() },
        })
    }

    /// Everything to look at before `choose` can decide.
    pub fn candidates(&self) -> Vec<i64> {
        self.all_time.then_some(ALL_TIME).into_iter().chain(self.ids.iter().copied()).collect()
    }

    /// The eras to add up, given the (era, lower badge) pairs that each table has rows for.
    pub fn choose(&self, tables: &[&BTreeSet<(i64, i64)>]) -> Vec<i64> {
        let complete = |stored: &&BTreeSet<(i64, i64)>| {
            stored.iter().all(|(_, badge_min)| stored.contains(&(ALL_TIME, *badge_min)))
        };
        if self.all_time && tables.iter().all(complete) { vec![ALL_TIME] } else { self.ids.clone() }
    }
}

/// The (era, lower badge) pairs with stored matchups. The table's key starts with these
/// columns, so each step jumps to the next bracket instead of reading the rows between.
pub fn matchup_brackets(
    conn: &Connection,
    snapshot_id: i64,
    eras: &[i64],
    (badge_min, badge_max): (i64, i64),
    same_lane: bool,
) -> Rows<BTreeSet<(i64, i64)>> {
    let mut next = conn.prepare_cached(
        "SELECT MIN(badge_min) FROM baseline_hero_matchups \
         WHERE snapshot_id = ? AND era_id = ? AND same_lane = ? AND badge_min >= ?",
    )?;
    let mut found = BTreeSet::new();
    for era_id in eras {
        let mut from = badge_min;
        while let Some(bracket) =
            next.query_row(params![snapshot_id, era_id, same_lane, from], |row| row.get::<_, Option<i64>>(0))?
        {
            if bracket > badge_max {
                break;
            }
            found.insert((*era_id, bracket));
            from = bracket + 1;
        }
    }
    Ok(found)
}
