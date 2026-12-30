//! Service endpoints: API indexes, health check, public settings, dynamic configuration,
//! audit log and periodic tasks.

use axiom_core::configuration::ConfigurationService;
use axiom_core::{AppContext, audit, public_settings, tasks, updates};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::support::object;
use crate::error::ApiResult;
use crate::extract::{ApiJson, AuthUser, OptionalAuthUser};
use crate::query::QueryParams;

pub async fn public_index() -> Json<Value> {
    Json(json!({
        "settings": "/api/public/utils/settings/",
        "healthcheck": "/api/public/utils/healthcheck/",
        "openapi": "/api/public/utils/openapi/",
        "swagger-ui": "/api/public/utils/swagger-ui/",
    }))
}

pub async fn api_index() -> Json<Value> {
    Json(json!({
        "pentestusers": "/api/v1/pentestusers/",
        "projecttypes": "/api/v1/projecttypes/",
        "pentestprojects": "/api/v1/pentestprojects/",
        "archivedprojects": "/api/v1/archivedprojects/",
        "findingtemplates": "/api/v1/findingtemplates/",
        "utils": "/api/v1/utils/",
        "auth": "/api/v1/auth/",
        "configuration": "/api/v1/utils/configuration/",
        "healthcheck": "/api/v1/utils/healthcheck/",
    }))
}

/// Database reachable, migrations applied, cache (Redis) reachable when configured.
pub async fn healthcheck(State(ctx): State<AppContext>) -> Response {
    let database = ctx.db.ping().await;
    let migrations = database && ctx.db.migrations_applied().await.unwrap_or(false);
    let cache = match &ctx.redis {
        Some(_) => ctx.redis_ping().await,
        None => ctx.settings.redis_url.is_none(),
    };
    let status = if database && migrations && cache {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        Json(json!({"database": database, "migrations": migrations, "cache": cache})),
    )
        .into_response()
}

pub async fn settings(
    State(ctx): State<AppContext>,
    OptionalAuthUser(auth): OptionalAuthUser,
) -> ApiResult<Json<Value>> {
    let mut settings = public_settings::build(&ctx, auth.as_ref().map(|a| &a.user));
    // Also while superuser mode is off. Nobody else learns that this server is old.
    if auth.is_some_and(|a| a.user.is_superuser) {
        settings["update"] = json!(updates::available(&ctx).await?);
    }
    Ok(Json(settings))
}

pub async fn configuration(
    State(ctx): State<AppContext>,
    auth: AuthUser,
) -> ApiResult<Json<Value>> {
    auth.require_admin()?;
    Ok(Json(Value::Object(ConfigurationService::values(&ctx))))
}

pub async fn configuration_definition(
    State(ctx): State<AppContext>,
    auth: AuthUser,
) -> ApiResult<Json<Value>> {
    auth.require_admin()?;
    Ok(Json(ConfigurationService::definition(&ctx)))
}

pub async fn configuration_update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    auth.require_admin()?;
    let values = ConfigurationService::update(&ctx, object(body)?, Some(&auth.user)).await?;
    Ok(Json(Value::Object(values)))
}

pub async fn auditlog(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    q: QueryParams,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    auth.require_admin()?;
    let page = audit::list(&ctx, q.get("type").filter(|t| !t.is_empty()), q.page()).await?;
    Ok(super::support::paginated(&ctx, &headers, &uri, page))
}

pub async fn periodictasks(
    State(ctx): State<AppContext>,
    auth: AuthUser,
) -> ApiResult<Json<Value>> {
    auth.require_admin()?;
    Ok(Json(json!(tasks::status_json(&ctx).await?)))
}

pub async fn periodictask_run(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    auth.require_admin()?;
    tasks::run_now(&ctx, &id).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({"id": id, "status": "queued"})),
    )
        .into_response())
}
