//! The route table.
//!
//! Conventions: paths are written without the trailing slash (requests with and without it
//! reach the same route, see `serve_router`); `{name}` is a path parameter. One `.route()`
//! call per path, with the handler written as `module::function`: `openapi.rs` reads this
//! file to describe the API, so routes registered elsewhere do not appear in the OpenAPI
//! description.

pub mod archiving;
pub mod auth;
pub mod backup;
pub mod chat;
pub mod collab;
pub mod comments;
pub mod designs;
pub mod fieldwork;
pub mod groups;
pub mod history;
pub mod notes;
pub mod notices;
pub mod projects;
pub mod rendering;
pub mod shares;
pub mod spa;
pub mod support;
pub mod templates;
pub mod transfer;
pub mod users;
pub mod usersub;
pub mod utils;
pub mod writing;

use axiom_core::AppContext;
use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{get, patch, post};
use tower::Layer as _;
use tower_http::compression::CompressionLayer;
use tower_http::services::ServeDir;

/// Every route of the application (state supplied by the caller).
pub fn router(ctx: AppContext) -> Router<AppContext> {
    let static_dir = ctx.settings.frontend_dir.join("static");
    Router::new()
        .merge(public_routes())
        .merge(auth_routes())
        .merge(user_routes())
        .merge(utility_routes())
        .merge(project_routes())
        .merge(design_routes())
        .merge(template_routes())
        .merge(note_routes())
        .merge(comment_and_history_routes())
        .merge(archive_routes())
        .merge(collaboration_routes())
        .merge(misc_routes())
        .merge(render_routes())
        // Only these files: the size of a compressed answer tells about the secrets in it.
        .nest_service(
            "/static",
            CompressionLayer::new().layer(ServeDir::new(static_dir)),
        )
        .fallback(spa::fallback)
        .method_not_allowed_fallback(spa::method_not_allowed)
}

fn public_routes() -> Router<AppContext> {
    Router::new()
        .route("/api/public", get(utils::public_index))
        .route("/api/public/utils", get(utils::public_index))
        .route("/api/public/utils/healthcheck", get(utils::healthcheck))
        .route("/api/public/utils/settings", get(utils::settings))
        .route("/api/public/utils/openapi", get(crate::openapi::openapi))
        .route(
            "/api/public/utils/swagger-ui",
            get(crate::openapi::overview),
        )
}

fn auth_routes() -> Router<AppContext> {
    Router::new()
        .route("/api/v1/auth/login", post(auth::login))
        .route("/api/v1/auth/login/code", post(auth::login_code))
        .route(
            "/api/v1/auth/login/change-password",
            post(auth::login_change_password),
        )
        .route(
            "/api/v1/auth/login/fido2/begin",
            post(auth::login_fido2_begin),
        )
        .route(
            "/api/v1/auth/login/fido2/complete",
            post(auth::login_fido2_complete),
        )
        .route(
            "/api/v1/auth/login/remoteuser",
            post(auth::login_remoteuser),
        )
        .route(
            "/api/v1/auth/login/oidc/{provider}/begin",
            get(auth::login_oidc_begin),
        )
        .route(
            "/api/v1/auth/login/oidc/{provider}/complete",
            get(auth::login_oidc_complete),
        )
        .route("/api/v1/auth/logout", post(auth::logout))
        .route("/api/v1/auth/forgot-password", post(auth::forgot_password))
        .route(
            "/api/v1/auth/forgot-password/check",
            post(auth::forgot_password_check),
        )
        .route(
            "/api/v1/auth/forgot-password/reset",
            post(auth::forgot_password_reset),
        )
}

