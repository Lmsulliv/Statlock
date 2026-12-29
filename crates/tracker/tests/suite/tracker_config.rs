//! The deadlock-api key and rate: a deployment change, never a code change.

use tracker::config::DEFAULT_REQUESTS_PER_SECOND;

use crate::config_with;

fn api_key(value: &str) -> Option<String> {
    config_with(&[("DEADLOCK_API_KEY", value)]).deadlock_api_key
}

fn rate(value: &str) -> Result<f64, tracker::config::InvalidRate> {
    config_with(&[("DEADLOCK_REQUESTS_PER_SECOND", value)]).requests_per_second()
}

/// Compose's `${VAR:-}` passes an empty string for a variable nobody set.
#[test]
fn an_unset_or_blank_key_is_none() {
    assert_eq!(config_with(&[]).deadlock_api_key, None);
    assert_eq!(api_key(""), None);
    assert_eq!(api_key("   "), None);
}

#[test]
fn the_key_is_trimmed() {
    assert_eq!(api_key("  secret-key ").as_deref(), Some("secret-key"));
}

#[test]
fn an_unset_or_blank_rate_is_one_request_per_five_seconds() {
    assert_eq!(DEFAULT_REQUESTS_PER_SECOND, 0.2);
    assert_eq!(config_with(&[]).requests_per_second(), Ok(0.2));
    assert_eq!(rate("  "), Ok(0.2));
}

#[test]
fn a_configured_rate_is_used() {
    assert_eq!(rate("1.0"), Ok(1.0));
    assert_eq!(rate(" 2 "), Ok(2.0));
}

/// No silent fallback: a typo must stop the process with a message naming the variable.
#[test]
fn a_rate_that_is_not_a_positive_number_is_an_error() {
    for bad in ["0", "-0.5", "abc", "nan", "inf"] {
        let error = rate(bad).unwrap_err().to_string();
        assert!(error.contains("DEADLOCK_REQUESTS_PER_SECOND") && error.contains(bad), "{error}");
    }
}
