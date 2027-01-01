//! Share links of notes: managing them (`…/notes/{nid}/shareinfos/…` of project and personal
//! notes) and the public side (`/api/public/shareinfos/{sid}/…`).
//!
//! A client that entered the password of a link keeps a proof in its session
//! (`shared_notes.<sid>`); links without a password need nothing.

use axiom_core::files::FileKind;
use axiom_core::shares::{ShareAccess, ShareService};
use axiom_core::{ApiError, AppContext};
use axum::Json;
use axum::extract::{Multipart, Path, State};
use axum::response::Response;
use serde_json::{Value, json};
use uuid::Uuid;

use super::notes::{Nb, notebook};
use super::support::{created, file_response, no_content, object, parse_id, read_upload};
use crate::error::ApiResult;
use crate::extract::{ApiJson, AuthUser, TextJson};
use crate::session::Session;

const SESSION_KEY: &str = "shared_notes";

// ---- managing links ----

async fn list_impl(
    ctx: &AppContext,
    auth: &AuthUser,
    nb: Nb<'_>,
    nid: &str,
) -> ApiResult<Json<Value>> {
    let nb = notebook(ctx, auth, nb, false).await?;
    Ok(Json(json!(
        ShareService::list(ctx, &nb, parse_id(nid)?).await?
    )))
}

async fn create_impl(
    ctx: &AppContext,
    auth: &AuthUser,
    nb: Nb<'_>,
    nid: &str,
    body: Value,
) -> ApiResult<Response> {
    let nb = notebook(ctx, auth, nb, true).await?;
    Ok(created(
        ShareService::create(ctx, &auth.caller(), &nb, parse_id(nid)?, &object(body)?).await?,
    ))
}

async fn detail_impl(
    ctx: &AppContext,
    auth: &AuthUser,
    nb: Nb<'_>,
    nid: &str,
    sid: &str,
) -> ApiResult<Json<Value>> {
    let nb = notebook(ctx, auth, nb, false).await?;
    Ok(Json(
        ShareService::get(ctx, &nb, parse_id(nid)?, parse_id(sid)?).await?,
    ))
}

async fn update_impl(
    ctx: &AppContext,
    auth: &AuthUser,
    nb: Nb<'_>,
    nid: &str,
    sid: &str,
    body: Value,
) -> ApiResult<Json<Value>> {
    let change = object(body)?;
    // A link can also be closed when nothing else may change any more.
    let nb = notebook(ctx, auth, nb, !ShareService::only_revokes(&change)).await?;
    Ok(Json(
        ShareService::update(
            ctx,
            &auth.caller(),
            &nb,
            parse_id(nid)?,
            parse_id(sid)?,
            &change,
        )
        .await?,
    ))
}

async fn approve_impl(
    ctx: &AppContext,
    auth: &AuthUser,
    nb: Nb<'_>,
    nid: &str,
    sid: &str,
    body: Value,
) -> ApiResult<Json<Value>> {
    let nb = notebook(ctx, auth, nb, true).await?;
    Ok(Json(
        ShareService::approve_pending_files(
            ctx,
            &auth.caller(),
            &nb,
            parse_id(nid)?,
            parse_id(sid)?,
            &object(body)?,
        )
        .await?,
    ))
}

pub async fn project_list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, nid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    list_impl(&ctx, &auth, Nb::Project(&id), &nid).await
}

pub async fn project_create(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, nid)): Path<(String, String)>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    create_impl(&ctx, &auth, Nb::Project(&id), &nid, body).await
}

pub async fn project_detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, nid, sid)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    detail_impl(&ctx, &auth, Nb::Project(&id), &nid, &sid).await
}

pub async fn project_update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, nid, sid)): Path<(String, String, String)>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    update_impl(&ctx, &auth, Nb::Project(&id), &nid, &sid, body).await
}

pub async fn project_approve(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, nid, sid)): Path<(String, String, String)>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    approve_impl(&ctx, &auth, Nb::Project(&id), &nid, &sid, body).await
}

pub async fn user_list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, nid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    list_impl(&ctx, &auth, Nb::User(&uid), &nid).await
}

pub async fn user_create(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, nid)): Path<(String, String)>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    create_impl(&ctx, &auth, Nb::User(&uid), &nid, body).await
}

pub async fn user_detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, nid, sid)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    detail_impl(&ctx, &auth, Nb::User(&uid), &nid, &sid).await
}

pub async fn user_update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, nid, sid)): Path<(String, String, String)>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    update_impl(&ctx, &auth, Nb::User(&uid), &nid, &sid, body).await
}

pub async fn user_approve(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, nid, sid)): Path<(String, String, String)>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    approve_impl(&ctx, &auth, Nb::User(&uid), &nid, &sid, body).await
}

// ---- public side ----

async fn proof(session: &Session, sid: Uuid) -> Option<String> {
    session
        .snapshot()
        .await
        .get_object(SESSION_KEY)
        .get(&sid.to_string())
        .and_then(Value::as_str)
        .map(str::to_string)
}