fn user_routes() -> Router<AppContext> {
    Router::new()
        .route("/api/v1/pentestusers", get(users::list).post(users::create))
        .route(
            "/api/v1/pentestusers/self",
            get(users::get_self)
                .put(users::update_self)
                .patch(users::update_self),
        )
        .route(
            "/api/v1/pentestusers/self/change-password",
            post(users::change_password),
        )
        .route(
            "/api/v1/pentestusers/self/admin/enable",
            post(users::admin_enable),
        )
        .route(
            "/api/v1/pentestusers/self/admin/disable",
            post(users::admin_disable),
        )
        .route(
            "/api/v1/pentestusers/{id}",
            get(users::detail)
                .put(users::update)
                .patch(users::update)
                .delete(users::delete),
        )
        .route(
            "/api/v1/pentestusers/{id}/reset-password",
            post(users::reset_password),
        )
        // second factors
        .route(
            "/api/v1/pentestusers/{uid}/mfa",
            get(usersub::mfa_list).delete(usersub::mfa_delete_all),
        )
        .route(
            "/api/v1/pentestusers/{uid}/mfa/register/totp/begin",
            post(usersub::mfa_totp_begin),
        )
        .route(
            "/api/v1/pentestusers/{uid}/mfa/register/totp/complete",
            post(usersub::mfa_totp_complete),
        )
        .route(
            "/api/v1/pentestusers/{uid}/mfa/register/backup/begin",
            post(usersub::mfa_backup_begin),
        )
        .route(
            "/api/v1/pentestusers/{uid}/mfa/register/backup/complete",
            post(usersub::mfa_backup_complete),
        )
        .route(
            "/api/v1/pentestusers/{uid}/mfa/register/fido2/begin",
            post(usersub::mfa_fido2_begin),
        )
        .route(
            "/api/v1/pentestusers/{uid}/mfa/register/fido2/complete",
            post(usersub::mfa_fido2_complete),
        )
        .route(
            "/api/v1/pentestusers/{uid}/mfa/{id}",
            get(usersub::mfa_detail)
                .put(usersub::mfa_update)
                .patch(usersub::mfa_update)
                .delete(usersub::mfa_delete),
        )
        // API tokens
        .route(
            "/api/v1/pentestusers/{uid}/apitokens",
            get(usersub::apitoken_list).post(usersub::apitoken_create),
        )
        .route(
            "/api/v1/pentestusers/{uid}/apitokens/{id}",
            get(usersub::apitoken_detail).delete(usersub::apitoken_delete),
        )
        // sign-in identities
        .route(
            "/api/v1/pentestusers/{uid}/identities",
            get(usersub::identity_list).post(usersub::identity_create),
        )
        .route(
            "/api/v1/pentestusers/{uid}/identities/{id}",
            get(usersub::identity_detail).delete(usersub::identity_delete),
        )
        // notifications
        .route(
            "/api/v1/pentestusers/{uid}/notifications",
            get(usersub::notification_list),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notifications/readall",
            post(usersub::notification_readall),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notifications/{id}",
            get(usersub::notification_detail)
                .put(usersub::notification_update)
                .patch(usersub::notification_update),
        )
        // OpenPGP public keys
        .route(
            "/api/v1/pentestusers/{uid}/publickeys",
            get(usersub::publickey_list),
        )
        .route(
            "/api/v1/pentestusers/{uid}/publickeys/register/begin",
            post(usersub::publickey_register_begin),
        )
        .route(
            "/api/v1/pentestusers/{uid}/publickeys/register/complete",
            post(usersub::publickey_register_complete),
        )
        .route(
            "/api/v1/pentestusers/{uid}/publickeys/{id}",
            get(usersub::publickey_detail)
                .put(usersub::publickey_update)
                .patch(usersub::publickey_update)
                .delete(usersub::publickey_delete),
        )
}

fn utility_routes() -> Router<AppContext> {
    Router::new()
        .route("/api/v1", get(utils::api_index))
        .route("/api/v1/utils", get(utils::api_index))
        .route("/api/v1/utils/healthcheck", get(utils::healthcheck))
        .route(
            "/api/v1/utils/configuration",
            get(utils::configuration)
                .post(utils::configuration_update)
                .patch(utils::configuration_update),
        )
        .route(
            "/api/v1/utils/configuration/definition",
            get(utils::configuration_definition),
        )
        .route("/api/v1/utils/auditlog", get(utils::auditlog))
        .route("/api/v1/utils/periodictasks", get(utils::periodictasks))
        .route(
            "/api/v1/utils/periodictasks/{id}/run",
            post(utils::periodictask_run),
        )
}

/// Uploads up to the size limit of stored files (plus room for the multipart framing).
fn upload_limit() -> DefaultBodyLimit {
    DefaultBodyLimit::max(axiom_core::files::MAX_UPLOAD_BYTES + 1024 * 1024)
}

