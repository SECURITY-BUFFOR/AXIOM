//! Single sign-on: whom an identity provider signs in, and when it confirms who somebody is.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test single_sign_on -- --include-ignored`.

mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axiom_core::users::UserService;
use axiom_core::{AppContext, identities};
use axum::Json;
use axum::routing::{get, post};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use common::*;
use http::{Method, StatusCode, header};
use serde_json::{Value, json};

const ENABLE: &str = "/api/v1/pentestusers/self/admin/enable";
const BEGIN: &str = "/api/v1/auth/login/oidc/corp/begin";

/// An identity provider that says about everybody what a test wants.
#[derive(Clone)]
struct Provider {
    url: String,
    claims: Arc<Mutex<Value>>,
    /// What it says about everybody besides.
    more: Arc<Mutex<Value>>,
}

impl Provider {
    async fn start() -> Self {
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
        let more = Arc::new(Mutex::new(json!({})));
        Self { url, claims, more }
    }
}

struct World {
    ctx: AppContext,
    provider: Provider,
}

impl World {
    async fn new() -> Option<Self> {
        let ctx = own_context(|_| {}).await?;
        let provider = Provider::start().await;
        let about = format!("{}/about", provider.url);
        let clients = json!({"corp": {"client_id": "axiom", "server_metadata_url": about}});
        ctx.config.set_db_values([
            ("OIDC_AUTHLIB_OAUTH_CLIENTS", json!(clients.to_string())),
            ("REMOTE_USER_AUTH_ENABLED", json!(true)),
        ]);
        Some(Self { ctx, provider })
    }

    /// An administrator whom both kinds of single sign-on know by their name.
    async fn administrator(&self, has_password: bool) -> (String, String) {
        let (name, password) = create_user(&self.ctx, true).await;
        let ctx = &self.ctx;
        let user = UserService::by_username(ctx, &name).await.unwrap().unwrap();
        for provider in ["corp", "remoteuser"] {
            identities::create(ctx, &user, provider, &name, &user)
                .await
                .unwrap();
        }
        axiom_db::sqlx::query("UPDATE users SET local_login_allowed = $2 WHERE id = $1")
            .bind(user.id)
            .bind(has_password)
            .execute(&ctx.db.pool)
            .await
            .unwrap();
        (name, password)
    }

    /// Goes to the provider and back. It says that `name` signed in there so many seconds ago.
    async fn through(
        &self,
        client: &mut Client,
        query: &str,
        name: &str,
        ago: Option<i64>,
    ) -> (StatusCode, Value) {
        let begin = format!("{BEGIN}{query}");
        let host = [("host", "axiom.test")];
        let (status, _, headers) = client.call(Method::GET, &begin, None, &host).await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        let to = headers[header::LOCATION].to_str().unwrap();
        let (_, asked) = to.split_once('?').unwrap();
        let asked: HashMap<String, String> = form_urlencoded::parse(asked.as_bytes())
            .into_owned()
            .collect();
        let now = Utc::now().timestamp();
        let mut claims = json!({
            "iss": self.provider.url, "aud": "axiom", "exp": now + 60,
            "nonce": asked["nonce"], "email": name,
        });
        if let Some(ago) = ago {
            claims["auth_time"] = json!(now - ago);
        }
        for (claim, value) in self.provider.more.lock().unwrap().as_object().unwrap() {
            claims[claim] = value.clone();
        }
        *self.provider.claims.lock().unwrap() = claims;
        let state = &asked["state"];
        let back = format!("/api/v1/auth/login/oidc/corp/complete?code=1&state={state}");
        client.get(&back).await
    }
}

async fn by_header(client: &mut Client, name: &str) -> (StatusCode, Value) {
    let url = "/api/v1/auth/login/remoteuser";
    let header = [("remote-user", name)];
    let (status, v, _) = client
        .call(Method::POST, url, Some(json!({})), &header)
        .await;
    (status, v)
}

