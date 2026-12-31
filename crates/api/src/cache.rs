//! In-process cache for the baseline lookups, which repeat the same work for every user
//! at the same scope.
//!
//! - SNAPSHOT baselines sum stored rows that change only when the nightly refresh runs.
//! - LIVE baselines read every ingested player row, so they get slower as matches
//!   accumulate, and change only when a match is ingested.
//!
//! Invalidation is by VERSION TOKEN: a cheap value read from the database that moves
//! whenever the data could have changed. When it moves, the whole cache is dropped. The
//! token lives in the database, so this works across processes.
//!
//! The live cache also has a time floor (`ttl`): the token is read at most once per
//! floor, so a burst of ingestion doesn't drop the cache once per match. A mean over
//! thousands of games barely moves with one more, so minutes of staleness are fine.
//!
//! A key holds ONLY the scope fields the SQL filters on. Snapshot baselines ignore the
//! account and game mode, so users at the same rank share an entry. Live baselines
//! exclude the scoped account, so there the account is part of the key.

use std::any::Any;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rusqlite::Connection;

use crate::{Result, queries};

/// Results to keep. Real scopes cluster tightly, so a few hundred hold the working set.
pub const DEFAULT_MAXSIZE: usize = 256;
/// How long a live baseline survives ingestion.
pub const LIVE_TTL: Duration = Duration::from_secs(300);

type VersionFn = fn(&Connection) -> rusqlite::Result<String>;
type Stored = Arc<dyn Any + Send + Sync>;

struct State {
    entries: HashMap<String, (Stored, u64)>,
    /// Counts uses; an entry's number says when it was last used.
    tick: u64,
    version: Option<String>,
    version_read_at: Option<Instant>,
    /// One lock per key that is being loaded, held by the request that loads it.
    loading: HashMap<String, Arc<Mutex<()>>>,
    hits: u64,
    misses: u64,
}

impl State {
    /// The entry for `key`, counted as a hit and marked as just used.
    fn hit<T: Send + Sync + 'static>(&mut self, key: &str) -> Option<Arc<T>> {
        let (value, used) = self.entries.get_mut(key)?;
        let value = value.clone().downcast::<T>().ok()?;
        self.tick += 1;
        *used = self.tick;
        self.hits += 1;
        Some(value)
    }

    /// The next request to miss `key` starts a new load. Leaves a newer load's lock alone.
    fn finish_loading(&mut self, key: &str, loading: &Arc<Mutex<()>>) {
        if self.loading.get(key).is_some_and(|current| Arc::ptr_eq(current, loading)) {
            self.loading.remove(key);
        }
    }

    fn store(&mut self, key: String, value: Stored, maxsize: usize) {
        self.tick += 1;
        self.entries.insert(key, (value, self.tick));
        while self.entries.len() > maxsize {
            let Some(oldest) = self.entries.iter().min_by_key(|(_, (_, used))| *used).map(|(k, _)| k.clone()) else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub size: usize,
    pub maxsize: usize,
}

/// A thread-safe LRU cache (it drops the least recently used entry when full), emptied
/// whenever its version token moves.
pub struct BaselineCache {
    maxsize: usize,
    ttl: Duration,
    version_fn: VersionFn,
    clock: Box<dyn Fn() -> Instant + Send + Sync>,
    state: Mutex<State>,
}

impl BaselineCache {
    pub fn new(maxsize: usize, version_fn: VersionFn, ttl: Duration) -> Self {
        Self::with_clock(maxsize, version_fn, ttl, Box::new(Instant::now))
    }

    pub fn with_clock(
        maxsize: usize,
        version_fn: VersionFn,
        ttl: Duration,
        clock: Box<dyn Fn() -> Instant + Send + Sync>,
    ) -> Self {
        let state = State {
            entries: HashMap::new(),
            tick: 0,
            version: None,
            version_read_at: None,
            loading: HashMap::new(),
            hits: 0,
            misses: 0,
        };
        BaselineCache { maxsize, ttl, version_fn, clock, state: Mutex::new(state) }
    }

    /// A panic in another request can't leave the state half-updated, so a poisoned
    /// lock is still good to use.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The version token, read again only once the time floor has passed.
    fn current_version(&self, conn: &Connection) -> Result<String> {
        let now = (self.clock)();
        {
            let state = self.state();
            if let (Some(version), Some(read_at)) = (&state.version, state.version_read_at)
                && now.duration_since(read_at) < self.ttl
            {
                return Ok(version.clone());
            }
        }
        let version = (self.version_fn)(conn)?;
        self.state().version_read_at = Some(now);
        Ok(version)
    }

    /// The cached result for `key`, or `load()`'s, which is then cached. Requests that miss
    /// the same key together share one load: the first runs it and the rest wait for it.
    /// `load` must not ask this cache for the same key, or it would wait for itself.
    pub fn get_or_load<T: Send + Sync + 'static>(
        &self,
        conn: &Connection,
        key: String,
        load: impl FnOnce() -> Result<T>,
    ) -> Result<Arc<T>> {
        let version = self.current_version(conn)?;
        let loading = {
            let mut state = self.state();
            if state.version.as_ref() != Some(&version) {
                state.entries.clear();
                state.version = Some(version.clone());
            }
            if let Some(value) = state.hit(&key) {
                return Ok(value);
            }
            state.loading.entry(key.clone()).or_default().clone()
        };

        // Only this key's lock is held while loading, so other lookups don't queue here.
        let turn = loading.lock().unwrap_or_else(PoisonError::into_inner);
        {
            let mut state = self.state();
            if state.version.as_ref() == Some(&version)
                && let Some(value) = state.hit(&key)
            {
                state.finish_loading(&key, &loading);
                return Ok(value);
            }
            state.misses += 1;
        }
        let loaded = load();

        let mut state = self.state();
        // Those already waiting take their turn, and find this result, or after a failure
        // try for themselves.
        state.finish_loading(&key, &loading);
        let value = Arc::new(loaded?);
        // The data may have moved while loading; storing under the new version would
        // then keep an old result.
        if state.version.as_ref() == Some(&version) {
            state.store(key, value.clone(), self.maxsize);
        }
        drop(state);
        drop(turn);
        Ok(value)
    }

    pub fn stats(&self) -> CacheStats {
        let state = self.state();
        CacheStats { hits: state.hits, misses: state.misses, size: state.entries.len(), maxsize: self.maxsize }
    }
}

/// The two process-wide caches.
pub struct Caches {
    pub snapshot: BaselineCache,
    pub live: BaselineCache,
}

impl Default for Caches {
    fn default() -> Self {
        Caches::with_live_ttl(LIVE_TTL)
    }
}

impl Caches {
    pub fn with_live_ttl(ttl: Duration) -> Self {
        Caches {
            snapshot: BaselineCache::new(DEFAULT_MAXSIZE, queries::baseline_version, Duration::ZERO),
            live: BaselineCache::new(DEFAULT_MAXSIZE, queries::ingest_version, ttl),
        }
    }
}