/// Projects, sections, findings, members, publishing (`/api/v1/pentestprojects/…`).
fn project_routes() -> Router<AppContext> {
    Router::new()
        .route(
            "/api/v1/pentestprojects",
            get(projects::list).post(projects::create),
        )
        .route("/api/v1/pentestprojects/tags", get(projects::tags))
        .route(
            "/api/v1/pentestprojects/import",
            post(transfer::project_import),
        )
        .route(
            "/api/v1/pentestprojects/export",
            post(transfer::project_export),
        )
        .route(
            "/api/v1/pentestprojects/{id}",
            get(projects::detail)
                .put(projects::update)
                .patch(projects::update)
                .delete(projects::delete),
        )
        .route("/api/v1/pentestprojects/{id}/copy", post(projects::copy))
        .route(
            "/api/v1/pentestprojects/{id}/export",
            post(transfer::project_export_one),
        )
        .route("/api/v1/pentestprojects/{id}/check", get(projects::check))
        .route(
            "/api/v1/pentestprojects/{id}/archive-check",
            get(archiving::check),
        )
        .route(
            "/api/v1/pentestprojects/{id}/readonly",
            get(projects::readonly)
                .put(projects::set_readonly)
                .patch(projects::set_readonly),
        )
        .route(
            "/api/v1/pentestprojects/{id}/customize-projecttype",
            post(projects::customize_design),
        )
        .route(
            "/api/v1/pentestprojects/{id}/sections",
            get(projects::section_list),
        )
        .route(
            "/api/v1/pentestprojects/{id}/sections/{section_id}",
            get(projects::section_detail)
                .put(projects::section_update)
                .patch(projects::section_update),
        )
        .route(
            "/api/v1/pentestprojects/{id}/findings",
            get(projects::finding_list).post(projects::finding_create),
        )
        .route(
            "/api/v1/pentestprojects/{id}/findings/sort",
            post(projects::finding_sort),
        )
        .route(
            "/api/v1/pentestprojects/{id}/findings/fromtemplate",
            post(projects::finding_from_template),
        )
        .route(
            "/api/v1/pentestprojects/{id}/findings/{finding_id}",
            get(projects::finding_detail)
                .put(projects::finding_update)
                .patch(projects::finding_update)
                .delete(projects::finding_delete),
        )
        .route(
            "/api/v1/pentestprojects/{id}/images",
            get(projects::image_list).post(projects::image_upload),
        )
        .route(
            "/api/v1/pentestprojects/{id}/images/name/{name}",
            get(projects::image_by_name),
        )
        .route(
            "/api/v1/pentestprojects/{id}/images/{fid}",
            get(projects::image_detail).delete(projects::image_delete),
        )
        .route(
            "/api/v1/pentestprojects/{id}/files",
            get(projects::file_list).post(projects::file_upload),
        )
        .route(
            "/api/v1/pentestprojects/{id}/files/name/{name}",
            get(projects::file_get_by_name),
        )
        .route(
            "/api/v1/pentestprojects/{id}/files/{fid}",
            get(projects::file_detail).delete(projects::file_delete),
        )
        .route(
            "/api/v1/pentestprojects/{id}/upload",
            post(projects::upload),
        )
        // fieldwork
        .route(
            "/api/v1/pentestprojects/{id}/fieldwork",
            get(fieldwork::list),
        )
        .route(
            "/api/v1/pentestprojects/{id}/fieldwork/folders",
            post(fieldwork::create_folder),
        )
        .route(
            "/api/v1/pentestprojects/{id}/fieldwork/upload",
            post(fieldwork::upload),
        )
        .route(
            "/api/v1/pentestprojects/{id}/fieldwork/archive",
            get(fieldwork::archive),
        )
        .route(
            "/api/v1/pentestprojects/{id}/fieldwork/{item}",
            patch(fieldwork::update).delete(fieldwork::delete),
        )
        .route(
            "/api/v1/pentestprojects/{id}/fieldwork/{item}/download",
            get(fieldwork::download),
        )
        .layer(upload_limit())
}

