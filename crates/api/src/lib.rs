//! The read layer and web server.
//!
//! `queries` runs SQL and returns plain rows, `service` applies the statistics and
//! builds the responses, and `app` is the HTTP face. The command line calls `service`
//! too, so the two can never disagree on a number.

pub mod app;
pub mod auth;
pub mod cache;
pub mod ctx;
pub mod item_notes;
pub mod match_detail;
pub mod meta;
pub mod privacy;
pub mod queries;
pub mod scope;
pub mod service;

pub use ctx::Ctx;

/// Anything that can stop a request. `app` maps each variant to a status code; the
/// message of every variant except `Db` and `Internal` is shown to the user.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database: {0}")]
    Db(#[from] rusqlite::Error),
    /// Stored data that can't be read: a bad timestamp, a corrupt archive.
    #[error("{0}")]
    Internal(String),
    /// 400
    #[error("{0}")]
    BadRequest(String),
    /// 401
    #[error("{0}")]
    Unauthorized(String),
    /// 403
    #[error("{0}")]
    Forbidden(String),
    /// 404
    #[error("{0}")]
    NotFound(String),
    /// 409
    #[error("{0}")]
    Conflict(String),
    /// 422
    #[error("{0}")]
    Invalid(String),
    /// 429 with a Retry-After header.
    #[error("{detail}")]
    Cooldown { detail: String, retry_after_s: i64 },
}

impl From<tracker::time::TimeError> for Error {
    fn from(e: tracker::time::TimeError) -> Self {
        Error::Internal(e.to_string())
    }
}

impl From<tracker::rawstore::RawStoreError> for Error {
    fn from(e: tracker::rawstore::RawStoreError) -> Self {
        Error::Internal(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;
