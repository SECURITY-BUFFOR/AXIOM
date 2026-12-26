//! Report rendering endpoints (spec S05, publishing in S10): design preview, project preview,
//! PDF generation and markdown fields as HTML.

use axiom_core::rendering;
use axiom_core::{ApiError, AppContext};
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value};

use super::support::parse_id;
use crate::error::ApiResult;
use crate::extract::AuthUser;

/// The request body as a JSON object; an empty body is `{}`.
fn body_object(body: &Bytes) -> Result<Map<String, Value>, ApiError> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(Value::Null) => Ok(Map::new()),
        Ok(_) => Err(ApiError::validation("Expected a JSON object.")),
        Err(e) => Err(ApiError::bad_request(format!("Invalid JSON: {e}"))),
    }
}

/// `POST /api/v1/projecttypes/{id}/preview/`.
pub async fn design_preview(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let overrides = body_object(&body)?;
    Ok(Json(
        rendering::design_preview(&ctx, &auth.caller(), parse_id(&id)?, &overrides).await?,
    ))
}

/// `POST /api/v1/pentestprojects/{id}/preview/`.
pub async fn project_preview(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        rendering::project_preview(&ctx, &auth.caller(), parse_id(&id)?).await?,
    ))
}

/// `Content-Disposition` for a download name (ASCII fallback plus the UTF-8 form).
pub fn attachment_disposition(filename: &str) -> String {
    let ascii: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "attachment; filename=\"{ascii}\"; filename*=UTF-8''{}",
        urlencoding::encode(filename)
    )
}

/// A PDF download response.
pub fn pdf_response(pdf: rendering::GeneratedPdf) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/pdf".to_string()),
            (
                header::CONTENT_DISPOSITION,
                attachment_disposition(&pdf.filename),
            ),
            (header::CACHE_CONTROL, "private, no-store".to_string()),
        ],
        pdf.data,
    )
        .into_response()
}

/// `POST /api/v1/pentestprojects/{id}/generate/` with `{password?}`: the PDF as a download.
pub async fn project_generate(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    let body = body_object(&body)?;
    let password = match body.get("password") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return Err(ApiError::field("password", "Expected a string.").into()),
    };
    let pdf = rendering::project_generate(&ctx, &auth.caller(), parse_id(&id)?, password).await?;
    Ok(pdf_response(pdf))
}

/// `POST /api/v1/pentestprojects/{id}/md2html/`.
pub async fn project_md2html(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        rendering::project_md2html(&ctx, &auth.caller(), parse_id(&id)?).await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disposition_has_ascii_and_utf8_names() {
        assert_eq!(
            attachment_disposition("custom-name.pdf"),
            "attachment; filename=\"custom-name.pdf\"; filename*=UTF-8''custom-name.pdf"
        );
        let d = attachment_disposition("Bericht \"Ä\".pdf");
        assert!(d.contains("filename=\"Bericht ___.pdf\""), "{d}");
        assert!(
            d.contains("filename*=UTF-8''Bericht%20%22%C3%84%22.pdf"),
            "{d}"
        );
    }
}
