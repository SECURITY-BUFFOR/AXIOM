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

use axiom_core::{ApiError, AppContext};
use axum::Router;
use axum::extract::Request;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use tower::Layer;
use tower_http::normalize_path::NormalizePathLayer;
use tower_http::trace::TraceLayer;
use tracing::Instrument as _;

use error::HttpError;

pub type AppState = AppContext;

/// Build the full application router (without path normalisation; see [`serve`]).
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

/// Run the server until SIGINT/SIGTERM.
pub async fn serve(ctx: AppContext, bind: SocketAddr) -> anyhow::Result<()> {
    serve_router(build_router(ctx), bind).await
}

/// Serve a prepared router (see [`build_router_with`]).
pub async fn serve_router(router: Router, bind: SocketAddr) -> anyhow::Result<()> {
    // Trailing slashes are optional on every route (the reference API accepts both forms).
    let app = NormalizePathLayer::trim_trailing_slash().layer(router);
    let listener = tokio::net::TcpListener::bind(bind).await?;
    tracing::info!("listening on http://{bind}");
    axum::serve(
        listener,
        axum::ServiceExt::<Request>::into_make_service_with_connect_info::<SocketAddr>(app),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("shutdown signal received");
}
