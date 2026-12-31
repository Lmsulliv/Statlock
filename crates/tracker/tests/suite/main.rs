//! One test binary for the crate: a binary per file would link dozens of them.

mod client;
mod config;
mod db;
mod item_details;
mod markup;
mod migration;
mod ratelimit;
mod rawstore;
mod reference_loaders;
mod refresh_assets;
mod state_paths;
mod time;
mod tracker_config;

use tracker::config::Config;

/// The config of an environment with exactly these variables.
fn config_with(vars: &[(&str, &str)]) -> Config {
    Config::from_lookup(|name| vars.iter().find(|(key, _)| *key == name).map(|(_, value)| value.to_string()))
}
