//! The ingestion worker: discovers matches, drains the fetch queue one request at a
//! time, and runs the nightly maintenance. See docs/ingestion-spec.md.

pub mod accounts;
pub mod discovery;
pub mod drain;
pub mod eras;
pub mod maintenance;
pub mod parse;
pub mod personas;
pub mod ranks;
pub mod reprocess;
pub mod runner;

/// Anything that can stop a worker pass.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("network: {0}")]
    Network(#[from] tracker::http::NetworkError),
    #[error("stored timestamp: {0}")]
    Time(#[from] tracker::time::TimeError),
    #[error("raw archive: {0}")]
    RawStore(#[from] tracker::rawstore::RawStoreError),
    /// A 200 body without the structure the parser needs.
    #[error("unexpected response shape: {0}")]
    Shape(String),
}

pub type Result<T> = std::result::Result<T, Error>;
