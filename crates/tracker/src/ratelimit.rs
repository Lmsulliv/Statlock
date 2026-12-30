//! Token-bucket rate limiter for outgoing requests.
//!
//! A token bucket holds up to a fixed number of tokens and refills at `rate` tokens per
//! second. Each request costs one token, and a caller without one waits until it
//! accrues. This bucket holds a single token, so rate 0.2 means "at least 5 seconds
//! between requests" (hard rule 3). A larger one would allow bursts, which break it.
//!
//! The time of the last request is also kept in a stamp file, read again under a file
//! lock for every request, so the limit holds across processes and restarts.

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};

use crate::time::{Clock, SystemClock};

pub struct TokenBucket {
    rate: f64,
    clock: Box<dyn Clock>,
    /// Seconds of random delay before each request.
    jitter: RefCell<Box<dyn FnMut() -> f64>>,
    stamp_path: Option<PathBuf>,
    /// This process's last request, in Unix seconds; 0 before the first.
    last_request: Cell<f64>,
}

fn unix_seconds(at: DateTime<Utc>) -> f64 {
    at.timestamp_micros() as f64 / 1e6
}

impl TokenBucket {
    /// A production bucket: the real clock, and 0-2 s of jitter, because perfectly
    /// periodic traffic is the signature of a misbehaving bot.
    pub fn new(rate: f64, stamp_path: Option<PathBuf>) -> Self {
        Self::with_parts(rate, stamp_path, Box::new(SystemClock), Box::new(|| rand::random_range(0.0..2.0)))
    }

    /// A bucket with every part supplied, for tests.
    pub fn with_parts(
        rate: f64,
        stamp_path: Option<PathBuf>,
        clock: Box<dyn Clock>,
        jitter: Box<dyn FnMut() -> f64>,
    ) -> Self {
        TokenBucket { rate, clock, jitter: RefCell::new(jitter), stamp_path, last_request: Cell::new(0.0) }
    }

    /// Requests per second.
    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// Block until the next request may go out, and record it.
    ///
    /// The stamp stays locked while waiting. Another process then queues for the lock
    /// and reads the time of this request, not of the one before it.
    ///
    /// A stamp that can't be written is an error: without it the next process would
    /// not know about this request, and could break the limit.
    pub fn acquire(&self) -> std::io::Result<()> {
        let Some(path) = &self.stamp_path else {
            self.wait_for_token(0.0);
            return Ok(());
        };
        let mut stamp = open_locked(path)?;
        self.wait_for_token(read_stamp(&mut stamp));
        stamp.set_len(0)?;
        stamp.rewind()?;
        write!(stamp, "{}", self.last_request.get())
        // Closing the file releases the lock.
    }

    /// Sleep until a token has accrued since the last request, then for the jitter.
    ///
    /// The jitter is added to the wait. Slept within it, it would change nothing while
    /// the worker is busy; slept after the request was recorded, it once let two
    /// requests go out about 3 s apart.
    fn wait_for_token(&self, stamp: f64) {
        let now = unix_seconds(self.clock.now());
        // A time in the future means the clock was set back. Counting it as "just now"
        // costs one ordinary wait instead of a wait until the clock catches up.
        let last = self.last_request.get().max(stamp).min(now);
        let wait = (last + 1.0 / self.rate - now).max(0.0) + (self.jitter.borrow_mut())();
        if wait > 0.0 {
            tracing::debug!("rate limit: waiting {wait:.1}s");
            self.clock.sleep(wait);
        }
        self.last_request.set(unix_seconds(self.clock.now()));
    }
}

fn open_locked(path: &Path) -> std::io::Result<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = File::options().read(true).write(true).create(true).truncate(false).open(path)?;
    file.lock()?;
    Ok(file)
}

/// The recorded time, or 0 for a stamp that is new or unreadable.
fn read_stamp(file: &mut File) -> f64 {
    let mut text = String::new();
    let read = file.read_to_string(&mut text);
    read.ok().and_then(|_| text.trim().parse().ok()).filter(|stamp: &f64| stamp.is_finite()).unwrap_or(0.0)
}