async fn access(ctx: &AppContext, session: &Session, sid: &str) -> Result<ShareAccess, ApiError> {
    let sid = parse_id(sid)?;
    let proof = proof(session, sid).await;
    ShareService::access(ctx, sid, proof.as_deref()).await
}

pub async fn public_info(
    State(ctx): State<AppContext>,
    session: Session,
    Path(sid): Path<String>,
) -> ApiResult<Json<Value>> {
    let sid = parse_id(&sid)?;
    let proof = proof(&session, sid).await;
    Ok(Json(
        ShareService::public_info(&ctx, sid, proof.as_deref()).await?,
    ))
}

/// `POST …/auth/ {password}`.
pub async fn public_auth(
    State(ctx): State<AppContext>,
    session: Session,
    Path(sid): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let sid = parse_id(&sid)?;
    let password = body
        .get("password")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let (info, proof) = ShareService::authenticate(&ctx, sid, password).await?;
    if let Some(proof) = proof {
        let mut values = serde_json::Map::new();
        values.insert(sid.to_string(), json!(proof));
        session.0.lock().await.merge_object(SESSION_KEY, values);
    }
    Ok(Json(info))
}

pub async fn public_list(
    State(ctx): State<AppContext>,
    session: Session,
    Path(sid): Path<String>,
) -> ApiResult<Json<Value>> {
    let a = access(&ctx, &session, &sid).await?;
    Ok(Json(json!(ShareService::public_list(&ctx, &a).await?)))
}

pub async fn public_create(
    State(ctx): State<AppContext>,
    session: Session,
    Path(sid): Path<String>,
    TextJson(body): TextJson,
) -> ApiResult<Response> {
    let a = access(&ctx, &session, &sid).await?;
    Ok(created(
        ShareService::public_create(&ctx, &a, &object(body)?).await?,
    ))
}

pub async fn public_detail(
    State(ctx): State<AppContext>,
    session: Session,
    Path((sid, nid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let a = access(&ctx, &session, &sid).await?;
    Ok(Json(
        ShareService::public_get(&ctx, &a, parse_id(&nid)?).await?,
    ))
}

pub async fn public_update(
    State(ctx): State<AppContext>,
    session: Session,
    Path((sid, nid)): Path<(String, String)>,
    TextJson(body): TextJson,
) -> ApiResult<Json<Value>> {
    let a = access(&ctx, &session, &sid).await?;
    Ok(Json(
        ShareService::public_update(&ctx, &a, parse_id(&nid)?, &object(body)?).await?,
    ))
}

pub async fn public_delete(
    State(ctx): State<AppContext>,
    session: Session,
    Path((sid, nid)): Path<(String, String)>,
) -> ApiResult<Response> {
    let a = access(&ctx, &session, &sid).await?;
    ShareService::public_delete(&ctx, &a, parse_id(&nid)?).await?;
    Ok(no_content())
}

pub async fn public_drawing(
    State(ctx): State<AppContext>,
    session: Session,
    Path((sid, nid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let a = access(&ctx, &session, &sid).await?;
    Ok(Json(
        ShareService::public_drawing(&ctx, &a, parse_id(&nid)?).await?,
    ))
}

async fn public_file(
    ctx: &AppContext,
    session: &Session,
    sid: &str,
    kind: FileKind,
    name: &str,
) -> ApiResult<Response> {
    let a = access(ctx, session, sid).await?;
    let (f, data) = ShareService::public_file(ctx, &a, kind, name).await?;
    Ok(file_response(&f, data))
}

pub async fn public_image_by_name(
    State(ctx): State<AppContext>,
    session: Session,
    Path((sid, name)): Path<(String, String)>,
) -> ApiResult<Response> {
    public_file(&ctx, &session, &sid, FileKind::Image, &name).await
}

pub async fn public_file_by_name(
    State(ctx): State<AppContext>,
    session: Session,
    Path((sid, name)): Path<(String, String)>,
) -> ApiResult<Response> {
    public_file(&ctx, &session, &sid, FileKind::File, &name).await
}

async fn public_upload_kind(
    ctx: &AppContext,
    session: &Session,
    sid: &str,
    kind: Option<FileKind>,
    mp: Multipart,
) -> ApiResult<Response> {
    let a = access(ctx, session, sid).await?;
    a.require_write()?;
    let (upload, _) = read_upload(mp).await?;
    Ok(created(
        ShareService::public_upload(ctx, &a, kind, upload).await?,
    ))
}

/// `…/notes/upload/`: an image when the content is one, otherwise a file.
pub async fn public_upload(
    State(ctx): State<AppContext>,
    session: Session,
    Path(sid): Path<String>,
    mp: Multipart,
) -> ApiResult<Response> {
    public_upload_kind(&ctx, &session, &sid, None, mp).await
}

pub async fn public_image_upload(
    State(ctx): State<AppContext>,
    session: Session,
    Path(sid): Path<String>,
    mp: Multipart,
) -> ApiResult<Response> {
    public_upload_kind(&ctx, &session, &sid, Some(FileKind::Image), mp).await
}