/// Designs (`/api/v1/projecttypes/…`).
fn design_routes() -> Router<AppContext> {
    Router::new()
        .route(
            "/api/v1/projecttypes",
            get(designs::list).post(designs::create),
        )
        .route("/api/v1/projecttypes/tags", get(designs::tags))
        .route(
            "/api/v1/projecttypes/predefinedfields/findings",
            get(designs::predefined_finding_fields),
        )
        .route("/api/v1/projecttypes/import", post(transfer::design_import))
        .route("/api/v1/projecttypes/export", post(transfer::design_export))
        .route(
            "/api/v1/projecttypes/{id}",
            get(designs::detail)
                .put(designs::update)
                .patch(designs::update)
                .delete(designs::delete),
        )
        .route("/api/v1/projecttypes/{id}/copy", post(designs::copy))
        .route(
            "/api/v1/projecttypes/{id}/export",
            post(transfer::design_export_one),
        )
        .route("/api/v1/projecttypes/{id}/lock", post(designs::lock))
        .route("/api/v1/projecttypes/{id}/unlock", post(designs::unlock))
        .route(
            "/api/v1/projecttypes/{id}/assets",
            get(designs::asset_list).post(designs::asset_upload),
        )
        .route(
            "/api/v1/projecttypes/{id}/assets/name/{name}",
            get(designs::asset_by_name),
        )
        .route(
            "/api/v1/projecttypes/{id}/assets/{fid}",
            get(designs::asset_detail).delete(designs::asset_delete),
        )
        .layer(upload_limit())
}

/// Finding templates (`/api/v1/findingtemplates/…`).
fn template_routes() -> Router<AppContext> {
    Router::new()
        .route(
            "/api/v1/findingtemplates",
            get(templates::list).post(templates::create),
        )
        .route("/api/v1/findingtemplates/tags", get(templates::tags))
        .route(
            "/api/v1/findingtemplates/fielddefinition",
            get(templates::field_definition),
        )
        .route(
            "/api/v1/findingtemplates/fromfinding",
            post(templates::from_finding),
        )
        .route(
            "/api/v1/findingtemplates/import",
            post(transfer::template_import),
        )
        .route(
            "/api/v1/findingtemplates/export",
            post(transfer::template_export),
        )
        .route(
            "/api/v1/findingtemplates/{id}",
            get(templates::detail)
                .put(templates::update)
                .patch(templates::update)
                .delete(templates::delete),
        )
        .route("/api/v1/findingtemplates/{id}/copy", post(templates::copy))
        .route(
            "/api/v1/findingtemplates/{id}/export",
            post(transfer::template_export_one),
        )
        .route("/api/v1/findingtemplates/{id}/lock", post(templates::lock))
        .route(
            "/api/v1/findingtemplates/{id}/unlock",
            post(templates::unlock),
        )
        .route(
            "/api/v1/findingtemplates/{id}/translations",
            get(templates::translation_list).post(templates::translation_create),
        )
        .route(
            "/api/v1/findingtemplates/{id}/translations/{tid}",
            get(templates::translation_detail)
                .put(templates::translation_update)
                .patch(templates::translation_update)
                .delete(templates::translation_delete),
        )
        .route(
            "/api/v1/findingtemplates/{id}/images",
            get(templates::image_list).post(templates::image_upload),
        )
        .route(
            "/api/v1/findingtemplates/{id}/images/name/{name}",
            get(templates::image_by_name),
        )
        .route(
            "/api/v1/findingtemplates/{id}/images/{fid}",
            get(templates::image_detail).delete(templates::image_delete),
        )
        .layer(upload_limit())
}

