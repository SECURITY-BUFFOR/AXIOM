//! Scripts with an API token: everything a script needs works with only the
//! `Authorization: Bearer` header (no session cookie, no CSRF token), including multipart
//! uploads, while form posts that rely on the session cookie still need the CSRF token.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test api_tokens -- --include-ignored`.

mod common;

use common::*;
use http::StatusCode;
use serde_json::json;

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn scripts_work_with_an_api_token() {
    let Some(ctx) = context().await else { return };
    // A regular user may create a design for themselves.
    let mut db = std::collections::HashMap::new();
    db.insert("ENABLE_PRIVATE_DESIGNS".to_string(), json!(true));
    ctx.config.set_db_values(db);
    let (name, pw) = create_user(&ctx, false).await;
    // Creating a token is a sensitive operation: it needs a fresh password confirmation.
    let mut browser = login(&ctx, &name, &pw).await;
    browser
        .post(
            "/api/v1/auth/login/",
            json!({"username": &name, "password": &pw}),
        )
        .await;
    let (s, tok) = browser
        .post(
            "/api/v1/pentestusers/self/apitokens/",
            json!({"name": "script"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{tok}");

    let mut script = Client::new(ctx.clone());
    script.bearer = Some(tok["token"].as_str().unwrap().to_string());

    let (s, me) = script.get("/api/v1/pentestusers/self/").await;
    assert_eq!(s, StatusCode::OK, "{me}");
    let (s, design) = script
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "Script Design", "scope": "private"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{design}");
    let (s, project) = script
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "Script Project", "project_type": design["id"]}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{project}");
    let pid = project["id"].as_str().unwrap();
    let (s, finding) = script
        .post(
            &format!("/api/v1/pentestprojects/{pid}/findings/"),
            json!({"data": {"title": "Found by a script"}}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{finding}");

    // Multipart upload with only the token, as from curl (no cookies kept between requests).
    script.cookies.clear();
    let (s, img) = script
        .post_multipart(
            &format!("/api/v1/pentestprojects/{pid}/upload/"),
            &[],
            Some(("file", "shot.png", &tiny_png())),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{img}");

    // A form post that relies on the session cookie still needs the CSRF token, also when the
    // browser adds `Basic` credentials of a password-protected proxy by itself.
    let mut forged = Client::new(ctx.clone());
    forged.cookies = browser.cookies.clone();
    forged.cookies.remove("csrftoken");
    let (s, body) = forged
        .post_multipart(
            &format!("/api/v1/pentestprojects/{pid}/upload/"),
            &[],
            Some(("file", "shot.png", &tiny_png())),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{body}");
    let (s, body) = forged
        .post_multipart_with(
            &format!("/api/v1/pentestprojects/{pid}/upload/"),
            &[],
            Some(("file", "shot.png", &tiny_png())),
            &[("authorization", "Basic cHJveHk6cGFzc3dvcmQ=")],
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{body}");

    // A wrong token is refused outright; it never falls back to the session cookie.
    let mut wrong = Client::new(ctx.clone());
    wrong.cookies = browser.cookies.clone();
    wrong.cookies.remove("csrftoken");
    wrong.bearer = Some("axiom_bm90LWEtdG9rZW4=".into());
    let (s, body) = wrong
        .post_multipart(
            &format!("/api/v1/pentestprojects/{pid}/upload/"),
            &[],
            Some(("file", "shot.png", &tiny_png())),
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "{body}");
}
