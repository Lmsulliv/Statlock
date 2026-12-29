//! The drain loop: fetch queued matches one at a time.

use rusqlite::Connection;
use tracker::http::HttpGet;
use tracker::time::Clock;

use crate::Result;

/// What became of one queued match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {}

pub struct DrainWorker<'a> {
    _conn: &'a Connection,
    _client: &'a dyn HttpGet,
    _clock: &'a dyn Clock,
}

impl<'a> DrainWorker<'a> {
    pub fn new(conn: &'a Connection, client: &'a dyn HttpGet, clock: &'a dyn Clock) -> Self {
        DrainWorker { _conn: conn, _client: client, _clock: clock }
    }

    /// Process one eligible match, or None if nothing is eligible.
    pub fn step(&mut self) -> Result<Option<Outcome>> {
        todo!()
    }

    /// Process eligible matches until none remain or `max_steps` is reached. Returns the
    /// number of steps taken.
    pub fn drain(&mut self, _max_steps: Option<usize>) -> Result<usize> {
        todo!()
    }
}
