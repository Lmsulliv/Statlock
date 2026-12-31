//! The rest of the config: the demo account, the public address and the write mode.

use crate::config_with;

fn demo(value: &str) -> Option<i64> {
    config_with(&[("DEMO_ACCOUNT_ID", value)]).demo_account_id
}

#[test]
fn the_demo_account_is_parsed() {
    assert_eq!(demo("  424242 "), Some(424242));
}

/// A mistake degrades to "no demo" instead of an error.
#[test]
fn no_usable_demo_account_is_none() {
    assert_eq!(config_with(&[]).demo_account_id, None);
    assert_eq!(demo("   "), None);
    assert_eq!(demo("not-a-number"), None);
}

/// A mistake leaves nobody the admin, never everybody.
#[test]
fn the_admin_account_is_parsed() {
    for (value, admin) in [(" 424242 ", Some(424242)), ("", None), ("me", None)] {
        assert_eq!(config_with(&[("ADMIN_ACCOUNT_ID", value)]).admin_account_id, admin);
    }
    assert_eq!(config_with(&[]).admin_account_id, None);
}

#[test]
fn a_public_address_turns_login_on() {
    let config = config_with(&[("DEADLOCK_BASE_URL", "https://stats.example/")]);
    assert_eq!(config.base_url.as_deref(), Some("https://stats.example"));
    assert!(config.auth_enabled());
    for blank in ["", "  ", "/"] {
        assert!(!config_with(&[("DEADLOCK_BASE_URL", blank)]).auth_enabled(), "{blank:?}");
    }
}

#[test]
fn writes_are_open_only_for_exactly_one() {
    assert!(config_with(&[("DEADLOCK_OPEN_WRITES", " 1 ")]).open_writes);
    for other in ["", "0", "true", "yes"] {
        assert!(!config_with(&[("DEADLOCK_OPEN_WRITES", other)]).open_writes, "{other:?}");
    }
    assert!(!config_with(&[]).open_writes);
}
