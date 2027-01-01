//! Project fieldwork (`/api/v1/pentestprojects/{id}/fieldwork/…`): working files in folders.

use axiom_core::fieldwork::{FieldworkService, Target};
use axiom_core::projects::ProjectService;
use axiom_core::{ApiError, AppContext};
use axum::Json;
use axum::extract::{Multipart, Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use uuid::Uuid;

use super::rendering::attachment_disposition;
use super::support::{
    USER_FILE_CSP, created, no_content, optional_str, parse_id, read_upload, required_str,
    user_file_type,
};
use crate::error::ApiResult;
use crate::extract::{ApiJson, AuthUser};
use crate::query::QueryParams;

/// A folder id from a request (`null`, empty or missing: the top level).
fn folder_id(value: Option<&str>) -> Result<Option<Uuid>, ApiError> {
    match value.map(str::trim) {
        None | Some("") | Some("null") => Ok(None),
        Some(s) => Uuid::parse_str(s)
            .map(Some)
            .map_err(|_| ApiError::field("parent", "The target folder does not exist.")),
    }
}

fn json_folder(body: &Value) -> Result<Option<Uuid>, ApiError> {
    match body.get("parent") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => folder_id(Some(s)),
        Some(_) => Err(ApiError::field(
            "parent",
            "The target folder does not exist.",
        )),
    }
}

pub async fn list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(
        FieldworkService::list(&ctx, &auth.caller(), parse_id(&id)?).await?
    )))
}

pub async fn create_folder(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    let name = required_str(&body, "name")?;
    let parent = json_folder(&body)?;
    let item = FieldworkService::create_folder(&ctx, &auth.caller(), parse_id(&id)?, parent, &name)
        .await?;
    Ok(created(item))
}

/// Multipart `file`, optional `parent` (folder id) and `name` (instead of the file name).
pub async fn upload(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    mp: Multipart,
) -> ApiResult<Response> {
    let pid = parse_id(&id)?;
    ProjectService::get_writable(&ctx, &auth.caller(), pid).await?;
    let (upload, fields) = read_upload(mp).await?;
    let parent = folder_id(fields.get("parent").map(String::as_str))?;
    let name = upload
        .name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .or_else(|| upload.filename.clone())
        .unwrap_or_else(|| "upload".to_string());
    let item =
        FieldworkService::upload(&ctx, &auth.caller(), pid, parent, &name, upload.data).await?;
    Ok(created(item))
}

/// `PATCH {name?, parent?}`: rename and/or move (`parent: null` moves to the top level).
pub async fn update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, item)): Path<(String, String)>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let name = optional_str(&body, "name")?;
    let target = if body.get("parent").is_some() {
        Target::Folder(json_folder(&body)?)
    } else {
        Target::Keep
    };
    Ok(Json(
        FieldworkService::update(
            &ctx,
            &auth.caller(),
            parse_id(&id)?,
            parse_id(&item)?,
            name.as_deref(),
            target,
        )
        .await?,
    ))
}

pub async fn delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, item)): Path<(String, String)>,
) -> ApiResult<Response> {
    FieldworkService::delete(&ctx, &auth.caller(), parse_id(&id)?, parse_id(&item)?).await?;
    Ok(no_content())
}

/// Raster images that may be shown inline (`?inline`, for the preview); everything else is a
/// download.
fn inline_image_type(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => return None,
    })
}

pub async fn download(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, item)): Path<(String, String)>,
    q: QueryParams,
) -> ApiResult<Response> {
    let (name, data) =
        FieldworkService::download(&ctx, &auth.caller(), parse_id(&id)?, parse_id(&item)?).await?;
    let inline = q
        .get("inline")
        .is_some()
        .then(|| inline_image_type(&name))
        .flatten();
    let (content_type, disposition) = match inline {
        Some(t) => (
            t.to_string(),
            format!("inline; filename*=UTF-8''{}", urlencoding::encode(&name)),
        ),
        None => (user_file_type(&name).0, attachment_disposition(&name)),
    };
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type),
            (header::CONTENT_DISPOSITION, disposition),
            (header::CACHE_CONTROL, "private, no-store".to_string()),
            (header::CONTENT_SECURITY_POLICY, USER_FILE_CSP.to_string()),
        ],
        data,
    )
        .into_response())
}

/// `GET …/fieldwork/archive/?folder=<id>`: a folder (or everything) as `.tar.gz`.
pub async fn archive(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    q: QueryParams,
) -> ApiResult<Response> {
    let folder = match q.get("folder").map(str::trim) {
        None | Some("") | Some("null") => None,
        Some(s) => Some(parse_id(s)?),
    };
    let (name, data) =
        FieldworkService::archive(&ctx, &auth.caller(), parse_id(&id)?, folder).await?;
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/gzip".to_string()),
            (header::CONTENT_DISPOSITION, attachment_disposition(&name)),
            (header::CACHE_CONTROL, "private, no-store".to_string()),
        ],
        data,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_ids() {
        assert_eq!(folder_id(None).unwrap(), None);
        assert_eq!(folder_id(Some(" null ")).unwrap(), None);
        assert!(folder_id(Some("../etc")).is_err());
        let id = Uuid::new_v4();
        assert_eq!(folder_id(Some(&id.to_string())).unwrap(), Some(id));
    }

    #[test]
    fn only_raster_images_inline() {
        assert_eq!(inline_image_type("a.PNG"), Some("image/png"));
        assert_eq!(inline_image_type("a.svg"), None);
        assert_eq!(inline_image_type("page.html"), None);
    }
}
