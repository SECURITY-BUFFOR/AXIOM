//! Endpoints added for route parity: managing other users' MFA/tokens/identities, remote-user
//! and OIDC login (against a mock identity provider), password reset, notes export/import,
//! CWE catalogue, spell checking (mock LanguageTool), backup log and archive tags.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test parity_features -- --include-ignored`.

mod common;

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Form, State};
use common::*;
use http::{Method, StatusCode};
use serde_json::{Value, json};

/// A recorded form submission.
type FormFields = Vec<(String, String)>;

#[derive(Clone, Default)]
struct Mock {
    base: Arc<Mutex<String>>,
    nonce: Arc<Mutex<String>>,
    email: Arc<Mutex<String>>,
    spell: Arc<Mutex<Vec<FormFields>>>,
}

fn b64(v: &Value) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string())
}

async fn spawn_mock(mock: Mock) -> String {
    use axum::routing::{get, post};
    let app = axum::Router::new()
        .route(
            "/.well-known/openid-configuration",
            get(|State(m): State<Mock>| async move {
                let b = m.base.lock().unwrap().clone();
                Json(json!({"issuer": b, "authorization_endpoint": format!("{b}/authorize"), "token_endpoint": format!("{b}/token"), "userinfo_endpoint": format!("{b}/userinfo")}))
            }),
        )
        .route(
            "/token",
            post(|State(m): State<Mock>, headers: http::HeaderMap, Form(f): Form<Vec<(String, String)>>| async move {
                let get = |k: &str| f.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone()).unwrap_or_default();
                let authed = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").starts_with("Basic ");
                if get("code") != "good-code" || get("code_verifier").is_empty() || !authed {
                    return (StatusCode::BAD_REQUEST, Json(json!({"error": "invalid_grant", "error_description": "bad code"})));
                }
                let b = m.base.lock().unwrap().clone();
                let claims = json!({"iss": b, "aud": "axiom-client", "exp": chrono::Utc::now().timestamp() + 300, "nonce": m.nonce.lock().unwrap().clone(),
                                    "sub": "u-1", "email": m.email.lock().unwrap().clone(), "email_verified": true});
                (StatusCode::OK, Json(json!({"access_token": "at", "token_type": "Bearer", "id_token": format!("e30.{}.sig", b64(&claims))})))
            }),
        )
        .route("/userinfo", get(|| async { Json(json!({"preferred_username": "oidc-user"})) }))
        .route(
            "/v2/check",
            post(|State(m): State<Mock>, Form(f): Form<Vec<(String, String)>>| async move {
                m.spell.lock().unwrap().push(f);
                Json(json!({"matches": [{"message": "Possible spelling mistake", "offset": 0, "length": 4}]}))
            }),
        )
        .route(
            "/v2/words/add",
            post(|State(m): State<Mock>, Form(f): Form<Vec<(String, String)>>| async move {
                m.spell.lock().unwrap().push(f);
                Json(json!({"added": true}))
            }),
        )
        .with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let base = format!("http://{addr}");
    *mock.base.lock().unwrap() = base.clone();
    base
}

async fn admin_client(ctx: &axiom_core::AppContext) -> (Client, String) {
    let (name, pw) = create_user(ctx, true).await;
    let mut a = Client::new(ctx.clone());
    for _ in 0..2 {
        a.post(
            "/api/v1/auth/login/",
            json!({"username": &name, "password": &pw}),
        )
        .await;
    }
    assert_eq!(
        a.post("/api/v1/pentestusers/self/admin/enable/", json!({}))
            .await
            .0,
        StatusCode::OK
    );
    (a, name)
}

/// Logged in and re-authenticated (sensitive operations need a recent re-authentication).
async fn reauthed(ctx: &axiom_core::AppContext, name: &str, pw: &str) -> Client {
    let mut c = login(ctx, name, pw).await;
    c.post(
        "/api/v1/auth/login/",
        json!({"username": name, "password": pw}),
    )
    .await;
    c
}

