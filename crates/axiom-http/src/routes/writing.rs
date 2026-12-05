//! Writing aids: the CWE catalogue (`/api/v1/utils/cwes/`) and spell checking
//! (`/api/v1/utils/spellcheck/`, `/api/v1/utils/spellcheck/words/`).

use axiom_core::AppContext;
use axum::Json;
use axum::extract::State;
use serde_json::{Value, json};

use super::support::object;
use crate::error::ApiResult;
use crate::extract::{ApiJson, AuthUser};

/// Every CWE entry: `[{id, name, description, parent}]`, ordered by id.
pub async fn cwes(_auth: AuthUser) -> Json<Value> {
    Json(Value::Array(
        axiom_fields::cwe::all()
            .iter()
            .map(|c| {
                json!({
                    "id": c.id,
                    "name": c.name,
                    "description": c.description,
                    "parent": c.parent,
                })
            })
            .collect(),
    ))
}

pub async fn spellcheck(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let body = object(body)?;
    Ok(Json(
        axiom_core::spellcheck::check(&ctx, &auth.caller(), &body).await?,
    ))
}

pub async fn spellcheck_add_word(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let body = object(body)?;
    Ok(Json(
        axiom_core::spellcheck::add_word(&ctx, &auth.caller(), &body).await?,
    ))
}