/// Project notes (`/api/v1/pentestprojects/{id}/notes/…`), personal notes
/// (`/api/v1/pentestusers/{uid}/notes/…`), share links and public shares
/// (`/api/public/shareinfos/…`), importing notes into a design.
fn note_routes() -> Router<AppContext> {
    Router::new()
        // project notes
        .route(
            "/api/v1/pentestprojects/{id}/notes",
            get(notes::project_list).post(notes::project_create),
        )
        .route(
            "/api/v1/pentestprojects/{id}/notes/sort",
            post(notes::project_sort),
        )
        .route(
            "/api/v1/pentestprojects/{id}/notes/export",
            post(notes::project_export),
        )
        .route(
            "/api/v1/pentestprojects/{id}/notes/import",
            post(notes::project_import),
        )
        .route(
            "/api/v1/pentestprojects/{id}/notes/export-pdf",
            post(notes::project_export_pdf),
        )
        .route(
            "/api/v1/pentestprojects/{id}/notes/{nid}",
            get(notes::project_detail)
                .put(notes::project_update)
                .patch(notes::project_update)
                .delete(notes::project_delete),
        )
        .route(
            "/api/v1/pentestprojects/{id}/notes/{nid}/copy",
            post(notes::project_copy),
        )
        .route(
            "/api/v1/pentestprojects/{id}/notes/{nid}/excalidraw",
            get(notes::project_drawing),
        )
        .route(
            "/api/v1/pentestprojects/{id}/notes/{nid}/export",
            post(notes::project_export_one),
        )
        .route(
            "/api/v1/pentestprojects/{id}/notes/{nid}/export-pdf",
            post(notes::project_export_pdf_one),
        )
        .route(
            "/api/v1/pentestprojects/{id}/notes/{nid}/shareinfos",
            get(shares::project_list).post(shares::project_create),
        )
        .route(
            "/api/v1/pentestprojects/{id}/notes/{nid}/shareinfos/{sid}",
            get(shares::project_detail)
                .put(shares::project_update)
                .patch(shares::project_update),
        )
        .route(
            "/api/v1/pentestprojects/{id}/notes/{nid}/shareinfos/{sid}/approve-pending-files",
            post(shares::project_approve),
        )
        // personal notes
        .route(
            "/api/v1/pentestusers/{uid}/notes",
            get(notes::user_list).post(notes::user_create),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/sort",
            post(notes::user_sort),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/export",
            post(notes::user_export),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/import",
            post(notes::user_import),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/export-pdf",
            post(notes::user_export_pdf),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/upload",
            post(notes::user_upload),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/images",
            get(notes::user_image_list).post(notes::user_image_upload),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/images/name/{name}",
            get(notes::user_image_by_name),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/images/{id}",
            get(notes::user_image_detail).delete(notes::user_image_delete),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/files",
            get(notes::user_file_list).post(notes::user_file_upload),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/files/name/{name}",
            get(notes::user_file_get_by_name),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/files/{id}",
            get(notes::user_file_detail).delete(notes::user_file_delete_route),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/{nid}",
            get(notes::user_detail)
                .put(notes::user_update)
                .patch(notes::user_update)
                .delete(notes::user_delete),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/{nid}/copy",
            post(notes::user_copy),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/{nid}/excalidraw",
            get(notes::user_drawing),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/{nid}/export",
            post(notes::user_export_one),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/{nid}/export-pdf",
            post(notes::user_export_pdf_one),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/{nid}/shareinfos",
            get(shares::user_list).post(shares::user_create),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/{nid}/shareinfos/{sid}",
            get(shares::user_detail)
                .put(shares::user_update)
                .patch(shares::user_update),
        )
        .route(
            "/api/v1/pentestusers/{uid}/notes/{nid}/shareinfos/{sid}/approve-pending-files",
            post(shares::user_approve),
        )
        // public share links
        .route("/api/public/shareinfos/{sid}", get(shares::public_info))
        .route(
            "/api/public/shareinfos/{sid}/auth",
            post(shares::public_auth),
        )
        .route(
            "/api/public/shareinfos/{sid}/notes",
            get(shares::public_list).post(shares::public_create),
        )
        .route(
            "/api/public/shareinfos/{sid}/notes/upload",
            post(shares::public_upload),
        )
        .route(
            "/api/public/shareinfos/{sid}/notes/images",
            post(shares::public_image_upload),
        )
        .route(
            "/api/public/shareinfos/{sid}/notes/images/name/{name}",
            get(shares::public_image_by_name),
        )
        .route(
            "/api/public/shareinfos/{sid}/notes/files/name/{name}",
            get(shares::public_file_by_name),
        )
        .route(
            "/api/public/shareinfos/{sid}/notes/{nid}",
            get(shares::public_detail)
                .put(shares::public_update)
                .patch(shares::public_update)
                .delete(shares::public_delete),
        )
        .route(
            "/api/public/shareinfos/{sid}/notes/{nid}/excalidraw",
            get(shares::public_drawing),
        )
        // default notes of a design
        .route(
            "/api/v1/projecttypes/{id}/import-notes",
            post(notes::design_import_notes),
        )
        .layer(upload_limit())
}