async fn user_id(a: &mut Client, username: &str) -> String {
    let (_, list) = a
        .get(&format!("/api/v1/pentestusers/?search={username}"))
        .await;
    list["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == username)
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string()
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn parity_endpoints() {
    let Some(mut ctx) = context().await else {
        return;
    };
    let mock = Mock::default();
    let base = spawn_mock(mock.clone()).await;
    let mut settings = (*ctx.settings).clone();
    settings.spellcheck_url = Some(base.clone());
    settings.email.host = Some("127.0.0.1".into());
    settings.email.port = 1;
    settings.allowed_hosts = vec!["axiom.test".into()];
    settings.mfa_fido2_rp_id = Some("axiom.test".into());
    ctx.settings = Arc::new(settings);
    let mut db = std::collections::HashMap::new();
    db.insert("REMOTE_USER_AUTH_ENABLED".to_string(), json!(true));
    db.insert("FORGOT_PASSWORD_ENABLED".to_string(), json!(true));
    db.insert(
        "OIDC_AUTHLIB_OAUTH_CLIENTS".to_string(),
        json!(json!({"mockidp": {"label": "Mock IdP", "client_id": "axiom-client", "client_secret": "s3cret", "server_metadata_url": format!("{base}/.well-known/openid-configuration"), "require_email_verified": true}}).to_string()),
    );
    ctx.config.set_db_values(db);

    let (mut a, _) = admin_client(&ctx).await;
    let (bob, bob_pw) = create_user(&ctx, false).await;
    let bob_id = user_id(&mut a, &bob).await;
    let mut b = reauthed(&ctx, &bob, &bob_pw).await;

    // ---- other users' sub-resources ----
    let (s, tok) = b
        .post(
            "/api/v1/pentestusers/self/apitokens/",
            json!({"name": "bob-token"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{tok}");
    let (s, list) = a
        .get(&format!("/api/v1/pentestusers/{bob_id}/apitokens/"))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(list[0]["name"], "bob-token");
    assert!(
        list[0].get("token").is_none_or(Value::is_null),
        "token secrets are never shown again"
    );
    assert_eq!(
        a.post(
            &format!("/api/v1/pentestusers/{bob_id}/apitokens/"),
            json!({"name": "x"})
        )
        .await
        .0,
        StatusCode::FORBIDDEN,
        "no tokens on behalf of others"
    );
    assert_eq!(
        a.delete(&format!(
            "/api/v1/pentestusers/{bob_id}/apitokens/{}/",
            tok["id"].as_str().unwrap()
        ))
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        a.get(&format!("/api/v1/pentestusers/{bob_id}/mfa/"))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        a.post(
            &format!("/api/v1/pentestusers/{bob_id}/mfa/register/totp/begin/"),
            json!({})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (_, me) = a.get("/api/v1/pentestusers/self/").await;
    assert_eq!(
        b.get(&format!(
            "/api/v1/pentestusers/{}/mfa/",
            me["id"].as_str().unwrap()
        ))
        .await
        .0,
        StatusCode::FORBIDDEN,
        "users cannot see others"
    );
    assert_eq!(
        b.post(
            "/api/v1/pentestusers/self/identities/",
            json!({"provider": "remoteuser", "identifier": "bob"})
        )
        .await
        .0,
        StatusCode::FORBIDDEN,
        "users cannot link identities"
    );
    let (s, ident) = a
        .post(
            &format!("/api/v1/pentestusers/{bob_id}/identities/"),
            json!({"provider": "remoteuser", "identifier": format!("proxy-{bob}")}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{ident}");
    assert_eq!(
        a.post(
            &format!("/api/v1/pentestusers/{bob_id}/identities/"),
            json!({"provider": "remoteuser", "identifier": format!("proxy-{bob}")})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST,
        "unique"
    );
    let email = format!("oidc-{bob}@example.test");
    *mock.email.lock().unwrap() = email.clone();
    assert_eq!(
        a.post(
            &format!("/api/v1/pentestusers/{bob_id}/identities/"),
            json!({"provider": "mockidp", "identifier": email})
        )
        .await
        .0,
        StatusCode::CREATED
    );
    let (_, idents) = b.get("/api/v1/pentestusers/self/identities/").await;
    assert_eq!(idents.as_array().unwrap().len(), 2);
    assert_eq!(
        b.get(&format!("/api/v1/pentestusers/{bob_id}/notifications/"))
            .await
            .0,
        StatusCode::OK,
        "own id works like self"
    );
    assert_eq!(
        a.get(&format!("/api/v1/pentestusers/{bob_id}/notifications/"))
            .await
            .0,
        StatusCode::FORBIDDEN,
        "notifications stay private"
    );

    // ---- remote user ----
    let mut r = Client::new(ctx.clone());
    let (s, res, _) = r
        .call(
            Method::POST,
            "/api/v1/auth/login/remoteuser/",
            Some(json!({})),
            &[("remote-user", &format!("proxy-{bob}"))],
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{res}");
    assert_eq!(res["status"], "success");
    assert_eq!(
        r.get("/api/v1/pentestusers/self/").await.1["username"],
        bob.as_str()
    );
    let mut r2 = Client::new(ctx.clone());
    assert_eq!(
        r2.call(
            Method::POST,
            "/api/v1/auth/login/remoteuser/",
            Some(json!({})),
            &[("remote-user", "nobody")]
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );

    // ---- OIDC ----
    let (_, settings) = Client::new(ctx.clone())
        .get("/api/public/utils/settings/")
        .await;
    assert!(
        settings["auth_providers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == "mockidp" && p["type"] == "oidc")
    );
    let mut o = Client::new(ctx.clone());
    let (s, _, h) = o
        .call(
            Method::GET,
            "/api/v1/auth/login/oidc/mockidp/begin/",
            None,
            &[("host", "axiom.test")],
        )
        .await;
    assert!(s.is_redirection(), "{s}");
    let location = h["location"].to_str().unwrap().to_string();
    assert!(
        location.starts_with(&format!("{base}/authorize?")),
        "{location}"
    );
    let param = |k: &str| {
        location
            .split(['?', '&'])
            .find_map(|kv| kv.strip_prefix(&format!("{k}=")))
            .unwrap_or("")
            .to_string()
    };
    assert_eq!(param("code_challenge_method"), "S256");
    assert!(param("redirect_uri").contains("%2Flogin%2Foidc%2Fmockidp%2Fcallback"));
    *mock.nonce.lock().unwrap() = param("nonce");
    let state = param("state");
    assert_eq!(
        o.get("/api/v1/auth/login/oidc/mockidp/complete/?code=good-code&state=wrong")
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    let (s, res) = o
        .get(&format!(
            "/api/v1/auth/login/oidc/mockidp/complete/?code=good-code&state={state}"
        ))
        .await;
    assert_eq!(s, StatusCode::OK, "{res}");
    assert_eq!(
        o.get("/api/v1/pentestusers/self/").await.1["username"],
        bob.as_str()
    );
    let mut o2 = Client::new(ctx.clone());
    assert_eq!(
        o2.get("/api/v1/auth/login/oidc/mockidp/complete/?code=good-code&state=x")
            .await
            .0,
        StatusCode::BAD_REQUEST,
        "no login in progress"
    );
    assert_eq!(
        o2.get("/api/v1/auth/login/oidc/unknown/begin/").await.0,
        StatusCode::BAD_REQUEST
    );

    // ---- password reset ----
    let bob_user = axiom_core::users::UserService::get(&ctx, bob_id.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    let mut anon = Client::new(ctx.clone());
    assert_eq!(
        anon.post(
            "/api/v1/auth/forgot-password/",
            json!({"email": "nobody@example.test"})
        )
        .await,
        (StatusCode::OK, json!({}))
    );
    let token = axiom_core::reset::issue_token(&ctx, &bob_user);
    assert_eq!(
        anon.post(
            "/api/v1/auth/forgot-password/check/",
            json!({"user": bob_id, "token": "1-abc"})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let (s, chk) = anon
        .post(
            "/api/v1/auth/forgot-password/check/",
            json!({"user": bob_id, "token": token}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{chk}");
    assert_eq!(chk["username"], bob.as_str());
    assert_eq!(
        anon.post(
            "/api/v1/auth/forgot-password/reset/",
            json!({"user": bob_id, "token": token, "password": "short"})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let new_pw = "Another-Strong-Passphrase-42!";
    assert_eq!(
        anon.post(
            "/api/v1/auth/forgot-password/reset/",
            json!({"user": bob_id, "token": token, "password": new_pw})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        anon.post(
            "/api/v1/auth/forgot-password/check/",
            json!({"user": bob_id, "token": token})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST,
        "single use"
    );
    let mut b2 = Client::new(ctx.clone());
    assert_eq!(
        b2.post(
            "/api/v1/auth/login/",
            json!({"username": &bob, "password": new_pw})
        )
        .await
        .0,
        StatusCode::OK
    );

    // ---- FIDO2 registration challenge ----
    let mut b3 = reauthed(&ctx, &bob, new_pw).await;
    let (s, ch) = b3
        .post(
            "/api/v1/pentestusers/self/mfa/register/fido2/begin/",
            json!({}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{ch}");
    assert_eq!(ch["publicKey"]["rp"]["id"], "axiom.test");
    assert!(
        ch["publicKey"]["challenge"]
            .as_str()
            .is_some_and(|c| c.len() > 20)
    );
    assert_eq!(
        b3.post(
            "/api/v1/pentestusers/self/mfa/register/fido2/complete/",
            json!({"id": "x"})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );

    // ---- notes export/import ----
    let (_, design) = a
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "Notes IO", "scope": "global"}),
        )
        .await;
    let (_, project) = a
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "Notes IO project", "project_type": design["id"]}),
        )
        .await;
    let pid = project["id"].as_str().unwrap().to_string();
    let (_, img) = a
        .post_multipart(
            &format!("/api/v1/pentestprojects/{pid}/images/"),
            &[("name", "shot.png")],
            Some(("file", "shot.png", &tiny_png())),
        )
        .await;
    let img_name = img["name"].as_str().unwrap().to_string();
    let (_, parent) = a
        .post(
            &format!("/api/v1/pentestprojects/{pid}/notes/"),
            json!({"title": "Recon", "text": format!("![x](/images/name/{img_name})")}),
        )
        .await;
    a.post(
        &format!("/api/v1/pentestprojects/{pid}/notes/"),
        json!({"title": "Ports", "text": "22, 443", "parent": parent["id"]}),
    )
    .await;
    let (s, archive, _) = a
        .raw(
            Method::POST,
            &format!(
                "/api/v1/pentestprojects/{pid}/notes/{}/export/",
                parent["id"].as_str().unwrap()
            ),
            Some(json!({})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, imported) = a
        .post_multipart(
            "/api/v1/pentestusers/self/notes/import/",
            &[],
            Some(("file", "notes.tar.gz", &archive)),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{imported}");
    let imported = imported.as_array().unwrap();
    assert_eq!(imported.len(), 2);
    let recon = imported.iter().find(|n| n["title"] == "Recon").unwrap();
    let ports = imported.iter().find(|n| n["title"] == "Ports").unwrap();
    assert_eq!(ports["parent"], recon["id"]);
    let new_img = recon["text"]
        .as_str()
        .unwrap()
        .split("/images/name/")
        .nth(1)
        .unwrap()
        .trim_end_matches(')')
        .to_string();
    assert_eq!(
        a.raw(
            Method::GET,
            &format!("/api/v1/pentestusers/self/notes/images/name/{new_img}"),
            None
        )
        .await
        .0,
        StatusCode::OK,
        "image came along"
    );
    // Importing again into the same project keeps both copies (ids are renamed).
    let (s, again) = a
        .post_multipart(
            &format!("/api/v1/pentestprojects/{pid}/notes/import/"),
            &[],
            Some(("file", "notes.tar.gz", &archive)),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    assert_ne!(again[0]["id"], parent["id"]);
    let (_, all) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/notes/"))
        .await;
    assert_eq!(all.as_array().unwrap().len(), 4);
    let (s, dn) = a
        .post_multipart(
            &format!(
                "/api/v1/projecttypes/{}/import-notes/",
                design["id"].as_str().unwrap()
            ),
            &[],
            Some(("file", "notes.tar.gz", &archive)),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{dn}");
    assert!(
        dn[0]["text"].as_str().unwrap().contains("/assets/name/"),
        "{dn}"
    );
    let (_, d) = a
        .get(&format!(
            "/api/v1/projecttypes/{}/",
            design["id"].as_str().unwrap()
        ))
        .await;
    assert_eq!(d["default_notes"].as_array().unwrap().len(), 2);
    let (s, bad) = a
        .post_multipart(
            &format!("/api/v1/pentestprojects/{pid}/notes/import/"),
            &[],
            Some(("file", "x.tar.gz", b"not an archive")),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}");

    // ---- utilities ----
    let (_, cwes) = b3.get("/api/v1/utils/cwes/").await;
    assert!(cwes.as_array().unwrap().len() > 900);
    assert!(
        cwes.as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == 89 && c["name"].as_str().unwrap().contains("SQL"))
    );
    let (s, sp) = b3
        .post(
            "/api/v1/utils/spellcheck/",
            json!({"language": "en-US", "data": {"annotation": [{"text": "Thsi is"}]}}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{sp}");
    assert_eq!(sp["matches"][0]["length"], 4);
    assert_eq!(
        b3.post(
            "/api/v1/utils/spellcheck/words/",
            json!({"word": "two words"})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        b3.post("/api/v1/utils/spellcheck/words/", json!({"word": "AXIOM"}))
            .await
            .0,
        StatusCode::OK
    );
    let calls = mock.spell.lock().unwrap().clone();
    let check = &calls[0];
    assert!(
        check.contains(&("language".into(), "en-US".into()))
            && check.contains(&("username".into(), "languagetool".into()))
    );
    assert!(
        check
            .iter()
            .any(|(k, v)| k == "disabledRules" && v.contains("TODO")),
        "LanguageTool config passed on"
    );
    assert_eq!(
        b3.post(
            "/api/v1/utils/spellcheck/",
            json!({"language": "xx-XX", "data": {"annotation": []}})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        b3.get("/api/v1/utils/backuplogs/").await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(a.get("/api/v1/utils/backuplogs/").await.0, StatusCode::OK);
    assert_eq!(
        a.get("/api/v1/archivedprojects/tags/").await.0,
        StatusCode::OK
    );
    let date = chrono::Utc::now().to_rfc3339();
    assert_eq!(
        a.raw(
            Method::GET,
            &format!(
                "/api/v1/pentestprojects/{pid}/history/{}/images/name/{img_name}",
                urlencoding::encode(&date)
            ),
            None
        )
        .await
        .0,
        StatusCode::OK
    );
}
