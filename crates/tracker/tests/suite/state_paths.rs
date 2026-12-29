//! The files that must survive a restart all live in DEADLOCK_STATE_DIR.

use std::path::Path;

use tracker::paths::{deadlock_stamp_path, steam_stamp_path, worker_heartbeat_path};

use crate::config_with;

#[test]
fn the_state_dir_comes_from_the_environment() {
    assert_eq!(config_with(&[("DEADLOCK_STATE_DIR", "/data")]).state_dir, Path::new("/data"));
}

#[test]
fn the_state_dir_defaults_to_the_data_folder() {
    assert_eq!(config_with(&[]).state_dir, Path::new("data"));
    assert_eq!(config_with(&[("DEADLOCK_STATE_DIR", "")]).state_dir, Path::new("data"));
}

#[test]
fn every_state_file_is_in_the_state_dir() {
    let config = config_with(&[("DEADLOCK_STATE_DIR", "/data")]);
    assert_eq!(deadlock_stamp_path(&config), Path::new("/data/.last_deadlock_request"));
    assert_eq!(steam_stamp_path(&config), Path::new("/data/.last_steam_request"));
    assert_eq!(worker_heartbeat_path(&config), Path::new("/data/.worker_heartbeat"));
}
