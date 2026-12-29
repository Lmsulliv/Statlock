//! Performance over time.

use serde_json::Value;

use crate::scope::Scope;
use crate::{Ctx, Result};

pub fn trends(
    _ctx: &Ctx<'_>,
    _scope: &Scope,
    _mode: &str,
    _granularity: &str,
    _window_games: i64,
    _hero_id: Option<i64>,
) -> Result<Value> {
    todo!()
}
