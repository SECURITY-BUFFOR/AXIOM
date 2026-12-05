//! Backups (`/api/v1/utils/backup/`, `/api/v1/utils/backuplogs/`): status, creating and
//! downloading an encrypted backup, the backup log. Superusers in admin mode only.

use axiom_core::{ApiError, AppContext, backup};
use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::support::{paginated, required_str};
use crate::error::ApiResult;
use crate::extract::{ApiJson, AuthUser};
use crate::query::QueryParams;

pub async fn status(State(ctx): State<AppContext>, auth: AuthUser) -> ApiResult<Json<Value>> {
    auth.require_admin()?;
    Ok(Json(backup::status(&ctx).await?))
}

/// `{key}` → the encrypted backup as a download. The key must equal `BACKUP_KEY`.
pub async fn create(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    auth.require_admin()?;
    let key = required_str(&body, "key")?;
    backup::check_key(&ctx, Some(&key))?;
    let path = std::env::temp_dir().join(format!(
        "axiom-backup-{}.axiom-backup",
        axiom_crypto::hash::random_hex(8)
    ));
    let made = backup::create(&ctx, &path, Some(auth.user.id)).await;
    if let Err(e) = made {
        let _ = std::fs::remove_file(&path);
        return Err(e.into());
    }
    let file = tokio::fs::File::open(&path)
        .await
        .map_err(ApiError::internal);
    // The open file stays readable after its name is removed, so nothing is left behind
    // whether or not the download completes.
    let _ = std::fs::remove_file(&path);
    let file = file?;
    let name = format!(
        "axiom-{}.axiom-backup",
        chrono::Utc::now().format("%Y%m%d-%H%M%S")
    );
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        Body::from_stream(tokio_util::io::ReaderStream::new(file)),
    )
        .into_response())
}

/// The backup log, newest first: `{id, created, type, user}`.
pub async fn logs(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    q: QueryParams,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    auth.require_admin()?;
    let page = q.page();
    let rows = axiom_db::backups::list(&ctx.db.pool, page.offset, page.limit).await?;
    let page = page.finish(rows);
    let ids: Vec<uuid::Uuid> = page.items.iter().filter_map(|r| r.user_id).collect();
    let users = axiom_core::projects::ProjectService::load_users(&ctx, &ids).await?;
    let page = page.map(|r| {
        json!({
            "id": r.id,
            "created": r.created,
            "type": r.kind,
            "user": r.user_id.and_then(|u| users.get(&u)).map(|u| u.short_json()),
        })
    });
    Ok(paginated(&ctx, &headers, &uri, page))
}
