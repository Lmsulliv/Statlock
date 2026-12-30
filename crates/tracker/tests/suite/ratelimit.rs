//! The token bucket, on a clock that never really sleeps.

use tracker::ratelimit::TokenBucket;
use tracker::testing::{ManualClock, TestDb};
use tracker::time::Clock;

fn seconds(clock: &ManualClock) -> f64 {
    clock.now().timestamp_micros() as f64 / 1e6
}

fn bucket_with(clock: &ManualClock, rate: f64, jitter: impl FnMut() -> f64 + 'static) -> TokenBucket {
    TokenBucket::with_parts(rate, None, Box::new(clock.clone()), Box::new(jitter))
}

fn bucket(clock: &ManualClock) -> TokenBucket {
    bucket_with(clock, 0.2, || 0.0)
}

/// The gaps between this many requests. A request goes out when `acquire` returns.
fn gaps(bucket: &TokenBucket, clock: &ManualClock, requests: usize) -> Vec<f64> {
    let times: Vec<f64> = (0..requests)
        .map(|_| {
            bucket.acquire().unwrap();
            seconds(clock)
        })
        .collect();
    times.windows(2).map(|pair| pair[1] - pair[0]).collect()
}

#[test]
fn requests_are_at_least_five_seconds_apart() {
    let clock = ManualClock::default();
    let gaps = gaps(&bucket(&clock), &clock, 4);
    assert!(gaps.iter().all(|gap| *gap >= 5.0), "{gaps:?}");
}

/// Regression (spike 15, 2026-11-10): jitter used to be slept AFTER the token was spent,
/// so a long jitter followed by a short one put requests about 3 s apart.
#[test]
fn uneven_jitter_never_brings_requests_closer_than_five_seconds() {
    let clock = ManualClock::default();
    let mut jitters = [2.0, 0.0, 2.0, 0.0, 1.0, 0.0].into_iter();
    let bucket = bucket_with(&clock, 0.2, move || jitters.next().unwrap());
    let gaps = gaps(&bucket, &clock, 6);
    assert!(gaps.iter().all(|gap| *gap >= 5.0), "{gaps:?}");
}

#[test]
fn there_is_no_wait_after_a_long_idle_time() {
    let clock = ManualClock::default();
    let bucket = bucket(&clock);
    bucket.acquire().unwrap();
    clock.advance(60.0);
    let before = clock.now();
    bucket.acquire().unwrap();
    assert_eq!(clock.now(), before);
}

/// Hard rule 3: even after an hour the bucket holds one token.
#[test]
fn nothing_bursts() {
    let clock = ManualClock::default();
    let bucket = bucket(&clock);
    clock.advance(3600.0);
    assert!(gaps(&bucket, &clock, 2)[0] >= 5.0);
}

/// A rate the maintainers blessed moves the ceiling by config.
#[test]
fn a_configured_rate_sets_the_spacing() {
    let clock = ManualClock::default();
    let gap = gaps(&bucket_with(&clock, 1.0, || 0.0), &clock, 2)[0];
    assert!((1.0..5.0).contains(&gap), "{gap}");
}

#[test]
fn jitter_is_slept() {
    let clock = ManualClock::default();
    bucket_with(&clock, 0.2, || 1.5).acquire().unwrap();
    assert_eq!(clock.sleeps(), [1.5]);
}

#[test]
fn the_stamp_file_carries_the_limit_across_processes() {
    let dir = TestDb::unmigrated();
    let stamp = dir.path.with_file_name("state").join("stamp"); // the folder doesn't exist yet
    let clock = ManualClock::default();
    let new_process = || TokenBucket::with_parts(0.2, Some(stamp.clone()), Box::new(clock.clone()), Box::new(|| 0.0));
    let start = seconds(&clock);

    new_process().acquire().unwrap(); // no stamp yet, so no wait
    assert_eq!(seconds(&clock), start);

    clock.advance(1.0);
    new_process().acquire().unwrap();
    assert!(seconds(&clock) >= start + 5.0, "{}", seconds(&clock) - start);
    let recorded: f64 = std::fs::read_to_string(&stamp).unwrap().parse().unwrap();
    assert_eq!(recorded, seconds(&clock));
}

/// Another process may make a request at any time, not only before this one starts.
#[test]
fn two_running_processes_share_the_limit() {
    let dir = TestDb::unmigrated();
    let stamp = dir.path.with_file_name("stamp");
    let clock = ManualClock::default();
    let process = || TokenBucket::with_parts(0.2, Some(stamp.clone()), Box::new(clock.clone()), Box::new(|| 0.0));
    let (daemon, one_off) = (process(), process());
    let times: Vec<f64> = [&daemon, &one_off, &daemon, &one_off]
        .map(|bucket| {
            bucket.acquire().unwrap();
            seconds(&clock)
        })
        .to_vec();
    assert!(times.windows(2).all(|pair| pair[1] - pair[0] >= 5.0), "{times:?}");
}

/// A clock set back must cost one wait, not a wait until it catches up.
#[test]
fn a_stamp_from_the_future_costs_one_ordinary_wait() {
    let dir = TestDb::unmigrated();
    let stamp = dir.path.with_file_name("stamp");
    let clock = ManualClock::default();
    std::fs::write(&stamp, (seconds(&clock) + 86400.0).to_string()).unwrap();
    let bucket = TokenBucket::with_parts(0.2, Some(stamp), Box::new(clock.clone()), Box::new(|| 0.0));
    bucket.acquire().unwrap();
    assert_eq!(clock.sleeps(), [5.0]);
    clock.advance(-3600.0);
    bucket.acquire().unwrap();
    assert_eq!(clock.sleeps(), [5.0, 5.0]);
}

/// Slept within the wait for a token, jitter changed nothing: a busy worker's requests
/// were exactly 5 s apart.
#[test]
fn jitter_varies_the_spacing_of_a_busy_worker() {
    let clock = ManualClock::default();
    let mut jitters = [0.0, 1.5, 0.5].into_iter();
    let bucket = bucket_with(&clock, 0.2, move || jitters.next().unwrap());
    assert_eq!(gaps(&bucket, &clock, 3), [6.5, 5.5]);
}

#[test]
fn an_unreadable_stamp_counts_as_none() {
    let dir = TestDb::unmigrated();
    let stamp = dir.path.with_file_name("stamp");
    std::fs::write(&stamp, "garbage").unwrap();
    let clock = ManualClock::default();
    let bucket = TokenBucket::with_parts(0.2, Some(stamp), Box::new(clock.clone()), Box::new(|| 0.0));
    bucket.acquire().unwrap();
    assert!(clock.sleeps().is_empty());
}

/// Without its stamp the next process would not know about this request.
#[test]
fn a_stamp_that_cannot_be_written_is_an_error() {
    let dir = TestDb::unmigrated();
    let not_a_folder = dir.path.join("stamp"); // "inside" the database file
    let clock = ManualClock::default();
    let bucket = TokenBucket::with_parts(0.2, Some(not_a_folder), Box::new(clock), Box::new(|| 0.0));
    assert!(bucket.acquire().is_err());
}
