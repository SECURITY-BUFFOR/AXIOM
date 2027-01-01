//! What holds for all routes: uploads are read only from those who may upload, files of the web
//! interface travel compressed, pictures do not stay on the disk, and the description of the API
//! tells the truth.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test http -- --include-ignored`.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axiom_core::AppContext;
use axiom_db::sqlx;
use axum::body::Body;
use common::*;
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt as _;

/// Sends the beginning of an upload. Returns the status, and whether the server read any of it.
async fn upload(ctx: &AppContext, client: &Client, path: &str) -> (StatusCode, bool) {
    let read = Arc::new(AtomicBool::new(false));
    let seen = read.clone();
    let whole = multipart_body("limit", &[], Some(("file", "x.tar.gz", b"nothing")));
    let body = Body::from_stream(futures_util::stream::once(async move {
        seen.store(true, Ordering::SeqCst);
        Ok::<_, std::io::Error>(whole)
    }));
    let request = Request::post(path)
        .header(header::COOKIE, cookie_header(&client.cookies))
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=limit")
        .header("x-csrftoken", &client.cookies["csrftoken"])
        .body(body)
        .unwrap();
    let router = axiom_http::build_router(ctx.clone());
    let answer = router.oneshot(request).await.unwrap();
    (answer.status(), read.load(Ordering::SeqCst))
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn uploads_are_read_only_from_those_who_may_upload() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut admin = admin_mode(&ctx).await;
    let project = new_project(&mut admin, "Uploads").await;
    let design = json!({"name": "Uploads", "scope": "global"});
    let (_, design) = admin.post("/api/v1/projecttypes/", design).await;
    let (name, password) = create_user(&ctx, false).await;
    sqlx::query("UPDATE users SET is_guest = true WHERE username = $1")
        .bind(&name)
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    let guest = login(&ctx, &name, &password).await;
    for (path, expected) in [
        ("projecttypes/import".to_string(), StatusCode::FORBIDDEN),
        ("findingtemplates/import".into(), StatusCode::FORBIDDEN),
        ("pentestprojects/import".into(), StatusCode::FORBIDDEN),
        (
            format!("projecttypes/{}/import-notes", text(&design["id"])),
            StatusCode::FORBIDDEN,
        ),
        (
            format!("pentestprojects/{project}/fieldwork/upload"),
            StatusCode::NOT_FOUND,
        ),
    ] {
        let answer = upload(&ctx, &guest, &format!("/api/v1/{path}")).await;
        assert_eq!(answer, (expected, false), "{path}");
    }
    let own = format!("/api/v1/pentestprojects/{project}/fieldwork/upload");
    assert_eq!(
        upload(&ctx, &admin, &own).await,
        (StatusCode::CREATED, true)
    );
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn files_of_the_web_interface_are_compressed_and_the_same_for_all() {
    let name = format!("axiom-web-{}", axiom_crypto::hash::random_hex(4));
    let folder = std::env::temp_dir().join(name);
    std::fs::create_dir_all(folder.join("static/assets")).unwrap();
    let script = "const a = 1;\n".repeat(1000);
    std::fs::write(folder.join("static/assets/index-1a2b.js"), &script).unwrap();
    std::fs::write(folder.join("index.html"), "<html></html>").unwrap();
    let own = own_context(|s| s.frontend_dir = folder.clone()).await;
    let Some(ctx) = own else { return };
    let mut client = Client::new(ctx);
    let path = "/static/assets/index-1a2b.js";
    let unpacks = [("accept-encoding", "gzip, deflate, br")];
    let (_, _, headers) = client.call(Method::GET, path, None, &unpacks).await;
    assert_eq!(headers[header::CONTENT_ENCODING], "gzip");
    assert_eq!(headers[header::VARY], "accept-encoding");
    assert!(headers.get(header::SET_COOKIE).is_none(), "kept by proxies");
    let (_, plain, headers) = client.call(Method::GET, path, None, &[]).await;
    assert!(headers.get(header::CONTENT_ENCODING).is_none());
    assert_eq!(plain, Value::String(script));
    // Secrets and typed text in one compressed answer could be guessed from its size.
    let settings = "/api/public/utils/settings/";
    let (_, _, headers) = client.call(Method::GET, settings, None, &unpacks).await;
    assert!(headers.get(header::CONTENT_ENCODING).is_none());
    assert!(client.cookies.contains_key("csrftoken"));
    std::fs::remove_dir_all(folder).unwrap();
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn pictures_do_not_stay_on_the_disk_of_the_reader() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut admin = admin_mode(&ctx).await;
    let project = new_project(&mut admin, "Pictures").await;
    let name = upload_picture(&mut admin, &project, "a.png").await;
    let path = format!("/api/v1/pentestprojects/{project}/images/name/{name}");
    let (_, _, headers) = admin.call(Method::GET, &path, None, &[]).await;
    let kept = headers[header::CACHE_CONTROL].to_str().unwrap();
    assert!(kept.contains("no-store"), "{kept}");
}

// ---- the description of the API ----

type Operations = BTreeMap<(Method, String), Value>;

/// All operations, with an id that nobody has in each place.
async fn operations(client: &mut Client) -> Operations {
    let (_, api) = client.get("/api/public/utils/openapi/").await;
    let nobody = uuid::Uuid::from_u128(1).to_string();
    let mut all = BTreeMap::new();
    for (path, item) in api["paths"].as_object().unwrap() {
        let filled: Vec<_> = path
            .split('/')
            .map(|part| if part.starts_with('{') { &nobody } else { part })
            .collect();
        for (method, operation) in item.as_object().unwrap() {
            let method = method.to_uppercase().parse().unwrap();
            all.insert((method, filled.join("/")), operation.clone());
        }
    }
    all
}

fn accepts(operation: &Value, way: &str) -> bool {
    let ways = operation["security"].as_array();
    ways.is_some_and(|ways| ways.iter().any(|w| w.get(way).is_some()))
}

fn is_live(path: &str) -> bool {
    path.starts_with("/api/ws/")
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn the_description_says_how_to_sign_in() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut nobody = Client::new(ctx.clone());
    let all = operations(&mut nobody).await;
    let ids: BTreeSet<_> = all.values().map(|o| text(&o["operationId"])).collect();
    assert_eq!(ids.len(), all.len(), "every operation has its own id");
    assert!(all.values().all(|o| o["tags"][0] != "crate"));

    let (name, password) = create_user(&ctx, false).await;
    let mut user = confirmed(&ctx, &name, &password).await;
    let token = json!({"name": "all", "expire_date": null});
    let (s, token) = user
        .post("/api/v1/pentestusers/self/apitokens/", token)
        .await;
    assert_eq!(s, StatusCode::CREATED, "{token}");
    let mut program = Client::new(ctx.clone());
    program.bearer = Some(text(&token["token"]));

    let mut wrong = Vec::new();
    for ((method, path), operation) in &all {
        if is_live(path) {
            continue;
        }
        let body = (*method != Method::GET).then(|| json!({}));
        let mut nobody = Client::new(ctx.clone());
        let (s, _, _) = nobody.call(method.clone(), path, body.clone(), &[]).await;
        let refused = s == StatusCode::UNAUTHORIZED;
        if refused != accepts(operation, "session") {
            wrong.push(format!("{method} {path}: {s} without signing in"));
        }
        if !refused {
            continue;
        }
        let (_, answer, _) = program.call(method.clone(), path, body, &[]).await;
        let refused = answer["code"] == "permission_denied_with_apitoken_auth";
        if refused == accepts(operation, "apiToken") {
            wrong.push(format!("{method} {path}: with an API token {answer}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