/// Comments (`/api/v1/pentestprojects/{id}/comments/…`) and history timelines and
/// point-in-time views of projects, designs and templates.
fn comment_and_history_routes() -> Router<AppContext> {
    Router::new()
        .route(
            "/api/v1/pentestprojects/{id}/comments",
            get(comments::list).post(comments::create),
        )
        .route(
            "/api/v1/pentestprojects/{id}/comments/{cid}",
            get(comments::detail)
                .put(comments::update)
                .patch(comments::update)
                .delete(comments::delete),
        )
        .route(
            "/api/v1/pentestprojects/{id}/comments/{cid}/resolve",
            post(comments::resolve),
        )
        .route(
            "/api/v1/pentestprojects/{id}/comments/{cid}/answers",
            get(comments::answer_list).post(comments::answer_create),
        )
        .route(
            "/api/v1/pentestprojects/{id}/comments/{cid}/answers/{aid}",
            get(comments::answer_detail)
                .put(comments::answer_update)
                .patch(comments::answer_update)
                .delete(comments::answer_delete),
        )
        // timelines
        .route(
            "/api/v1/pentestprojects/{id}/history-timeline",
            get(history::project_timeline),
        )
        .route(
            "/api/v1/pentestprojects/{id}/findings/{finding_id}/history-timeline",
            get(history::finding_timeline),
        )
        .route(
            "/api/v1/pentestprojects/{id}/sections/{section_id}/history-timeline",
            get(history::section_timeline),
        )
        .route(
            "/api/v1/pentestprojects/{id}/notes/{nid}/history-timeline",
            get(history::note_timeline),
        )
        .route(
            "/api/v1/projecttypes/{id}/history-timeline",
            get(history::design_timeline),
        )
        .route(
            "/api/v1/findingtemplates/{id}/history-timeline",
            get(history::template_timeline),
        )
        .route(
            "/api/v1/findingtemplates/{id}/translations/{tid}/history-timeline",
            get(history::translation_timeline),
        )
        // point-in-time views
        .route(
            "/api/v1/pentestprojects/{id}/history/{date}",
            get(history::project_as_of),
        )
        .route(
            "/api/v1/pentestprojects/{id}/history/{date}/findings/{finding_id}",
            get(history::finding_as_of),
        )
        .route(
            "/api/v1/pentestprojects/{id}/history/{date}/sections/{section_id}",
            get(history::section_as_of),
        )
        .route(
            "/api/v1/pentestprojects/{id}/history/{date}/notes/{nid}",
            get(history::note_as_of),
        )
        .route(
            "/api/v1/pentestprojects/{id}/history/{date}/notes/{nid}/excalidraw",
            get(history::note_drawing_as_of),
        )
        .route(
            "/api/v1/pentestprojects/{id}/history/{date}/images/name/{name}",
            get(history::project_image_as_of),
        )
        .route(
            "/api/v1/pentestprojects/{id}/history/{date}/files/name/{name}",
            get(history::project_file_as_of),
        )
        .route(
            "/api/v1/projecttypes/{id}/history/{date}",
            get(history::design_as_of),
        )
        .route(
            "/api/v1/projecttypes/{id}/history/{date}/assets/name/{name}",
            get(history::design_asset_as_of),
        )
        .route(
            "/api/v1/findingtemplates/{id}/history/{date}",
            get(history::template_as_of),
        )
        .route(
            "/api/v1/findingtemplates/{id}/history/{date}/images/name/{name}",
            get(history::template_image_as_of),
        )
}

/// Archived projects (`/api/v1/archivedprojects/…`).
fn archive_routes() -> Router<AppContext> {
    Router::new()
        .route(
            "/api/v1/pentestprojects/{id}/archive",
            post(archiving::archive),
        )
        .route("/api/v1/archivedprojects", get(archiving::list))
        .route("/api/v1/archivedprojects/tags", get(archiving::tags))
        .route("/api/v1/archivedprojects/{id}", get(archiving::detail))
        .route(
            "/api/v1/archivedprojects/{id}/keyparts",
            get(archiving::key_parts),
        )
        .route(
            "/api/v1/archivedprojects/{id}/keyparts/{kid}",
            get(archiving::key_part),
        )
        .route(
            "/api/v1/archivedprojects/{id}/keyparts/{kid}/public-key-encrypted-data",
            get(archiving::encrypted_data),
        )
        .route(
            "/api/v1/archivedprojects/{id}/keyparts/{kid}/decrypt",
            post(archiving::decrypt),
        )
}

