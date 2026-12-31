//! Read queries: SQL in, plain rows out. No statistics (that is the `stats` crate) and
//! no HTTP.
//!
//! There is no per-player rank (api-findings #1), only each team's average badge.
//! Personal rows filter on the player's OWN team's average.

pub mod abilities;
pub mod accounts;
mod clauses;
pub mod deaths;
pub mod field;
pub mod items;
pub mod matchups;
pub mod metrics;
pub mod overview;
pub mod reference;
pub mod results;
pub mod stored;

pub use clauses::*;
pub use reference::*;
