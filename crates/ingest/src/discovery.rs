//! Discovery: which matches a tracked account has played.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use rusqlite::Connection;
use tracker::http::HttpGet;

use crate::Result;

/// Fetch one account's match history and queue what is new. Returns how many are new.
pub fn discover_account(
    _conn: &Connection,
    _client: &dyn HttpGet,
    _account_id: i64,
    _now: DateTime<Utc>,
) -> Result<i64> {
    todo!()
}

/// `discover_account` for every tracked account: account id -> new matches.
pub fn discover_all(_conn: &Connection, _client: &dyn HttpGet, _now: DateTime<Utc>) -> Result<BTreeMap<i64, i64>> {
    todo!()
}

/// `discover_account` for the accounts whose next check is due or was asked for.
pub fn discover_due(_conn: &Connection, _client: &dyn HttpGet, _now: DateTime<Utc>) -> Result<BTreeMap<i64, i64>> {
    todo!()
}