/// Whether this session may do what needs a confirmation.
async fn is_confirmed(client: &mut Client) -> bool {
    let (status, v) = client.post(ENABLE, json!({})).await;
    if status == StatusCode::OK {
        return true;
    }
    assert_eq!(v["code"], "reauth-required", "{v}");
    false
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn refused_sign_ins_are_in_the_log() {
    let Some(w) = World::new().await else {
        return;
    };
    let (name, _) = w.administrator(true).await;
    let mut client = Client::new(w.ctx.clone());
    let (status, _) = w
        .through(&mut client, "", "stranger@example.com", None)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = by_header(&mut client, "stranger").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    *w.provider.more.lock().unwrap() = json!({"email_verified": false});
    let (status, _) = w.through(&mut client, "", &name, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let mut admin = admin_mode(&w.ctx).await;
    let log = "/api/v1/utils/auditlog/?type=auth.sign_in.failed";
    let (_, log) = admin.get(log).await;
    let said: Vec<&Value> = log["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["data"])
        .collect();
    let refusal = |provider: &str, identity: &str, reason: &str| json!({"provider": provider, "identity": identity, "reason": reason});
    assert_eq!(
        said,
        [
            &refusal("corp", &name, "not_verified"),
            &refusal("remoteuser", "stranger", "not_linked"),
            &refusal("corp", "stranger@example.com", "not_linked"),
        ]
    );
}

/// Whoever finds an unlocked browser gets through the provider without a question.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_silent_sign_in_confirms_nothing() {
    let Some(w) = World::new().await else {
        return;
    };
    let (name, password) = w.administrator(true).await;
    let mut client = Client::new(w.ctx.clone());
    let (status, v) = w.through(&mut client, "", &name, None).await;
    assert_eq!((status, &v["status"]), (StatusCode::OK, &json!("success")));
    assert!(!is_confirmed(&mut client).await);

    // Once more, without asking for a confirmation. They stay signed in.
    let (status, v) = w.through(&mut client, "", &name, None).await;
    assert_eq!((status, &v["status"]), (StatusCode::OK, &json!("success")));
    assert!(!is_confirmed(&mut client).await);
    // The browser can leave out that the provider should ask, but not what it says about it.
    for ago in [None, Some(3600)] {
        let (status, v) = w.through(&mut client, "?reauth=1", &name, ago).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{ago:?} {v}");
        assert!(!is_confirmed(&mut client).await, "{ago:?}");
    }
    // The proxy says the same in every request.
    let (status, v) = by_header(&mut client, &name).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{v}");
    assert!(v["detail"].as_str().unwrap().contains("password"), "{v}");
    assert!(!is_confirmed(&mut client).await);

    // They are still signed in, and the password counts.
    let account = json!({"username": name, "password": password});
    let (status, _) = client.post("/api/v1/auth/login", account).await;
    assert_eq!(status, StatusCode::OK);
    assert!(is_confirmed(&mut client).await);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_provider_that_asked_confirms_it() {
    let Some(w) = World::new().await else {
        return;
    };
    let (name, _) = w.administrator(true).await;
    let mut client = Client::new(w.ctx.clone());
    w.through(&mut client, "", &name, Some(3600)).await;
    let (status, v) = w.through(&mut client, "?reauth=1", &name, Some(0)).await;
    assert_eq!((status, &v["status"]), (StatusCode::OK, &json!("success")));
    assert!(is_confirmed(&mut client).await);
}

/// Otherwise nobody could be an administrator who has no password here.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn without_a_password_the_provider_is_all_there_is() {
    let Some(w) = World::new().await else {
        return;
    };
    let (name, _) = w.administrator(false).await;
    let mut client = Client::new(w.ctx.clone());
    w.through(&mut client, "", &name, None).await;
    w.through(&mut client, "", &name, None).await;
    assert!(!is_confirmed(&mut client).await);
    // It says itself that it did not ask.
    let (status, _) = w.through(&mut client, "?reauth=1", &name, Some(3600)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!is_confirmed(&mut client).await);
    let (status, _) = w.through(&mut client, "?reauth=1", &name, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(is_confirmed(&mut client).await);

    let mut client = Client::new(w.ctx.clone());
    by_header(&mut client, &name).await;
    assert!(!is_confirmed(&mut client).await);
    assert_eq!(by_header(&mut client, &name).await.0, StatusCode::OK);
    assert!(is_confirmed(&mut client).await);
}

/// Anybody can say at some providers that an address is theirs.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn an_address_that_is_not_verified_signs_nobody_in() {
    let Some(w) = World::new().await else {
        return;
    };
    let (name, _) = w.administrator(true).await;
    for (says, expected) in [
        (json!(false), StatusCode::UNAUTHORIZED),
        (json!("false"), StatusCode::UNAUTHORIZED),
        (json!(true), StatusCode::OK),
        (json!("true"), StatusCode::OK),
        // Many never say it. There is a setting for them.
        (Value::Null, StatusCode::OK),
    ] {
        let mut client = Client::new(w.ctx.clone());
        *w.provider.more.lock().unwrap() = json!({"email_verified": says});
        let (status, v) = w.through(&mut client, "", &name, None).await;
        assert_eq!(status, expected, "{says}: {v}");
    }
}

/// The browser leaves the session out there, so a new one would take its place.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_link_elsewhere_signs_nobody_out() {
    let Some(w) = World::new().await else {
        return;
    };
    let mut client = Client::new(w.ctx.clone());
    client.get("/api/public/utils/settings").await;
    let mut from = async |site: &str| {
        let header = [("sec-fetch-site", site), ("host", "axiom.test")];
        let (status, _, headers) = client.call(Method::GET, BEGIN, None, &header).await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        let to = headers[header::LOCATION].to_str().unwrap().to_string();
        (to, headers.contains_key(header::SET_COOKIE))
    };
    assert_eq!(from("cross-site").await, ("/".into(), false));
    for own in ["same-origin", "none"] {
        let (to, has_session) = from(own).await;
        assert!(to.starts_with(&w.provider.url), "{to}");
        assert!(has_session || own == "none", "{own}");
    }
}
