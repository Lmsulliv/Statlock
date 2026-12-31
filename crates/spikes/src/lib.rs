//! One-off probes of an API, behind the same rate limit as the worker.
//!
//! A spike is a program in this crate's examples/ folder that calls `get`. Run it from
//! the folder the worker runs in (or set DEADLOCK_STATE_DIR to the worker's), because
//! the time of the last request is shared through a file there:
//!
//! ```text
//! cargo run -p spikes --example get -- https://api.deadlock-api.com/v1/...
//! ```
//!
//! Do not build a spike together with other packages (`--workspace`, or `cargo test`):
//! their test features would be switched on, and those refuse live addresses.

use std::error::Error;

use tracker::config::Config;
use tracker::http::{Client, HttpGet, HttpResponse};

/// GET `url` with the worker's client: its rate limit, stamp file and API key.
pub fn get(config: &Config, url: &str) -> Result<HttpResponse, Box<dyn Error>> {
    Ok(Client::for_deadlock_api(config)?.get(url)?)
}
