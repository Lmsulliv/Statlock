//! The real HTTP client, against a server on this machine: nothing leaves it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::thread::JoinHandle;

use tracker::http::{BASE_URL, Client, HttpGet, HttpResponse, USER_AGENT, archive_response, rate_limit_wait_s};
use tracker::ratelimit::TokenBucket;
use tracker::testing::{ManualClock, TestDb};

use crate::config_with;

/// Answer one request with these raw bytes. Gives the URL to call, and a handle with the
/// request's lines.
fn serve_once(response: &'static str) -> (String, JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/thing?x=1", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let lines = BufReader::new(stream.try_clone().unwrap()).lines().map(Result::unwrap);
        let request = lines.take_while(|line| !line.is_empty()).collect();
        stream.write_all(response.as_bytes()).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let _ = stream.read(&mut [0; 64]); // wait for the client to hang up
        request
    });
    (url, server)
}

/// A client whose bucket is full and never really sleeps.
fn client(api_key: Option<&str>) -> Client {
    let bucket = TokenBucket::with_parts(1.0, None, Box::new(ManualClock::default()), Box::new(|| 0.0));
    Client::new(bucket, api_key.map(str::to_string))
}

fn header(request: &[String], name: &str) -> Option<String> {
    let mut headers = request.iter().filter_map(|line| line.split_once(": "));
    headers.find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.to_string())
}

const EMPTY_OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";

#[test]
fn the_api_key_goes_to_deadlock_api_only() {
    let client = client(Some("secret-key"));
    assert_eq!(client.extra_headers(&format!("{BASE_URL}/v1/x")), [("X-API-Key", "secret-key")]);
    for elsewhere in ["https://api.steampowered.com/x", "https://api.deadlock-api.com.example.org/"] {
        assert!(client.extra_headers(elsewhere).is_empty(), "{elsewhere}");
    }
    // And on the wire.
    let (url, server) = serve_once(EMPTY_OK);
    let response = client.get(&url).unwrap();
    drop(client); // the server waits for the connection to close, which a live client may keep
    assert_eq!((response.status, response.body.as_str()), (200, "{}"));
    let request = server.join().unwrap();
    assert_eq!(request[0], "GET /v1/thing?x=1 HTTP/1.1");
    assert_eq!(header(&request, "X-API-Key"), None);
}

#[test]
fn no_key_header_is_sent_without_a_key() {
    let (url, server) = serve_once(EMPTY_OK);
    client(None).get(&url).unwrap();
    let request = server.join().unwrap();
    assert_eq!(header(&request, "X-API-Key"), None);
    assert_eq!(header(&request, "User-Agent").as_deref(), Some(USER_AGENT));
}

/// The failure kinds must stay apart: a status is an answer, whatever it says.
#[test]
fn an_error_status_is_a_response_not_a_network_error() {
    let (url, server) = serve_once("HTTP/1.1 429 Slow\r\nRetry-After: 7\r\nContent-Length: 4\r\n\r\nwait");
    let response = client(None).get(&url).unwrap();
    server.join().unwrap();
    assert_eq!((response.status, response.body.as_str()), (429, "wait"));
    assert_eq!(response.header("retry-after"), Some("7"));
    assert_eq!(rate_limit_wait_s(&response, 60.0), 7.0);
}

#[test]
fn a_refused_connection_is_a_network_error() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    drop(listener);
    assert!(client(None).get(&url).is_err());
}

#[test]
fn a_body_cut_short_is_a_network_error() {
    let (url, server) = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\npartial");
    assert!(client(None).get(&url).is_err());
    server.join().unwrap();
}

// ── The deadlock-api client is built from the config ─────────────────────────

#[test]
fn the_deadlock_client_carries_the_configured_rate_and_key() {
    let db = TestDb::unmigrated(); // only for its temporary folder
    let state = db.path.parent().unwrap().to_str().unwrap();
    let plain = Client::for_deadlock_api(&config_with(&[("DEADLOCK_STATE_DIR", state)])).unwrap();
    assert_eq!((plain.requests_per_second(), plain.extra_headers(BASE_URL)), (0.2, vec![])); // one per 5 s

    let vars = [("DEADLOCK_STATE_DIR", state), ("DEADLOCK_REQUESTS_PER_SECOND", "1.0"), ("DEADLOCK_API_KEY", "k")];
    let client = Client::for_deadlock_api(&config_with(&vars)).unwrap();
    assert_eq!((client.requests_per_second(), client.extra_headers(BASE_URL)), (1.0, vec![("X-API-Key", "k")]));
}

#[test]
fn a_bad_rate_stops_the_deadlock_client_from_being_built() {
    for rate in ["0", "-1", "abc"] {
        let error = Client::for_deadlock_api(&config_with(&[("DEADLOCK_REQUESTS_PER_SECOND", rate)])).err().unwrap();
        assert!(error.to_string().contains("DEADLOCK_REQUESTS_PER_SECOND"), "{error}");
    }
}

// ── How long a 429 asks us to wait ───────────────────────────────────────────

#[test]
fn the_wait_comes_from_the_header_then_the_body_then_the_default() {
    let response = |headers: &[(&str, &str)], body: &str| HttpResponse {
        status: 429,
        headers: headers.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect(),
        body: body.to_string(),
    };
    let countdown = r#"{"error": {"next_request_in": 12.5}}"#;
    let cases = [
        (response(&[("Retry-After", "30")], countdown), 30.0),
        (response(&[("retry-after", " 30 ")], ""), 30.0),
        (response(&[], countdown), 12.5),
        (response(&[("Retry-After", "Wed, 21 Oct")], countdown), 12.5), // a date, not seconds
        (response(&[], r#"{"error": {"next_request_in": "3"}}"#), 3.0),
        (response(&[], r#"{"error": {"next_request_in": null}}"#), 60.0),
        (response(&[], r#"{"error": "slow down"}"#), 60.0),
        (response(&[], "<html>"), 60.0),
        (response(&[("Retry-After", "inf")], ""), 60.0),
    ];
    for (response, expected) in cases {
        assert_eq!(rate_limit_wait_s(&response, 60.0), expected, "{response:?}");
    }
}

#[test]
fn a_response_is_archived_as_it_came() {
    let db = TestDb::new();
    archive_response(&db, "http://x/y", 500, "<html>", "2026-06-15T12:00:00+00:00").unwrap();
    let row: (String, i64, String, String) = db
        .query_row("SELECT url, status_code, typeof(body), fetched_at FROM raw_api_responses", [], |r| r.try_into())
        .unwrap();
    assert_eq!(row, ("http://x/y".into(), 500, "blob".into(), "2026-06-15T12:00:00+00:00".into()));
    assert_eq!(db.archived_bodies(), ["<html>"]);
}

/// The safety net behind "no test may hit the live API".
#[test]
fn a_test_build_refuses_live_addresses() {
    for url in [tracker::http::BASE_URL, "https://api.steampowered.com/x", "http://127.0.0.1.example.com/"] {
        let error = tracker::http::refuse_live_requests_in_tests(url).unwrap_err();
        assert!(error.to_string().contains("test build"), "{url}");
    }
    let config = tracker::config::Config::from_lookup(|_| None);
    let client = Client::for_deadlock_api(&config).unwrap();
    assert!(client.get(tracker::http::BASE_URL).unwrap_err().to_string().contains("test build"));
}
