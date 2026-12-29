//! Matchups: the player's record against every enemy hero.

use serde::Serialize;

use super::common::StatFields;
use crate::scope::Scope;
use crate::{Ctx, Result};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MatchupRow {
    pub enemy_hero_id: i64,
    pub enemy_hero_name: String,
    pub enemy_hero_image_url: Option<String>,
    pub games: i64,
    pub wins: i64,
    pub kills_by_them_on_you: i64,
    pub kills_by_you_on_them: i64,
    #[serde(flatten)]
    pub stats: StatFields,
}

pub fn matchups(_ctx: &Ctx<'_>, _scope: &Scope, _hero_id: Option<i64>) -> Result<Vec<MatchupRow>> {
    todo!()
}

pub fn matchup_games(_ctx: &Ctx<'_>, _scope: &Scope, _hero_id: i64, _enemy_hero_id: i64) -> Result<serde_json::Value> {
    todo!()
}
