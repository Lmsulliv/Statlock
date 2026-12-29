//! Skill order on one hero. Descriptive, never a verdict.

use serde_json::Value;

use crate::scope::Scope;
use crate::{Ctx, Result};

pub fn hero_skill_order(_ctx: &Ctx<'_>, _scope: &Scope, _hero_id: i64) -> Result<Value> {
    todo!()
}
