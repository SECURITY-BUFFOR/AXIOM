//! Notebooks: project notes (`/api/v1/pentestprojects/{id}/notes/…`), personal notes
//! (`/api/v1/pentestusers/{uid}/notes/…`, only for their owner) with their images and files,
//! notes export/import (`notes/v1`) and importing notes as default notes of a design.

use axiom_core::designs::DesignService;
use axiom_core::files::{self, FileKind};
use axiom_core::notes::{Actor, NoteService, Notebook};
use axiom_core::{ApiError, AppContext, notes_io};
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Multipart, Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::support::{
    created, file_response, no_content, object, parse_id, path_user, read_upload,
};
use crate::error::ApiResult;
use crate::extract::{ApiJson, AuthUser, TextJson};

/// A notebook named by the request path.
pub(crate) enum Nb<'a> {
    Project(&'a str),
    User(&'a str),
}

pub(crate) async fn notebook(
    ctx: &AppContext,
    auth: &AuthUser,
    nb: Nb<'_>,
    write: bool,
) -> Result<Notebook, ApiError> {
    let caller = auth.caller();
    match nb {
        Nb::Project(id) => NoteService::project_notebook(ctx, &caller, parse_id(id)?, write).await,
        Nb::User(uid) => {
            let user = path_user(ctx, auth, uid).await?;
            NoteService::user_notebook(&caller, &user)
        }
    }
}

/// An optional JSON object body (empty bodies are allowed).
fn optional_object(body: &Bytes) -> Result<serde_json::Map<String, Value>, ApiError> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Default::default());
    }
    let v: Value = serde_json::from_slice(body)
        .map_err(|e| ApiError::bad_request(format!("JSON parse error: {e}")))?;
    object(v)
}

fn archive_response(data: Vec<u8>, filename: &str) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/gzip".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            ),
        ],
        data,
    )
        .into_response()
}

// ---- shared implementations ----

async fn list_impl(ctx: &AppContext, auth: &AuthUser, nb: Nb<'_>) -> ApiResult<Json<Value>> {
    let nb = notebook(ctx, auth, nb, false).await?;
    Ok(Json(json!(NoteService::list_json(ctx, &nb).await?)))
}

async fn create_impl(
    ctx: &AppContext,
    auth: &AuthUser,
    nb: Nb<'_>,
    body: Value,
) -> ApiResult<Response> {
    let nb = notebook(ctx, auth, nb, true).await?;
    let caller = auth.caller();
    let n = NoteService::create(ctx, &nb, &Actor::User(&caller), &object(body)?, None).await?;
    Ok(created(NoteService::note_json(ctx, &nb, &n).await?))
}

async fn detail_impl(
    ctx: &AppContext,
    auth: &AuthUser,
    nb: Nb<'_>,
    nid: &str,
) -> ApiResult<Json<Value>> {
    let nb = notebook(ctx, auth, nb, false).await?;
    Ok(Json(NoteService::get_json(ctx, &nb, parse_id(nid)?).await?))
}

async fn update_impl(
    ctx: &AppContext,
    auth: &AuthUser,
    nb: Nb<'_>,
    nid: &str,
    body: Value,
) -> ApiResult<Json<Value>> {
    let nb = notebook(ctx, auth, nb, true).await?;
    let caller = auth.caller();
    let n = NoteService::update(
        ctx,
        &nb,
        &Actor::User(&caller),
        parse_id(nid)?,
        &object(body)?,
        None,
    )
    .await?;
    Ok(Json(NoteService::note_json(ctx, &nb, &n).await?))
}

async fn delete_impl(
    ctx: &AppContext,
    auth: &AuthUser,
    nb: Nb<'_>,
    nid: &str,
) -> ApiResult<Response> {
    let nb = notebook(ctx, auth, nb, true).await?;
    let caller = auth.caller();
    NoteService::delete(ctx, &nb, &Actor::User(&caller), parse_id(nid)?, None).await?;
    Ok(no_content())
}

async fn sort_impl(
    ctx: &AppContext,
    auth: &AuthUser,
    nb: Nb<'_>,
    body: Value,
) -> ApiResult<Json<Value>> {
    let nb = notebook(ctx, auth, nb, true).await?;
    let caller = auth.caller();
    Ok(Json(json!(
        NoteService::sort(ctx, &nb, &Actor::User(&caller), &body).await?
    )))
}

