//! Deployment config, read from the environment ONCE at startup.
//!
//! The process builds one `Config` in `main` and passes it down, so nothing else
//! reads environment variables and a test builds exactly the config it needs.

use std::path::PathBuf;

/// The default politeness ceiling: 1 request every 5 seconds (hard rule 3). Do NOT
/// raise it. A higher rate needs the deadlock-api maintainers' blessing, and then
/// goes through DEADLOCK_REQUESTS_PER_SECOND, never here.
pub const DEFAULT_REQUESTS_PER_SECOND: f64 = 0.2;

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
#[error("DEADLOCK_REQUESTS_PER_SECOND must be a positive number, got {0:?}")]
pub struct InvalidRate(pub String);

#[derive(Debug, Clone)]
pub struct Config {
    /// DEADLOCK_DB, else data/tracker.db.
    pub db_path: PathBuf,
    /// DEADLOCK_BASE_URL without its trailing slash: the app's public origin. Setting
    /// it turns Steam login on.
    pub base_url: Option<String>,
    /// DEADLOCK_OPEN_WRITES=1: writes run as the default user with no login. Ignored
    /// when login is on. With neither set, writes fail closed.
    pub open_writes: bool,
    /// STEAM_API_KEY. Without it, persona names are simply not fetched.
    pub steam_api_key: Option<String>,
    /// DEMO_ACCOUNT_ID: the account the logged-out landing page links to.
    pub demo_account_id: Option<i64>,
    /// ADMIN_ACCOUNT_ID: with login on, the only Steam account that may change the eras,
    /// which all users share. Without one, nobody may.
    pub admin_account_id: Option<i64>,
    /// DEADLOCK_API_KEY. Without it, deadlock-api is called unauthenticated.
    pub deadlock_api_key: Option<String>,
    /// DEADLOCK_REQUESTS_PER_SECOND as written; see `requests_per_second`.
    pub raw_requests_per_second: Option<String>,
    /// DEADLOCK_STATE_DIR, else data/. Holds the files in `paths`.
    pub state_dir: PathBuf,
    /// The author's item notes, read fresh so editing them needs no rebuild.
    pub item_notes_path: PathBuf,
    /// The built React app. Served only when it exists.
    pub frontend_dist: PathBuf,
}

impl Default for Config {
    /// What an empty environment gives. Paths are relative to the working directory.
    fn default() -> Self {
        Config::from_lookup(|_| None)
    }
}

impl Config {
    pub fn from_env() -> Self {
        Config::from_lookup(|name| std::env::var(name).ok())
    }

    /// Build from any variable source. Blank counts as unset everywhere, because
    /// Compose's `${VAR:-}` passes an empty string for a variable nobody set.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        let var = |name: &str| lookup(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        Config {
            db_path: var("DEADLOCK_DB").unwrap_or_else(|| "data/tracker.db".into()).into(),
            base_url: var("DEADLOCK_BASE_URL")
                .map(|url| url.trim_end_matches('/').to_string())
                .filter(|url| !url.is_empty()),
            open_writes: var("DEADLOCK_OPEN_WRITES").as_deref() == Some("1"),
            steam_api_key: var("STEAM_API_KEY"),
            demo_account_id: var("DEMO_ACCOUNT_ID").and_then(|id| id.parse().ok()),
            admin_account_id: var("ADMIN_ACCOUNT_ID").and_then(|id| id.parse().ok()),
            deadlock_api_key: var("DEADLOCK_API_KEY"),
            raw_requests_per_second: var("DEADLOCK_REQUESTS_PER_SECOND"),
            state_dir: var("DEADLOCK_STATE_DIR").unwrap_or_else(|| "data".into()).into(),
            item_notes_path: "db/seeds/item_notes.json".into(),
            frontend_dist: "frontend/dist".into(),
        }
    }

    /// Whether Steam login is on.
    pub fn auth_enabled(&self) -> bool {
        self.base_url.is_some()
    }

    /// The deadlock-api rate ceiling. A value that is present but not a positive
    /// number is an error, so a typo stops the worker instead of being ignored.
    pub fn requests_per_second(&self) -> Result<f64, InvalidRate> {
        let Some(raw) = &self.raw_requests_per_second else {
            return Ok(DEFAULT_REQUESTS_PER_SECOND);
        };
        match raw.parse::<f64>() {
            Ok(rate) if rate > 0.0 && rate.is_finite() => Ok(rate),
            _ => Err(InvalidRate(raw.clone())),
        }
    }
}
