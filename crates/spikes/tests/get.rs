use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tracker::config::Config;
use tracker::paths::deadlock_stamp_path;

/// Answer one request on a free local port, and return its URL.
fn serve_once() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.read(&mut [0; 1024]).unwrap();
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi").unwrap();
    });
    format!("http://{address}/probe")
}

fn unix_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64()
}

/// A spike must wait its turn after whoever wrote the shared stamp last (hard rule 3).
#[test]
fn a_request_waits_for_the_shared_rate_limit_and_records_itself() {
    let state_dir = std::env::temp_dir().join(format!("statlock-spike-test-{}", std::process::id()));
    std::fs::create_dir_all(&state_dir).unwrap();
    let mut config = Config::default();
    config.state_dir = state_dir.clone();
    config.raw_requests_per_second = Some("0.5".into());
    let before = unix_now();
    std::fs::write(deadlock_stamp_path(&config), before.to_string()).unwrap();

    let started = Instant::now();
    let response = spikes::get(&config, &serve_once()).unwrap();

    assert_eq!((response.status, response.body.as_str()), (200, "hi"));
    assert!(started.elapsed() >= Duration::from_millis(1900), "waited only {:?}", started.elapsed());
    let recorded: f64 = std::fs::read_to_string(deadlock_stamp_path(&config)).unwrap().parse().unwrap();
    assert!(recorded >= before + 2.0, "the stamp was not updated");
    std::fs::remove_dir_all(state_dir).unwrap();
}