async fn copy_impl(
    ctx: &AppContext,
    auth: &AuthUser,
    nb: Nb<'_>,
    nid: &str,
) -> ApiResult<Response> {
    let nb = notebook(ctx, auth, nb, true).await?;
    let caller = auth.caller();
    let n = NoteService::copy(ctx, &nb, &Actor::User(&caller), parse_id(nid)?).await?;
    Ok(created(NoteService::note_json(ctx, &nb, &n).await?))
}

async fn drawing_impl(
    ctx: &AppContext,
    auth: &AuthUser,
    nb: Nb<'_>,
    nid: &str,
) -> ApiResult<Json<Value>> {
    let nb = notebook(ctx, auth, nb, false).await?;
    Ok(Json(NoteService::drawing(ctx, &nb, parse_id(nid)?).await?))
}

async fn export_impl(
    ctx: &AppContext,
    auth: &AuthUser,
    nb: Nb<'_>,
    nid: Option<&str>,
    body: &Bytes,
) -> ApiResult<Response> {
    let nb = notebook(ctx, auth, nb, false).await?;
    let opts = optional_object(body)?;
    let all = opts
        .get("export_all")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let root = nid.map(parse_id).transpose()?;
    let data = notes_io::export(ctx, &nb, root, all).await?;
    Ok(archive_response(data, "notes.tar.gz"))
}

async fn import_impl(
    ctx: &AppContext,
    auth: &AuthUser,
    nb: Nb<'_>,
    mp: Multipart,
) -> ApiResult<Response> {
    let nb = notebook(ctx, auth, nb, true).await?;
    let (upload, _) = read_upload(mp).await?;
    let caller = auth.caller();
    let notes = notes_io::import(ctx, &nb, &Actor::User(&caller), upload.data).await?;
    Ok(created(json!(notes)))
}

/// PDF of a notebook (or of one note with everything below it): every note becomes a
/// heading (nested by depth) followed by its text; drawings contribute their title only.
async fn export_pdf_impl(
    ctx: &AppContext,
    auth: &AuthUser,
    nb: Nb<'_>,
    nid: Option<&str>,
) -> ApiResult<Response> {
    let nb = notebook(ctx, auth, nb, false).await?;
    let root = nid.map(parse_id).transpose()?;
    let mut notes = NoteService::load_all(ctx, &nb).await?;
    if let Some(r) = root {
        let pairs: Vec<_> = notes.iter().map(|n| (n.id(), n.row.parent_id)).collect();
        if !pairs.iter().any(|(id, _)| *id == r) {
            return Err(ApiError::not_found().into());
        }
        let ids = axiom_core::notes::subtree_ids(&pairs, r);
        notes.retain(|n| ids.contains(&n.id()));
    }
    let notes = axiom_core::notes::tree_order(notes);
    let parent_of: std::collections::HashMap<_, _> =
        notes.iter().map(|n| (n.id(), n.row.parent_id)).collect();
    let depth = |id| {
        let mut d = 1u8;
        let mut cur = parent_of.get(&id).copied().flatten();
        while let Some(p) = cur.filter(|p| parent_of.contains_key(p)) {
            d = d.saturating_add(1);
            cur = parent_of.get(&p).copied().flatten();
        }
        d.min(6)
    };
    let parts: Vec<axiom_core::rendering::MarkdownPart> = notes
        .iter()
        .map(|n| axiom_core::rendering::MarkdownPart {
            title: if n.title.trim().is_empty() {
                "Untitled".to_string()
            } else {
                n.title.clone()
            },
            level: depth(n.id()),
            text: if n.is_drawing() {
                String::new()
            } else {
                n.text.clone()
            },
        })
        .collect();
    let title = match root.and_then(|r| notes.iter().find(|n| n.id() == r)) {
        Some(n) if !n.title.trim().is_empty() => n.title.clone(),
        _ => "Notes".to_string(),
    };
    let language = nb.project().map(|p| p.row.language.clone());
    let pdf = axiom_core::rendering::markdown_pdf(
        ctx,
        nb.files_owner(),
        &title,
        &title,
        &parts,
        language.as_deref(),
    )
    .await?;
    Ok(super::rendering::pdf_response(pdf))
}

// ---- project notes ----

pub async fn project_list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    list_impl(&ctx, &auth, Nb::Project(&id)).await
}

pub async fn project_create(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    TextJson(body): TextJson,
) -> ApiResult<Response> {
    create_impl(&ctx, &auth, Nb::Project(&id), body).await
}

