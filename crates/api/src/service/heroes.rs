//! The heroes an account plays, and its record on each.

use serde::Serialize;

use super::common::{Baseline, StatFields, stat_fields};
use super::metrics::image_of;
use super::scoping::resolved;
use crate::queries::results::{hero_record_rows, played_hero_ids};
use crate::scope::Scope;
use crate::{Ctx, Result, queries};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlayedHero {
    pub hero_id: i64,
    pub name: String,
    pub image_url: Option<String>,
}

/// The choices of the "my hero" picker, by name.
pub fn played_heroes(ctx: &Ctx<'_>, scope: &Scope) -> Result<Vec<PlayedHero>> {
    let Some(scope) = resolved(ctx, scope)? else { return Ok(Vec::new()) };
    let names = queries::hero_names(ctx.conn)?;
    let images = queries::hero_images(ctx.conn)?;
    let mut heroes: Vec<PlayedHero> = played_hero_ids(ctx.conn, &scope)?
        .into_iter()
        .map(|id| PlayedHero { hero_id: id, name: queries::name_or_id(&names, id), image_url: image_of(&images, id) })
        .collect();
    heroes.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(heroes)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HeroRecord {
    pub hero_id: i64,
    pub hero_name: String,
    pub hero_image_url: Option<String>,
    pub games: i64,
    pub wins: i64,
    /// Some of the games are only known from a summary.
    pub provisional: bool,
    #[serde(flatten)]
    pub stats: StatFields,
    pub games_needed: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct HeroRecords {
    pub provisional: bool,
    pub heroes: Vec<HeroRecord>,
}

/// The win/loss record on each hero, judged against the account's own overall rate.
pub fn hero_records(ctx: &Ctx<'_>, scope: &Scope) -> Result<HeroRecords> {
    let Some(scope) = resolved(ctx, scope)? else { return Ok(HeroRecords::default()) };
    let rows = hero_record_rows(ctx.conn, &scope)?;
    let names = queries::hero_names(ctx.conn)?;
    let images = queries::hero_images(ctx.conn)?;
    let games: i64 = rows.iter().map(|row| row.games).sum();
    let wins: i64 = rows.iter().map(|row| row.wins).sum();

    let mut heroes: Vec<HeroRecord> = rows
        .into_iter()
        .map(|row| HeroRecord {
            hero_id: row.hero_id,
            hero_name: queries::name_or_id(&names, row.hero_id),
            hero_image_url: image_of(&images, row.hero_id),
            games: row.games,
            wins: row.wins,
            provisional: row.provisional,
            stats: stat_fields(row.wins, row.games, wins, games, Baseline::Own),
            games_needed: stats::games_to_floor(row.games),
        })
        .collect();
    heroes.sort_by_cached_key(|hero| hero.hero_name.to_lowercase());
    Ok(HeroRecords { provisional: heroes.iter().any(|hero| hero.provisional), heroes })
}
