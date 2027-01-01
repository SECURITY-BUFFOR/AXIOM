//! HTTP layer: axum router, middleware (sessions, CSRF, security headers), extractors and routes.

pub mod csrf;
pub mod error;
pub mod extract;
pub mod headers;
pub mod openapi;
pub mod query;
pub mod routes;
pub mod session;

use std::net::SocketAddr;
use std::time::Duration;

use anyhow::Context as _;
use axiom_core::stopping::{GOODBYE, Stopping};
use axiom_core::{ApiError, AppContext};
use axum::Router;
use axum::extract::Request;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum_server::Handle;
use tower::Layer;
use tower_http::normalize_path::NormalizePathLayer;
use tower_http::trace::TraceLayer;
use tracing::Instrument as _;

use error::HttpError;

/// Build the full application router (without path normalisation; see [`serve_router`]).
pub fn build_router(ctx: AppContext) -> Router {
    build_router_with(ctx, Router::new())
}

/// The application router plus `extra` routes (plugins), all behind the same middleware.
pub fn build_router_with(ctx: AppContext, extra: Router<AppContext>) -> Router {
    extra
        .merge(routes::router(ctx.clone()))
        .layer(middleware::from_fn_with_state(
            ctx.clone(),
            csrf::csrf_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            ctx.clone(),
            session::session_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            ctx.clone(),
            headers::security_headers_middleware,
        ))
        .layer(middleware::from_fn(finish_changes))
        .layer(TraceLayer::new_for_http())
        .with_state(ctx)
}

/// Goes on with a change when the caller hangs up, so that nothing stays half done.
async fn finish_changes(request: Request, next: Next) -> Response {
    if request.method().is_safe() {
        return next.run(request).await;
    }
    let work = tokio::spawn(next.run(request).in_current_span());
    work.await
        .unwrap_or_else(|e| HttpError::from(ApiError::internal(e)).into_response())
}

/// A new connection must send its first request in this time.
const FIRST_REQUEST: Duration = Duration::from_secs(30);

/// Serves a router (see [`build_router_with`]) until the program is stopped.
pub async fn serve_router(
    router: Router,
    bind: SocketAddr,
    stopping: &Stopping,
) -> anyhow::Result<()> {
    // Trailing slashes are optional on every route (the reference API accepts both forms).
    let app = NormalizePathLayer::trim_trailing_slash().layer(router);
    let app = axum::ServiceExt::<Request>::into_make_service_with_connect_info::<SocketAddr>(app);
    let listener =
        std::net::TcpListener::bind(bind).with_context(|| format!("cannot listen on {bind}"))?;
    listener.set_nonblocking(true)?;
    tracing::info!("listening on http://{bind}");
    let handle = Handle::new();
    let (asked, ours) = (stopping.clone(), handle.clone());
    tokio::spawn(async move {
        asked.begun().await;
        ours.graceful_shutdown(Some(GOODBYE));
    });
    axum_server::from_tcp(listener)?
        .handle(handle)
        .first_request_timeout(FIRST_REQUEST)
        .serve(app)
        .await?;
    Ok(())
}