pub async fn project_detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, nid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    detail_impl(&ctx, &auth, Nb::Project(&id), &nid).await
}

pub async fn project_update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, nid)): Path<(String, String)>,
    TextJson(body): TextJson,
) -> ApiResult<Json<Value>> {
    update_impl(&ctx, &auth, Nb::Project(&id), &nid, body).await
}

pub async fn project_delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, nid)): Path<(String, String)>,
) -> ApiResult<Response> {
    delete_impl(&ctx, &auth, Nb::Project(&id), &nid).await
}

pub async fn project_sort(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    sort_impl(&ctx, &auth, Nb::Project(&id), body).await
}

pub async fn project_copy(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, nid)): Path<(String, String)>,
) -> ApiResult<Response> {
    copy_impl(&ctx, &auth, Nb::Project(&id), &nid).await
}

pub async fn project_drawing(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, nid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    drawing_impl(&ctx, &auth, Nb::Project(&id), &nid).await
}

pub async fn project_export(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    export_impl(&ctx, &auth, Nb::Project(&id), None, &body).await
}

pub async fn project_export_one(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, nid)): Path<(String, String)>,
    body: Bytes,
) -> ApiResult<Response> {
    export_impl(&ctx, &auth, Nb::Project(&id), Some(&nid), &body).await
}

pub async fn project_import(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    mp: Multipart,
) -> ApiResult<Response> {
    import_impl(&ctx, &auth, Nb::Project(&id), mp).await
}

pub async fn project_export_pdf(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    export_pdf_impl(&ctx, &auth, Nb::Project(&id), None).await
}

pub async fn project_export_pdf_one(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((id, nid)): Path<(String, String)>,
) -> ApiResult<Response> {
    export_pdf_impl(&ctx, &auth, Nb::Project(&id), Some(&nid)).await
}

// ---- personal notes ----

pub async fn user_list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
) -> ApiResult<Json<Value>> {
    list_impl(&ctx, &auth, Nb::User(&uid)).await
}

pub async fn user_create(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
    TextJson(body): TextJson,
) -> ApiResult<Response> {
    create_impl(&ctx, &auth, Nb::User(&uid), body).await
}

pub async fn user_detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, nid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    detail_impl(&ctx, &auth, Nb::User(&uid), &nid).await
}

pub async fn user_update(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, nid)): Path<(String, String)>,
    TextJson(body): TextJson,
) -> ApiResult<Json<Value>> {
    update_impl(&ctx, &auth, Nb::User(&uid), &nid, body).await
}

pub async fn user_delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, nid)): Path<(String, String)>,
) -> ApiResult<Response> {
    delete_impl(&ctx, &auth, Nb::User(&uid), &nid).await
}

pub async fn user_sort(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    sort_impl(&ctx, &auth, Nb::User(&uid), body).await
}

pub async fn user_copy(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, nid)): Path<(String, String)>,
) -> ApiResult<Response> {
    copy_impl(&ctx, &auth, Nb::User(&uid), &nid).await
}

pub async fn user_drawing(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, nid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    drawing_impl(&ctx, &auth, Nb::User(&uid), &nid).await
}

pub async fn user_export(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    export_impl(&ctx, &auth, Nb::User(&uid), None, &body).await
}

pub async fn user_export_one(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, nid)): Path<(String, String)>,
    body: Bytes,
) -> ApiResult<Response> {
    export_impl(&ctx, &auth, Nb::User(&uid), Some(&nid), &body).await
}

pub async fn user_import(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
    mp: Multipart,
) -> ApiResult<Response> {
    import_impl(&ctx, &auth, Nb::User(&uid), mp).await
}

pub async fn user_export_pdf(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
) -> ApiResult<Response> {
    export_pdf_impl(&ctx, &auth, Nb::User(&uid), None).await
}

pub async fn user_export_pdf_one(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, nid)): Path<(String, String)>,
) -> ApiResult<Response> {
    export_pdf_impl(&ctx, &auth, Nb::User(&uid), Some(&nid)).await
}

// ---- images and files of personal notes ----

async fn user_files_list(
    ctx: &AppContext,
    auth: &AuthUser,
    uid: &str,
    kind: FileKind,
) -> ApiResult<Json<Value>> {
    let nb = notebook(ctx, auth, Nb::User(uid), false).await?;
    let list = files::list(ctx, nb.files_owner(), kind).await?;
    Ok(Json(json!(
        list.iter().map(|f| f.json()).collect::<Vec<_>>()
    )))
}

