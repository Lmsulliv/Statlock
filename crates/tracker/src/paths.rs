//! Where the worker keeps the files that must survive a restart. Losing the stamp
//! files would reset rate-limit politeness every time the worker is bounced, so in
//! production DEADLOCK_STATE_DIR points at the persistent volume.

use std::path::PathBuf;

use crate::config::Config;

/// When deadlock-api was last called (1 request / 5 s budget).
pub fn deadlock_stamp_path(config: &Config) -> PathBuf {
    config.state_dir.join(".last_deadlock_request")
}

/// The same for the separate Steam persona budget.
pub fn steam_stamp_path(config: &Config) -> PathBuf {
    config.state_dir.join(".last_steam_request")
}

/// Touched by the daemon each loop; the container healthcheck reads its mtime.
pub fn worker_heartbeat_path(config: &Config) -> PathBuf {
    config.state_dir.join(".worker_heartbeat")
}
