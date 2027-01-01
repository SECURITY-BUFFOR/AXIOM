//! AI assistant chats (`/api/v1/utils/chat/…`): threads of the signed-in user, runs and the
//! live event stream (server-sent events). The assistant itself lives in `axiom-ai`.

use axiom_ai::assistant;
use axiom_core::AppContext;
use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::header;
use axum::response::Response;
use futures_util::StreamExt as _;
use serde_json::{Map, Value, json};

use super::support::{no_content, parse_id};
use crate::error::ApiResult;
use crate::extract::{ApiJson, AuthUser};
use crate::query::QueryParams;

/// `GET /api/v1/utils/chat/?project=<id>`: the caller's threads.
pub async fn list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    q: QueryParams,
) -> ApiResult<Json<Value>> {
    let project = q
        .get("project")
        .filter(|p| !p.is_empty())
        .map(parse_id)
        .transpose()?;
    Ok(Json(json!(
        assistant::list(&ctx, &auth.caller(), project).await?
    )))
}

/// `POST /api/v1/utils/chat/`: start a run (new thread, next message or answers).
pub async fn start(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    ApiJson(input): ApiJson<Map<String, Value>>,
) -> ApiResult<Json<Value>> {
    Ok(Json(assistant::start(&ctx, &auth.caller(), &input).await?))
}

pub async fn detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        assistant::detail(&ctx, &auth.caller(), parse_id(&id)?).await?,
    ))
}

pub async fn delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    assistant::delete(&ctx, &auth.caller(), parse_id(&id)?).await?;
    Ok(no_content())
}

/// `POST …/cancel/`: stops the active run (404 when nothing runs).
pub async fn cancel(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    match assistant::cancel(&ctx, &auth.caller(), parse_id(&id)?).await? {
        Some(run_id) => Ok(Json(
            json!({"run_id": run_id, "status": axiom_ai::store::CANCELLED}),
        )),
        None => Err(axiom_core::ApiError::not_found().into()),
    }
}

/// `GET …/stream/`: server-sent events (snapshot, live events, final `run_status`).
pub async fn stream(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let rx = assistant::stream(&ctx, &auth.caller(), parse_id(&id)?).await?;
    // When the program stops, the page reads on from the one that comes after it.
    let end = ctx.stopping.clone();
    let body = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|chunk| (Ok::<_, std::convert::Infallible>(chunk), rx))
    })
    .take_until(async move { end.begun().await });
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .header("x-accel-buffering", "no")
        .body(Body::from_stream(body))
        .expect("static headers"))
}