async fn user_files_upload(
    ctx: &AppContext,
    auth: &AuthUser,
    uid: &str,
    kind: Option<FileKind>,
    mp: Multipart,
) -> ApiResult<Response> {
    let nb = notebook(ctx, auth, Nb::User(uid), true).await?;
    let (upload, _) = read_upload(mp).await?;
    let f = match kind {
        Some(k) => files::upload(ctx, nb.files_owner(), k, upload, Some(auth.user.id)).await?,
        None => files::upload_auto(ctx, nb.files_owner(), upload, Some(auth.user.id)).await?,
    };
    Ok(created(f.json()))
}

async fn user_file_by_name(
    ctx: &AppContext,
    auth: &AuthUser,
    uid: &str,
    kind: FileKind,
    name: &str,
) -> ApiResult<Response> {
    let nb = notebook(ctx, auth, Nb::User(uid), false).await?;
    let f = files::get_by_name(ctx, nb.files_owner(), kind, name).await?;
    let data = files::content(ctx, &f).await?;
    Ok(file_response(&f, data))
}

async fn user_file_by_id(
    ctx: &AppContext,
    auth: &AuthUser,
    uid: &str,
    kind: FileKind,
    id: &str,
) -> ApiResult<Response> {
    let nb = notebook(ctx, auth, Nb::User(uid), false).await?;
    let f = files::get(ctx, nb.files_owner(), kind, parse_id(id)?).await?;
    let data = files::content(ctx, &f).await?;
    Ok(file_response(&f, data))
}

async fn user_file_delete(
    ctx: &AppContext,
    auth: &AuthUser,
    uid: &str,
    kind: FileKind,
    id: &str,
) -> ApiResult<Response> {
    let nb = notebook(ctx, auth, Nb::User(uid), true).await?;
    files::delete(ctx, nb.files_owner(), kind, parse_id(id)?).await?;
    Ok(no_content())
}

pub async fn user_image_list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
) -> ApiResult<Json<Value>> {
    user_files_list(&ctx, &auth, &uid, FileKind::Image).await
}

pub async fn user_image_upload(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
    mp: Multipart,
) -> ApiResult<Response> {
    user_files_upload(&ctx, &auth, &uid, Some(FileKind::Image), mp).await
}

pub async fn user_image_by_name(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, name)): Path<(String, String)>,
) -> ApiResult<Response> {
    user_file_by_name(&ctx, &auth, &uid, FileKind::Image, &name).await
}

pub async fn user_image_detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    user_file_by_id(&ctx, &auth, &uid, FileKind::Image, &id).await
}

pub async fn user_image_delete(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    user_file_delete(&ctx, &auth, &uid, FileKind::Image, &id).await
}

pub async fn user_file_list(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
) -> ApiResult<Json<Value>> {
    user_files_list(&ctx, &auth, &uid, FileKind::File).await
}

pub async fn user_file_upload(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
    mp: Multipart,
) -> ApiResult<Response> {
    user_files_upload(&ctx, &auth, &uid, Some(FileKind::File), mp).await
}

pub async fn user_file_get_by_name(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, name)): Path<(String, String)>,
) -> ApiResult<Response> {
    user_file_by_name(&ctx, &auth, &uid, FileKind::File, &name).await
}

pub async fn user_file_detail(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    user_file_by_id(&ctx, &auth, &uid, FileKind::File, &id).await
}

pub async fn user_file_delete_route(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path((uid, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    user_file_delete(&ctx, &auth, &uid, FileKind::File, &id).await
}

/// `…/notes/upload/`: an image when the content is one, otherwise a file.
pub async fn user_upload(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
    mp: Multipart,
) -> ApiResult<Response> {
    user_files_upload(&ctx, &auth, &uid, None, mp).await
}

// ---- designs ----

/// `POST /api/v1/projecttypes/{id}/import-notes/`: a `notes/v1` archive as default notes.
pub async fn design_import_notes(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    mp: Multipart,
) -> ApiResult<Response> {
    let (caller, id) = (auth.caller(), parse_id(&id)?);
    DesignService::get_writable(&ctx, &caller, id).await?;
    let (upload, _) = read_upload(mp).await?;
    let notes = notes_io::import_into_design(&ctx, &caller, id, upload.data).await?;
    Ok(created(json!(notes)))
}
