//! Serving the built web app from the same address as the API.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::extract::rejection::RawPathParamsRejection;
use axum::extract::{RawPathParams, Request, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use tower_http::services::{ServeDir, ServeFile};

use super::extract::Input;
use super::{AppState, detail, not_found, with_call};
use crate::{Error, meta};

struct Spa {
    /// The folder's real path, with links resolved.
    dist: PathBuf,
    /// The page shell, read once. Each request changes only its link-preview tags.
    index_html: String,
}

/// Add the web app's routes if it has been built. Without a build (in tests, or when the
/// frontend runs on its own server) only the API is served.
pub fn add_routes(router: Router<Arc<AppState>>, dist: &Path) -> Router<Arc<AppState>> {
    let Ok(dist) = dist.canonicalize() else { return router };
    let index_html = match std::fs::read_to_string(dist.join("index.html")) {
        Ok(html) => html,
        Err(e) => {
            tracing::error!("not serving the web app: {}/index.html: {e}", dist.display());
            return router;
        }
    };
    let assets = ServeDir::new(dist.join("assets"))
        .append_index_html_on_directories(false)
        .fallback(Router::new().fallback(not_found));
    let spa = Arc::new(Spa { dist, index_html });
    let page = move |State(state), path, request| serve_page(state, spa.clone(), path, request);
    router.nest_service("/assets", assets).route("/", get(page.clone())).route("/{*path}", get(page))
}

/// A real file from the build if there is one, else the shell: the web app's own router
/// then shows the right screen, so a deep link works on a first visit.
async fn serve_page(
    state: Arc<AppState>,
    spa: Arc<Spa>,
    path: Result<RawPathParams, RawPathParamsRejection>,
    request: Request,
) -> Response {
    let Ok(params) = path else { return not_found().await };
    let path = params.iter().next().map_or("", |(_, path)| path).to_string();
    if path.starts_with("api/") {
        // Every real API route has its own entry, so this one doesn't exist. It must not
        // answer a program with a web page.
        return detail(StatusCode::NOT_FOUND, "Not found");
    }
    if let Some(file) = file_in(&spa.dist, &path) {
        return match ServeFile::new(file).try_call(request).await {
            Ok(response) => response.into_response(),
            Err(e) => Error::Internal(format!("serving {path:?}: {e}")).into_response(),
        };
    }
    let input = Input::headers_only(request.headers().clone());
    let slots = state.slots.clone();
    with_call(state, slots, input, move |call| {
        Ok(Html(meta::render_index(&call.ctx, &spa.index_html, &path, call.ctx.user_id)).into_response())
    })
    .await
}

/// The file a path names, only if it really is inside the build folder. Resolving links
/// first is what stops a path from reaching anything else. Only plain names are looked up:
/// on Windows a path like `\\host\share` would already contact that host.
fn file_in(dist: &Path, path: &str) -> Option<PathBuf> {
    if !Path::new(path).components().all(|part| matches!(part, Component::Normal(_))) {
        return None;
    }
    let file = dist.join(path).canonicalize().ok()?;
    (file.starts_with(dist) && file.is_file()).then_some(file)
}