/// WebSockets and their HTTP fallbacks (`/api/ws/…`, `/api/public/ws/…`).
fn collaboration_routes() -> Router<AppContext> {
    Router::new()
        .route(
            "/api/ws/pentestprojects/{id}/reporting",
            get(collab::reporting_ws),
        )
        .route(
            "/api/ws/pentestprojects/{id}/reporting/fallback",
            get(collab::reporting_fallback_get).post(collab::reporting_fallback_post),
        )
        .route(
            "/api/ws/pentestprojects/{id}/notes",
            get(collab::project_notes_ws),
        )
        .route(
            "/api/ws/pentestprojects/{id}/notes/fallback",
            get(collab::project_notes_fallback_get).post(collab::project_notes_fallback_post),
        )
        .route(
            "/api/ws/pentestprojects/{id}/notes/{nid}/excalidraw",
            get(collab::project_drawing_ws),
        )
        .route(
            "/api/ws/pentestusers/{uid}/notes",
            get(collab::user_notes_ws),
        )
        .route(
            "/api/ws/pentestusers/{uid}/notes/fallback",
            get(collab::user_notes_fallback_get).post(collab::user_notes_fallback_post),
        )
        .route(
            "/api/ws/pentestusers/{uid}/notes/{nid}/excalidraw",
            get(collab::user_drawing_ws),
        )
        .route(
            "/api/public/ws/shareinfos/{sid}/notes",
            get(collab::shared_notes_ws),
        )
        .route(
            "/api/public/ws/shareinfos/{sid}/notes/fallback",
            get(collab::shared_notes_fallback_get).post(collab::shared_notes_fallback_post),
        )
        .route(
            "/api/public/ws/shareinfos/{sid}/notes/{nid}/excalidraw",
            get(collab::shared_drawing_ws),
        )
        .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
}

/// Remaining utilities: user groups, CWEs, spell checking, backups, AI chat, admin notices.
fn misc_routes() -> Router<AppContext> {
    Router::new()
        .route("/api/v1/utils/chat", get(chat::list).post(chat::start))
        .route(
            "/api/v1/utils/chat/{id}",
            get(chat::detail).delete(chat::delete),
        )
        .route("/api/v1/utils/chat/{id}/cancel", post(chat::cancel))
        .route("/api/v1/utils/chat/{id}/stream", get(chat::stream))
        .route("/api/v1/usergroups", get(groups::list).post(groups::create))
        .route(
            "/api/v1/usergroups/{id}",
            get(groups::detail)
                .put(groups::update)
                .patch(groups::update)
                .delete(groups::delete),
        )
        .route("/api/v1/utils/cwes", get(writing::cwes))
        .route("/api/v1/utils/spellcheck", post(writing::spellcheck))
        .route(
            "/api/v1/utils/spellcheck/words",
            post(writing::spellcheck_add_word),
        )
        .route(
            "/api/v1/utils/backup",
            get(backup::status).post(backup::create),
        )
        .route("/api/v1/utils/backuplogs", get(backup::logs))
        .route(
            "/api/v1/utils/notifications/custom",
            get(notices::list).post(notices::create),
        )
        .route(
            "/api/v1/utils/notifications/custom/{id}",
            get(notices::detail)
                .put(notices::update)
                .patch(notices::update)
                .delete(notices::delete),
        )
}

/// Report rendering: design preview, project preview, PDF generation, markdown as HTML.
fn render_routes() -> Router<AppContext> {
    Router::new()
        .route(
            "/api/v1/projecttypes/{id}/preview",
            post(rendering::design_preview),
        )
        .route(
            "/api/v1/pentestprojects/{id}/preview",
            post(rendering::project_preview),
        )
        .route(
            "/api/v1/pentestprojects/{id}/generate",
            post(rendering::project_generate),
        )
        .route(
            "/api/v1/pentestprojects/{id}/md2html",
            post(rendering::project_md2html),
        )
        // Design previews carry the unsaved template, styles and preview data.
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
}
