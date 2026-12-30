//! The container healthchecks. The image has no curl, so the binary checks itself.

use clap::ValueEnum;
use tracker::config::Config;
use tracker::http::{Client, HttpGet};
use tracker::paths::worker_heartbeat_path;
use tracker::ratelimit::TokenBucket;

use crate::CliResult;

/// An endpoint anyone may read, on the port the container serves.
const API_URL: &str = "http://127.0.0.1:8000/api/sync-status";
/// The daemon renews its heartbeat before every request, and the slowest request takes
/// about 4 minutes.
const MAX_HEARTBEAT_AGE_S: u64 = 900;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Service {
    /// The server answers a request
    Api,
    /// The daemon's heartbeat file is recent: it is running and not stuck
    Worker,
}

pub fn run(service: Service, config: &Config) -> CliResult {
    match service {
        Service::Api => check_api(API_URL),
        Service::Worker => check_worker(config),
    }
}

fn check_api(url: &str) -> CliResult {
    // Its own bucket without a stamp file: this never counts against deadlock-api.
    let status = Client::new(TokenBucket::new(1.0, None), None).get(url)?.status;
    if status == 200 { Ok(()) } else { Err(format!("{url} answered HTTP {status}").into()) }
}

fn check_worker(config: &Config) -> CliResult {
    let path = worker_heartbeat_path(config);
    let written = std::fs::metadata(&path)
        .and_then(|file| file.modified())
        .map_err(|e| format!("no heartbeat at {}: {e}", path.display()))?;
    // A time in the future gives an error, and means the file is brand new.
    let age_s = written.elapsed().unwrap_or_default().as_secs();
    if age_s < MAX_HEARTBEAT_AGE_S { Ok(()) } else { Err(format!("the last heartbeat is {age_s} s old").into()) }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use super::check_api;

    /// Answer one request on a free local port, and return its URL.
    fn serve_once(status_line: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 1024]).unwrap();
            write!(stream, "HTTP/1.1 {status_line}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").unwrap();
        });
        format!("http://{address}/api/sync-status")
    }

    #[test]
    fn only_a_200_is_healthy() {
        assert!(check_api(&serve_once("200 OK")).is_ok());
        assert!(check_api(&serve_once("503 Service Unavailable")).is_err());
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert!(check_api(&format!("http://{closed}/")).is_err());
    }
}
