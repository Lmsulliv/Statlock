//! Token-bucket rate limiter for outgoing requests.
//!
//! A token bucket holds up to `capacity` tokens and refills at `rate` tokens per
//! second. Each request costs one token, and a caller without one waits until it
//! accrues. With capacity 1 and rate 0.2 that is "at least 5 seconds between
//! requests" (hard rule 3); a larger capacity would allow bursts, which break it.
//!
//! The time of the last request is also kept in a stamp file, so the limit holds
//! across processes and restarts.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use chrono::{DateTime, Utc};

use crate::time::{Clock, SystemClock};

pub struct TokenBucket {
    rate: f64,
    capacity: f64,
    clock: Box<dyn Clock>,
    /// Seconds of random delay before each request.
    jitter: RefCell<Box<dyn FnMut() -> f64>>,
    stamp_path: Option<PathBuf>,
    tokens: Cell<f64>,
    last_refill: Cell<f64>,
}

fn unix_seconds(at: DateTime<Utc>) -> f64 {
    at.timestamp_micros() as f64 / 1e6
}

impl TokenBucket {
    /// A production bucket: capacity 1, the real clock, and 0-2 s of jitter, because
    /// perfectly periodic traffic is the signature of a misbehaving bot.
    pub fn new(rate: f64, stamp_path: Option<PathBuf>) -> Self {
        Self::with_parts(rate, 1.0, stamp_path, Box::new(SystemClock), Box::new(|| rand::random_range(0.0..2.0)))
    }

    /// A bucket with every part supplied, for tests.
    pub fn with_parts(
        rate: f64,
        capacity: f64,
        stamp_path: Option<PathBuf>,
        clock: Box<dyn Clock>,
        jitter: Box<dyn FnMut() -> f64>,
    ) -> Self {
        // Start with only the tokens earned since the last recorded request, which
        // another process may have made.
        let now = unix_seconds(clock.now());
        let stamp = stamp_path
            .as_ref()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| text.trim().parse::<f64>().ok())
            .unwrap_or(0.0);
        TokenBucket {
            rate,
            capacity,
            clock,
            jitter: RefCell::new(jitter),
            stamp_path,
            tokens: Cell::new(capacity.min((now - stamp) * rate)),
            last_refill: Cell::new(now),
        }
    }

    /// Requests per second.
    pub fn rate(&self) -> f64 {
        self.rate
    }

    fn refill(&self) {
        let now = unix_seconds(self.clock.now());
        let earned = (now - self.last_refill.get()) * self.rate;
        self.tokens.set(self.capacity.min(self.tokens.get() + earned));
        self.last_refill.set(now);
    }

    fn write_stamp(&self) -> std::io::Result<()> {
        let Some(path) = &self.stamp_path else { return Ok(()) };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, unix_seconds(self.clock.now()).to_string())
    }

    /// Wait out the jitter, then block until a token is available and spend it.
    ///
    /// Jitter comes FIRST: the request goes out as soon as this returns, so the token
    /// must be spent, and the stamp written, at that moment. Jitter after spending
    /// let two requests land about 3 s apart.
    ///
    /// A stamp that can't be written is an error: without it the next process would
    /// not know about this request, and could break the limit.
    pub fn acquire(&self) -> std::io::Result<()> {
        let extra = (self.jitter.borrow_mut())();
        if extra > 0.0 {
            self.clock.sleep(extra);
        }
        self.refill();
        if self.tokens.get() < 1.0 {
            let wait = (1.0 - self.tokens.get()) / self.rate;
            tracing::debug!("rate limit: waiting {wait:.1}s for a token");
            self.clock.sleep(wait);
            self.refill();
        }
        self.tokens.set(self.tokens.get() - 1.0);
        self.write_stamp()
    }
}
