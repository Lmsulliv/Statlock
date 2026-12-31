//! What every service function works with.

use chrono::{DateTime, Utc};
use rusqlite::Connection;
use tracker::config::Config;

use crate::cache::Caches;

/// One request's context: its own connection, the instant it counts as "now", and the
/// process-wide caches and config. Passing `now` in keeps a whole response on one
/// instant and lets tests choose it.
#[derive(Clone, Copy)]
pub struct Ctx<'a> {
    pub conn: &'a Connection,
    pub now: DateTime<Utc>,
    pub caches: &'a Caches,
    pub config: &'a Config,
    /// Who is asking, or None for a visitor who isn't logged in. A scope without an account
    /// means this user's own.
    pub user_id: Option<i64>,
}
