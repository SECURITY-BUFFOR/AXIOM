//! Comments on fields of a project (`/api/v1/pentestprojects/{id}/comments/…`).

use axiom_core::AppContext;
use axiom_core::comments::{CommentFilter, CommentService};
use axiom_core::projects::ProjectService;
use axum::Json;
use axum::extract::{Path, State};
use axum::response::Response;
use serde_json::{Value, json};

use super::support::{created, no_content, object, parse_id};
use crate::error::ApiResult;
use crate::extract::{ApiJson, AuthUser};
use crate::query::QueryParams;

/// `?status=open|resolved`, `?finding=<id>`, `?section=<key>`, `?path=<prefix>`.
pub async fn list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    q: QueryParams,
) -> ApiResult<Json<Value>> {
    let f = CommentFilter {
        status: q
            .get("status")
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        finding: q
            .get("finding")
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        section: q
            .get("section")
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        path: q.get("path").filter(|s| !s.is_empty()).map(str::to_string),
    };
    Ok(Json(json!(
        CommentService::list(&ctx, &auth.caller(), parse_id(&id)?, &f).await?
    )))
}

pub async fn create(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    let caller = auth.caller();
    let p = ProjectService::get_visible(&ctx, &caller, parse_id(&id)?).await?;
    Ok(created(
        CommentService::create(&ctx, &caller, &p, &object(body)?).await?,
    ))
}

pub async fn detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, cid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        CommentService::get(&ctx, &auth.caller(), parse_id(&id)?, parse_id(&cid)?).await?,
    ))
}

pub async fn update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, cid)): Path<(String, String)>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        CommentService::update(
            &ctx,
            &auth.caller(),
            parse_id(&id)?,
            parse_id(&cid)?,
            &object(body)?,
        )
        .await?,
    ))
}

pub async fn delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, cid)): Path<(String, String)>,
) -> ApiResult<Response> {
    CommentService::delete(&ctx, &auth.caller(), parse_id(&id)?, parse_id(&cid)?).await?;
    Ok(no_content())
}

/// `POST …/resolve/ {status?}` (resolves by default; `"open"` reopens).
pub async fn resolve(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, cid)): Path<(String, String)>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Value>> {
    let input = if body.iter().all(u8::is_ascii_whitespace) {
        Default::default()
    } else {
        object(
            serde_json::from_slice(&body)
                .map_err(|e| axiom_core::ApiError::bad_request(format!("JSON parse error: {e}")))?,
        )?
    };
    Ok(Json(
        CommentService::resolve(
            &ctx,
            &auth.caller(),
            parse_id(&id)?,
            parse_id(&cid)?,
            &input,
        )
        .await?,
    ))
}

pub async fn answer_list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, cid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(
        CommentService::answers(&ctx, &auth.caller(), parse_id(&id)?, parse_id(&cid)?).await?
    )))
}

pub async fn answer_create(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, cid)): Path<(String, String)>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    Ok(created(
        CommentService::create_answer(
            &ctx,
            &auth.caller(),
            parse_id(&id)?,
            parse_id(&cid)?,
            &object(body)?,
        )
        .await?,
    ))
}

pub async fn answer_detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, cid, aid)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        CommentService::answer(
            &ctx,
            &auth.caller(),
            parse_id(&id)?,
            parse_id(&cid)?,
            parse_id(&aid)?,
        )
        .await?,
    ))
}

pub async fn answer_update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, cid, aid)): Path<(String, String, String)>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        CommentService::update_answer(
            &ctx,
            &auth.caller(),
            parse_id(&id)?,
            parse_id(&cid)?,
            parse_id(&aid)?,
            &object(body)?,
        )
        .await?,
    ))
}

pub async fn answer_delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, cid, aid)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    CommentService::delete_answer(
        &ctx,
        &auth.caller(),
        parse_id(&id)?,
        parse_id(&cid)?,
        parse_id(&aid)?,
    )
    .await?;
    Ok(no_content())
}
