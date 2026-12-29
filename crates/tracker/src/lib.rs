//! Shared foundation: database, migrations, deployment config, time, the
//! rate-limited HTTP client and the reference-data loaders.
//! Everything else in the workspace builds on this crate; it depends on none of it.

pub mod config;
pub mod db;
pub mod http;
pub mod markup;
pub mod migrate;
pub mod modes;
pub mod paths;
pub mod ratelimit;
pub mod rawstore;
pub mod reference;
pub mod refresh_assets;
pub mod time;

#[cfg(any(test, feature = "testing"))]
pub mod testing;
