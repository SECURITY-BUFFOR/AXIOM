//! Single sign-on: whom an identity provider signs in.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test single_sign_on -- --include-ignored`.

mod common;

use std::sync::{Arc, Mutex};

use axiom_core::users::UserService;
use axum::Json;
use axum::routing::{get, post};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::*;
use http::{Method, StatusCode, header};
use serde_json::{Value, json};

/// An identity provider that says about everybody what a test wants.
async fn provider() -> (String, Arc<Mutex<Value>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let claims = Arc::new(Mutex::new(Value::Null));
    let about = json!({
        "issuer": url,
        "authorization_endpoint": format!("{url}/authorize"),
        "token_endpoint": format!("{url}/token"),
    });
    let said = claims.clone();
    let token = move || async move {
        let claims = URL_SAFE_NO_PAD.encode(said.lock().unwrap().to_string());
        Json(json!({"id_token": format!("e30.{claims}.x")}))
    };
    let router = axum::Router::new()
        .route("/about", get(move || async move { Json(about) }))
        .route("/token", post(token));
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (url, claims)
}

/// Anybody can say at some providers that an address is theirs.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn an_address_that_is_not_verified_signs_nobody_in() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let (url, claims) = provider().await;
    let clients =
        json!({"corp": {"client_id": "axiom", "server_metadata_url": format!("{url}/about")}});
    ctx.config
        .set_db_values([("OIDC_AUTHLIB_OAUTH_CLIENTS", json!(clients.to_string()))]);
    let (name, _) = create_user(&ctx, false).await;
    let user = UserService::by_username(&ctx, &name)
        .await
        .unwrap()
        .unwrap();
    let email = format!("{name}@example.com");
    axiom_core::identities::create(&ctx, &user, "corp", &email, &user)
        .await
        .unwrap();
    for (says, expected) in [
        (json!(false), StatusCode::UNAUTHORIZED),
        (json!("false"), StatusCode::UNAUTHORIZED),
        (json!(true), StatusCode::OK),
        (json!("true"), StatusCode::OK),
        // Many never say it. There is a setting for them.
        (Value::Null, StatusCode::OK),
    ] {
        let mut client = Client::new(ctx.clone());
        let begin = "/api/v1/auth/login/oidc/corp/begin/";
        let host = [("host", "axiom.test")];
        let (_, _, headers) = client.call(Method::GET, begin, None, &host).await;
        let to = headers[header::LOCATION].to_str().unwrap().to_string();
        let asked = |name: &str| {
            let mut all = to.split(['?', '&']).filter_map(|p| p.split_once('='));
            all.find(|(key, _)| *key == name).unwrap().1.to_string()
        };
        *claims.lock().unwrap() = json!({
            "iss": url, "aud": "axiom", "exp": chrono::Utc::now().timestamp() + 60,
            "nonce": asked("nonce"), "email": email, "email_verified": says,
        });
        let state = asked("state");
        let back = format!("/api/v1/auth/login/oidc/corp/complete/?code=1&state={state}");
        let (status, v) = client.get(&back).await;
        assert_eq!(status, expected, "{says}: {v}");
    }
}
