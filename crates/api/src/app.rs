//! The web server: the HTTP face of `service`.
//!
//! `routes` is the table of API routes, `extract` turns a request into checked values
//! and applies the login and privacy gates, and `spa` serves the built web app.

mod extract;
mod routes;
mod spa;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::extract::rejection::RawPathParamsRejection;
use axum::extract::{RawPathParams, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodFilter, on};
use chrono::{DateTime, Utc};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::json;
use tracker::config::Config;

use crate::auth::{SteamPost, post_to_steam};
use crate::cache::Caches;
use crate::{Ctx, Error, Result};
use extract::{Call, Input};

pub use routes::{Access, ROUTES, Route};

/// Our largest request body is an account link and a name.
const MAX_BODY_BYTES: usize = 64 * 1024;

/// Everything the server needs. Tests replace the clock, Steam and the database opener.
pub struct AppState {
    pub config: Config,
    pub caches: Caches,
    pub now: Box<dyn Fn() -> DateTime<Utc> + Send + Sync>,
    pub post_to_steam: Box<SteamPost>,
    pub open_db: fn(&Path) -> rusqlite::Result<Connection>,
}

impl AppState {
    pub fn new(config: Config) -> Self {
        AppState {
            config,
            caches: Caches::default(),
            now: Box::new(Utc::now),
            post_to_steam: Box::new(post_to_steam),
            open_db: |path| tracker::db::connect(path),
        }
    }
}

/// The API, plus the web app when a build of it exists.
pub fn router(state: Arc<AppState>) -> Router {
    let mut router = Router::new();
    for route in ROUTES {
        let method = MethodFilter::try_from(route.method.clone()).expect("the table has only standard methods");
        let handler = move |State(state), path, request| answer(state, route, path, request);
        router = router.route(route.path, on(method, handler));
    }
    router = spa::add_routes(router, &state.config.frontend_dist);
    router.fallback(not_found).method_not_allowed_fallback(method_not_allowed).with_state(state)
}

/// Serve until Ctrl-C or SIGTERM, then let the requests in progress finish.
pub async fn serve(config: Config, addr: SocketAddr) -> std::io::Result<()> {
    let stopped = stop_signal()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!("serving on http://{}", listener.local_addr()?);
    axum::serve(listener, router(Arc::new(AppState::new(config))))
        .with_graceful_shutdown(async move {
            stopped.await;
            tracing::info!("shutting down");
        })
        .await
}

/// Finishes when the process is asked to stop.
#[cfg(unix)]
fn stop_signal() -> std::io::Result<impl Future<Output = ()> + Send + 'static> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut terminate = signal(SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    })
}

/// Windows has no SIGTERM, so Ctrl-C is the only request to stop.
#[cfg(not(unix))]
fn stop_signal() -> std::io::Result<impl Future<Output = ()> + Send + 'static> {
    Ok(async {
        // An error means Ctrl-C can't be watched; its default action still ends us.
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    })
}

/// Answer one API request.
async fn answer(
    state: Arc<AppState>,
    route: &'static Route,
    path: std::result::Result<RawPathParams, RawPathParamsRejection>,
    request: Request,
) -> Response {
    let Ok(path) = path else { return Error::Invalid("path: not valid UTF-8".into()).into_response() };
    let (parts, body) = request.into_parts();
    let Ok(body) = axum::body::to_bytes(body, MAX_BODY_BYTES).await else {
        return detail(StatusCode::PAYLOAD_TOO_LARGE, "Request body too large");
    };
    with_call(state, Input::new(&path, &parts, body), |call| route.access.answer(call)).await
}

/// Run one request's work with its own database connection. SQLite calls block, so this
/// happens on a thread that may block, and never on the ones that serve connections.
async fn with_call(
    state: Arc<AppState>,
    input: Input,
    work: impl FnOnce(&Call<'_>) -> Result<Response> + Send + 'static,
) -> Response {
    let outcome = tokio::task::spawn_blocking(move || {
        let conn = (state.open_db)(&state.config.db_path)?;
        let ctx = Ctx { conn: &conn, now: (state.now)(), caches: &state.caches, config: &state.config };
        work(&Call { ctx, state: &state, input: &input })
    })
    .await;
    match outcome {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => error.into_response(),
        Err(panic) => Error::Internal(format!("a request handler stopped: {panic}")).into_response(),
    }
}

// ── Responses ────────────────────────────────────────────────────────────────

fn json(body: impl Serialize) -> Result<Response> {
    let text = serde_json::to_vec(&body).map_err(|e| Error::Internal(format!("response is not JSON: {e}")))?;
    Ok(([(header::CONTENT_TYPE, "application/json")], text).into_response())
}

/// An error the page shows to the user as it is.
fn detail(status: StatusCode, message: &str) -> Response {
    (status, axum::Json(json!({ "detail": message }))).into_response()
}

async fn not_found() -> Response {
    detail(StatusCode::NOT_FOUND, "Not Found")
}

async fn method_not_allowed() -> Response {
    detail(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed")
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let message = self.to_string();
        let status = match &self {
            Error::Db(_) | Error::Internal(_) => {
                tracing::error!("request failed: {message}");
                // Plain text, so the page uses its own words and the cause stays in the log.
                return (StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error").into_response();
            }
            Error::Invalid(_) => {
                // A list tells the page that this is for developers, not for the user.
                let body = json!({ "detail": [{ "msg": message }] });
                return (StatusCode::UNPROCESSABLE_ENTITY, axum::Json(body)).into_response();
            }
            Error::BadRequest(_) => StatusCode::BAD_REQUEST,
            Error::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            Error::Forbidden(_) => StatusCode::FORBIDDEN,
            Error::NotFound(_) => StatusCode::NOT_FOUND,
            Error::Conflict(_) => StatusCode::CONFLICT,
            Error::Cooldown { .. } => StatusCode::TOO_MANY_REQUESTS,
        };
        let mut response = detail(status, &message);
        if let Error::Cooldown { retry_after_s, .. } = self {
            response.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(retry_after_s));
        }
        response
    }
}
