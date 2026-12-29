//! HTTP layer: every request goes through the token bucket.
//!
//! The drain loop cares about two different outcomes, so they are different types:
//! a response with a status code (always `Ok`, even a 500), and `NetworkError`,
//! where no response exists at all.

use rusqlite::Connection;

use crate::config::{Config, InvalidRate};
use crate::paths::deadlock_stamp_path;
use crate::ratelimit::TokenBucket;

pub const BASE_URL: &str = "https://api.deadlock-api.com";
pub const USER_AGENT: &str = "deadlock-stat-tracker/0.2 (personal project)";
const TIMEOUT_S: u64 = 30;
/// Match metadata runs to 1.6 MB; this is only a guard against a runaway body.
const MAX_BODY_BYTES: u64 = 64 * 1024 * 1024;

/// The request never produced an HTTP response (DNS failure, refused, timeout).
#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct NetworkError(pub String);

#[derive(Debug, Clone, Default)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl HttpResponse {
    /// A header's value; names are case-insensitive.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }
}

/// What the ingestion code needs from an HTTP client. Tests pass a fake, so no test
/// can reach the network (hard rule 3).
pub trait HttpGet {
    fn get(&self, url: &str) -> Result<HttpResponse, NetworkError>;
}

/// The real client.
pub struct Client {
    bucket: TokenBucket,
    api_key: Option<String>,
    agent: ureq::Agent,
}

impl Client {
    pub fn new(bucket: TokenBucket, api_key: Option<String>) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(TIMEOUT_S)))
            .http_status_as_error(false)
            .user_agent(USER_AGENT)
            .build();
        Client { bucket, api_key, agent: config.into() }
    }

    /// The client for deadlock-api: the configured rate, the shared stamp file and
    /// the optional key. An invalid rate is an error, so the worker dies at startup.
    pub fn for_deadlock_api(config: &Config) -> Result<Self, InvalidRate> {
        let bucket = TokenBucket::new(config.requests_per_second()?, Some(deadlock_stamp_path(config)));
        Ok(Client::new(bucket, config.deadlock_api_key.clone()))
    }

    /// The rate this client was built with.
    pub fn requests_per_second(&self) -> f64 {
        self.bucket.rate()
    }

    /// The headers sent besides User-Agent. Only a client given a key carries one, so
    /// Steam never sees the deadlock-api key.
    pub fn extra_headers(&self) -> Vec<(&'static str, &str)> {
        self.api_key.iter().map(|key| ("X-API-Key", key.as_str())).collect()
    }
}

/// In test builds (the `testing` feature), refuse every address but this machine: no
/// test may hit a live API (hard rule 3), not even one that forgets to pass a fake.
/// Does nothing in a normal build. Every request in the workspace asks here first.
pub fn refuse_live_requests_in_tests(url: &str) -> Result<(), NetworkError> {
    if cfg!(feature = "testing") && !url.starts_with("http://127.0.0.1:") {
        return Err(NetworkError(format!("a test build tried to reach {url}; pass a fake client instead")));
    }
    Ok(())
}

impl HttpGet for Client {
    fn get(&self, url: &str) -> Result<HttpResponse, NetworkError> {
        refuse_live_requests_in_tests(url)?;
        let failed = |e: &dyn std::fmt::Display| NetworkError(e.to_string());
        self.bucket.acquire().map_err(|e| failed(&e))?;
        tracing::debug!("GET {}", url.split('?').next().unwrap_or(url));
        let mut request = self.agent.get(url);
        for (name, value) in self.extra_headers() {
            request = request.header(name, value);
        }
        let mut response = request.call().map_err(|e| failed(&e))?;
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| (name.to_string(), String::from_utf8_lossy(value.as_bytes()).into_owned()))
            .collect();
        let body = response.body_mut().with_config().limit(MAX_BODY_BYTES).read_to_vec().map_err(|e| failed(&e))?;
        Ok(HttpResponse {
            status: response.status().as_u16(),
            headers,
            body: String::from_utf8_lossy(&body).into_owned(),
        })
    }
}

/// How long a 429 asks us to wait: Retry-After if present, else the body's
/// error.next_request_in (deadlock-api's own countdown), else `default`.
pub fn rate_limit_wait_s(response: &HttpResponse, default: f64) -> f64 {
    let from_header = || response.header("Retry-After")?.trim().parse::<f64>().ok();
    let from_body = || {
        let body: serde_json::Value = serde_json::from_str(&response.body).ok()?;
        let wait = body.get("error")?.get("next_request_in")?;
        wait.as_f64().or_else(|| wait.as_str()?.trim().parse().ok())
    };
    from_header().or_else(from_body).filter(|wait| wait.is_finite()).unwrap_or(default)
}

/// Hard rule 2: archive the raw response before any parsing, in its own commit.
pub fn archive_response(
    conn: &Connection,
    url: &str,
    status: u16,
    body: &str,
    fetched_at: &str,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO raw_api_responses(url, status_code, body, fetched_at) VALUES (?, ?, ?, ?)",
        (url, status, body, fetched_at),
    )?;
    Ok(())
}
