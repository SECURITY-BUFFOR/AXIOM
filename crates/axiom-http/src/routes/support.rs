//! Small helpers shared by the route handlers: path ids, request bodies, list envelopes.

use axiom_core::pagination::Page;
use axiom_core::users::{User, UserService};
use axiom_core::{ApiError, AppContext};
use axum::Json;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::ApiResult;
use crate::extract::AuthUser;

/// A path id; malformed ids are "not found".
pub fn parse_id(s: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(s).map_err(|_| ApiError::not_found())
}

/// The account named by a `{uid}` path segment: `self`, the caller's own id, or another id.
pub async fn path_user(ctx: &AppContext, auth: &AuthUser, uid: &str) -> Result<User, ApiError> {
    if uid == "self" {
        return Ok(auth.user.clone());
    }
    let id = parse_id(uid)?;
    if id == auth.user.id {
        return Ok(auth.user.clone());
    }
    UserService::get(ctx, id)
        .await?
        .ok_or_else(ApiError::not_found)
}

/// Body as a JSON object (anything else is a validation error).
pub fn object(body: Value) -> Result<serde_json::Map<String, Value>, ApiError> {
    match body {
        Value::Object(m) => Ok(m),
        Value::Null => Ok(Default::default()),
        _ => Err(ApiError::validation("Expected a JSON object.")),
    }
}

/// A required text field.
pub fn required_str(body: &Value, key: &str) -> Result<String, ApiError> {
    match body.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        None | Some(Value::Null) => Err(ApiError::field(key, "This field is required.")),
        Some(_) => Err(ApiError::field(key, "Not a valid string.")),
    }
}

/// An optional text field.
pub fn optional_str(body: &Value, key: &str) -> Result<Option<String>, ApiError> {
    match body.get(key) {
        Some(Value::String(s)) => Ok(Some(s.clone())),
        None | Some(Value::Null) => Ok(None),
        Some(_) => Err(ApiError::field(key, "Not a valid string.")),
    }
}

/// An optional boolean field.
pub fn optional_bool(body: &Value, key: &str) -> Result<Option<bool>, ApiError> {
    match body.get(key) {
        Some(Value::Bool(b)) => Ok(Some(*b)),
        None | Some(Value::Null) => Ok(None),
        Some(_) => Err(ApiError::field(key, "Must be a valid boolean.")),
    }
}

pub fn created(v: Value) -> Response {
    (StatusCode::CREATED, Json(v)).into_response()
}

pub fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

pub fn ok(v: Value) -> ApiResult<Json<Value>> {
    Ok(Json(v))
}

/// `{next, previous, results}` with absolute URLs for the neighbouring pages.
pub fn paginated(
    ctx: &AppContext,
    headers: &HeaderMap,
    uri: &Uri,
    page: Page<Value>,
) -> Json<Value> {
    let link = |cursor: Option<String>| -> Value {
        let Some(cursor) = cursor else {
            return Value::Null;
        };
        let mut params: Vec<(String, String)> =
            form_urlencoded::parse(uri.query().unwrap_or("").as_bytes())
                .filter(|(k, _)| k != "cursor")
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
        params.push(("cursor".into(), cursor));
        let query = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(params)
            .finish();
        let mut url = crate::query::base_url(ctx, headers);
        url.push_str(uri.path());
        if !url.ends_with('/') {
            url.push('/');
        }
        url.push('?');
        url.push_str(&query);
        json!(url)
    };
    Json(json!({
        "next": link(page.next),
        "previous": link(page.previous),
        "results": page.items,
    }))
}

/// Absolute-URL builder for the current request.
pub fn links(ctx: &AppContext, headers: &HeaderMap) -> axiom_core::domain::Links {
    axiom_core::domain::Links::new(crate::query::base_url(ctx, headers))
}

/// `501 Not Implemented` for endpoints that come with a later part of the rewrite.
pub fn not_available() -> Response {
    (
        StatusCode::NOT_IMPLEMENTED,
        Json(json!({"detail": "Not available in this build yet.", "code": "not_implemented"})),
    )
        .into_response()
}

/// Reads a multipart upload: the `file` part and the other (text) fields.
pub async fn read_upload(
    mut mp: axum::extract::Multipart,
) -> Result<
    (
        axiom_core::files::Upload,
        std::collections::HashMap<String, String>,
    ),
    ApiError,
> {
    let bad = |e: axum::extract::multipart::MultipartError| ApiError::bad_request(e.body_text());
    let mut upload = axiom_core::files::Upload::default();
    let mut fields = std::collections::HashMap::new();
    let mut have_file = false;
    while let Some(field) = mp.next_field().await.map_err(bad)? {
        let name = field.name().unwrap_or_default().to_string();
        if name == "file" {
            upload.filename = field.file_name().map(str::to_string);
            upload.data = field.bytes().await.map_err(bad)?.to_vec();
            have_file = true;
        } else {
            let text = field.text().await.map_err(bad)?;
            fields.insert(name, text);
        }
    }
    if !have_file {
        return Err(ApiError::field("file", "No file was submitted."));
    }
    upload.name = fields.get("name").cloned();
    Ok((upload, fields))
}

/// The content of a stored file. Images and assets are shown inline, other files download.
pub fn file_response(file: &axiom_core::files::StoredFile, data: Vec<u8>) -> Response {
    use axum::http::header;
    let disposition = if file.kind() == axiom_core::files::FileKind::File {
        "attachment"
    } else {
        "inline"
    };
    let encoded = urlencoding::encode(&file.name).into_owned();
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, file.content_type()),
            (
                header::CONTENT_DISPOSITION,
                format!("{disposition}; filename*=UTF-8''{encoded}"),
            ),
            (header::CACHE_CONTROL, "private, max-age=0".to_string()),
        ],
        data,
    )
        .into_response()
}
