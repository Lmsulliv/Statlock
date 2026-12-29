//! Recurring teammates and opponents.

use serde_json::Value;

use crate::scope::Scope;
use crate::{Ctx, Result};

pub fn recurring_players(
    _ctx: &Ctx<'_>,
    _scope: &Scope,
    _hero_id: Option<i64>,
    _user_id: Option<i64>,
) -> Result<Value> {
    todo!()
}
