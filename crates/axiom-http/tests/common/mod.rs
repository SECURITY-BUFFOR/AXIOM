//! Shared helpers for the end-to-end tests (real PostgreSQL, optional Redis).
#![allow(dead_code, clippy::result_large_err)]

use std::collections::HashMap;

use axiom_config::Settings;
use axiom_core::AppContext;
use axum::body::Body;
use http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::{Layer, ServiceExt};
use tower_http::normalize_path::NormalizePathLayer;

pub struct Client {
    pub app: tower_http::normalize_path::NormalizePath<axum::Router>,
    pub cookies: HashMap<String, String>,
    pub bearer: Option<String>,
}

impl Client {
    pub fn new(ctx: AppContext) -> Self {
        Self::with_router(axiom_http::build_router(ctx))
    }

    /// Client for a prepared router (e.g. with plugins).
    pub fn with_router(router: axum::Router) -> Self {
        Self {
            app: NormalizePathLayer::trim_trailing_slash().layer(router),
            cookies: HashMap::new(),
            bearer: None,
        }
    }

    pub async fn call(
        &mut self,
        method: Method,
        path: &str,
        body: Option<Value>,
        extra: &[(&str, &str)],
    ) -> (StatusCode, Value, http::HeaderMap) {
        let mut req = Request::builder().method(method).uri(path);
        if !self.cookies.is_empty() {
            let cookie = self
                .cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ");
            req = req.header(header::COOKIE, cookie);
        }
        if let Some(b) = &self.bearer {
            req = req.header(header::AUTHORIZATION, format!("Bearer {b}"));
        }
        for (k, v) in extra {
            req = req.header(*k, *v);
        }
        let req = match body {
            Some(b) => req
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(b.to_string()))
                .unwrap(),
            None => req.body(Body::empty()).unwrap(),
        };
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        for sc in headers.get_all(header::SET_COOKIE) {
            if let Ok(c) = cookie::Cookie::parse(sc.to_str().unwrap().to_string()) {
                if c.value().is_empty() {
                    self.cookies.remove(c.name());
                } else {
                    self.cookies
                        .insert(c.name().to_string(), c.value().to_string());
                }
            }
        }
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let json = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or(Value::String(String::from_utf8_lossy(&bytes).into()))
        };
        (status, json, headers)
    }

    pub async fn get(&mut self, path: &str) -> (StatusCode, Value) {
        let (s, v, _) = self.call(Method::GET, path, None, &[]).await;
        (s, v)
    }

    pub async fn post(&mut self, path: &str, body: Value) -> (StatusCode, Value) {
        let (s, v, _) = self.call(Method::POST, path, Some(body), &[]).await;
        (s, v)
    }

    pub async fn patch(&mut self, path: &str, body: Value) -> (StatusCode, Value) {
        let (s, v, _) = self.call(Method::PATCH, path, Some(body), &[]).await;
        (s, v)
    }

    pub async fn delete(&mut self, path: &str) -> (StatusCode, Value) {
        let (s, v, _) = self.call(Method::DELETE, path, None, &[]).await;
        (s, v)
    }
}

pub async fn context() -> Option<AppContext> {
    context_with(|_| {}).await
}

/// A database that nobody else uses, for tests that change what all share.
pub async fn own_context(change: impl FnOnce(&mut Settings)) -> Option<AppContext> {
    use axiom_db::sqlx::{self, Connection};
    let shared = std::env::var("DATABASE_URL").ok()?;
    let name = format!("own_{}", axiom_crypto::hash::random_hex(8));
    let mut db = sqlx::PgConnection::connect(&shared).await.expect("connect");
    sqlx::query(&format!("CREATE DATABASE {name}"))
        .execute(&mut db)
        .await
        .expect("create a database");
    let (server, _) = shared.rsplit_once('/').expect("a database in the address");
    let url = format!("{server}/{name}");
    context_with(|s| {
        s.database_url = url;
        change(s);
    })
    .await
}

/// Waits until `check` says yes.
pub async fn eventually(what: &str, mut check: impl AsyncFnMut() -> bool) {
    let start = std::time::Instant::now();
    while !check().await {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "never happened: {what}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn context_with(change: impl FnOnce(&mut Settings)) -> Option<AppContext> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init();
    let url = std::env::var("DATABASE_URL").ok()?;
    let mut settings = Settings::from_env().expect("settings");
    settings.database_url = url;
    settings.secret_key =
        "integration-test-secret-key-at-least-fifty-characters-long-0123456789".into();
    settings.allow_insecure_defaults = true;
    settings.encryption_plaintext_fallback = true;
    settings.redis_url = std::env::var("REDIS_URL").ok();
    settings.update_check_url = None;
    // Most tests set values in memory only. With Redis the stored ones replace them as soon as the
    // program listens there, and on a slow machine that is in the middle of a test.
    settings.load_configurations_from_db = false;
    let media =
        std::env::temp_dir().join(format!("axiom-smoke-{}", axiom_crypto::hash::random_hex(4)));
    for a in [
        &mut settings.storage.images,
        &mut settings.storage.files,
        &mut settings.storage.assets,
        &mut settings.storage.archived,
    ] {
        a.location = media
            .join(a.location.rsplit('/').next().unwrap_or("x"))
            .to_string_lossy()
            .into_owned();
    }
    change(&mut settings);
    let ctx = AppContext::init(settings).await.expect("context");
    ctx.db.migrate().await.expect("migrate");
    Some(ctx)
}

pub async fn create_user(ctx: &AppContext, superuser: bool) -> (String, String) {
    let username = format!("smoke-{}", axiom_crypto::hash::random_hex(6));
    let password = format!("Pw-{}-xyz!", axiom_crypto::hash::random_hex(8));
    axiom_core::users::UserService::create(
        ctx,
        axiom_core::users::CreateUserInput {
            username: username.clone(),
            password: Some(password.clone()),
            is_active: true,
            is_superuser: superuser,
            can_login_local: true,
            ..Default::default()
        },
    )
    .await
    .expect("create user");
    (username, password)
}

/// A request whose body has not arrived yet, although the server works on it already.
pub struct Held {
    rest: tokio::sync::oneshot::Sender<axum::body::Bytes>,
    answer: tokio::task::JoinHandle<http::Response<Body>>,
}

impl Held {
    pub async fn send(ctx: &AppContext, client: &Client, method: Method, path: &str) -> Self {
        let (begins, begun) = tokio::sync::oneshot::channel();
        let (rest, comes) = tokio::sync::oneshot::channel();
        let body = Body::from_stream(futures_util::stream::once(async move {
            // Whoever reads it has looked at the session before.
            let _ = begins.send(());
            comes.await.map_err(std::io::Error::other)
        }));
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::COOKIE, cookie_header(&client.cookies))
            .header(header::CONTENT_TYPE, "application/json")
            .body(body)
            .unwrap();
        let router = axiom_http::build_router(ctx.clone());
        let answer = tokio::spawn(async move { router.oneshot(request).await.unwrap() });
        begun.await.unwrap();
        Self { rest, answer }
    }

    pub async fn finish(self, body: Value) -> http::Response<Body> {
        self.rest.send(body.to_string().into()).unwrap();
        self.answer.await.unwrap()
    }
}

// ---- websocket helpers ----

use std::net::SocketAddr;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

pub type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

pub async fn spawn_server(ctx: AppContext) -> SocketAddr {
    let app = NormalizePathLayer::trim_trailing_slash().layer(axiom_http::build_router(ctx));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            axum::ServiceExt::<Request<axum::body::Body>>::into_make_service_with_connect_info::<
                SocketAddr,
            >(app),
        )
        .await
        .unwrap();
    });
    addr
}

pub fn cookie_header(cookies: &HashMap<String, String>) -> String {
    cookies
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ")
}

pub async fn ws_connect(
    addr: SocketAddr,
    project_id: &str,
    cookies: &HashMap<String, String>,
    origin: &str,
) -> Result<Ws, tokio_tungstenite::tungstenite::Error> {
    let mut req = format!("ws://{addr}/api/ws/pentestprojects/{project_id}/reporting/")
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert("cookie", cookie_header(cookies).parse().unwrap());
    req.headers_mut().insert("origin", origin.parse().unwrap());
    tokio_tungstenite::connect_async(req)
        .await
        .map(|(ws, _)| ws)
}

/// Next JSON message; `None` when the socket closed (close code returned via `closed`).
pub async fn recv(ws: &mut Ws) -> Result<Value, Option<u16>> {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("timed out waiting for a websocket message");
        match msg {
            Some(Ok(Message::Text(t))) => return Ok(serde_json::from_str(&t).unwrap()),
            Some(Ok(Message::Close(frame))) => return Err(frame.map(|f| u16::from(f.code))),
            Some(Ok(_)) => continue,
            Some(Err(_)) | None => return Err(None),
        }
    }
}

pub async fn recv_until(ws: &mut Ws, what: &str, pred: impl Fn(&Value) -> bool) -> Value {
    loop {
        match recv(ws).await {
            Ok(v) if pred(&v) => return v,
            Ok(_) => continue,
            Err(code) => panic!("socket closed ({code:?}) while waiting for {what}"),
        }
    }
}

pub async fn send(ws: &mut Ws, v: Value) {
    ws.send(Message::Text(v.to_string().into())).await.unwrap();
}

pub fn is_type(v: &Value, t: &str) -> bool {
    v["type"] == t
}

pub async fn login(ctx: &AppContext, username: &str, password: &str) -> Client {
    let mut c = Client::new(ctx.clone());
    let (status, body) = c
        .post(
            "/api/v1/auth/login/",
            json!({"username": username, "password": password}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    c
}

/// Signed in and confirmed the identity a moment ago (a second sign-in in the session).
pub async fn confirmed(ctx: &AppContext, username: &str, password: &str) -> Client {
    let mut c = login(ctx, username, password).await;
    let account = json!({"username": username, "password": password});
    let (status, body) = c.post("/api/v1/auth/login/", account).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    c
}

/// A new administrator with admin mode on.
pub async fn admin_mode(ctx: &AppContext) -> Client {
    let (name, password) = create_user(ctx, true).await;
    let mut c = confirmed(ctx, &name, &password).await;
    let enable = "/api/v1/pentestusers/self/admin/enable/";
    let (status, body) = c.post(enable, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    c
}

// ---- multipart and binary helpers ----

pub fn multipart_body(
    boundary: &str,
    fields: &[(&str, &str)],
    file: Option<(&str, &str, &[u8])>,
) -> Vec<u8> {
    let mut body = Vec::new();
    for (k, v) in fields {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")
                .as_bytes(),
        );
    }
    if let Some((field, filename, data)) = file {
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
        body.extend_from_slice(data);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

impl Client {
    pub async fn post_multipart(
        &mut self,
        path: &str,
        fields: &[(&str, &str)],
        file: Option<(&str, &str, &[u8])>,
    ) -> (StatusCode, Value) {
        self.post_multipart_with(path, fields, file, &[]).await
    }

    /// [`Self::post_multipart`] with extra request headers.
    pub async fn post_multipart_with(
        &mut self,
        path: &str,
        fields: &[(&str, &str)],
        file: Option<(&str, &str, &[u8])>,
        extra: &[(&str, &str)],
    ) -> (StatusCode, Value) {
        let boundary = "axiomboundary7a9c";
        let body = multipart_body(boundary, fields, file);
        let mut req = Request::builder().method(Method::POST).uri(path).header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        );
        for (k, v) in extra {
            req = req.header(*k, *v);
        }
        if !self.cookies.is_empty() {
            let cookie = self
                .cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ");
            req = req.header(header::COOKIE, cookie);
        }
        if let Some(b) = &self.bearer {
            req = req.header(header::AUTHORIZATION, format!("Bearer {b}"));
        }
        // Form-encoded bodies need the double-submit token, like the browser frontend sends it.
        if let Some(token) = self.cookies.get("csrftoken") {
            req = req.header("x-csrftoken", token.clone());
        }
        let res = self
            .app
            .clone()
            .oneshot(req.body(Body::from(body)).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes)
                .unwrap_or(Value::String(String::from_utf8_lossy(&bytes).into())),
        )
    }

    pub async fn raw(
        &mut self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Vec<u8>, http::HeaderMap) {
        let mut req = Request::builder().method(method).uri(path);
        if !self.cookies.is_empty() {
            let cookie = self
                .cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ");
            req = req.header(header::COOKIE, cookie);
        }
        let req = match body {
            Some(b) => req
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(b.to_string()))
                .unwrap(),
            None => req.body(Body::empty()).unwrap(),
        };
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        (
            status,
            res.into_body().collect().await.unwrap().to_bytes().to_vec(),
            headers,
        )
    }
}

pub fn tiny_png() -> Vec<u8> {
    // 1x1 opaque PNG.
    vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8,
        0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ]
}

/// Connect a websocket to any path (panics when the handshake is refused).
pub async fn ws_connect_path(
    addr: SocketAddr,
    path: &str,
    cookies: &HashMap<String, String>,
    origin: &str,
) -> Ws {
    let mut req = format!("ws://{addr}{path}").into_client_request().unwrap();
    if !cookies.is_empty() {
        req.headers_mut()
            .insert("cookie", cookie_header(cookies).parse().unwrap());
    }
    req.headers_mut().insert("origin", origin.parse().unwrap());
    match tokio_tungstenite::connect_async(req).await {
        Ok((ws, _)) => ws,
        Err(e) => panic!("websocket {path} refused: {e}"),
    }
}

// ---- projects ----

/// A new project with a design of its own; returns its id.
pub async fn new_project(admin: &mut Client, name: &str) -> String {
    let design = json!({"name": format!("{name} design"), "scope": "global"});
    let (s, design) = admin.post("/api/v1/projecttypes/", design).await;
    assert_eq!(s, StatusCode::CREATED, "{design}");
    let project = json!({"name": name, "project_type": design["id"]});
    let (s, project) = admin.post("/api/v1/pentestprojects/", project).await;
    assert_eq!(s, StatusCode::CREATED, "{project}");
    text(&project["id"])
}

pub fn text(v: &Value) -> String {
    v.as_str().unwrap_or_else(|| panic!("no text: {v}")).into()
}

pub fn id_of(v: &str) -> uuid::Uuid {
    uuid::Uuid::parse_str(v).unwrap()
}

/// Uploads a picture under `name`; returns the name it is stored as.
pub async fn upload_picture(c: &mut Client, project: &str, name: &str) -> String {
    let path = format!("/api/v1/pentestprojects/{project}/upload/");
    let file = Some(("file", name, &tiny_png()[..]));
    let (s, picture) = c.post_multipart(&path, &[], file).await;
    assert_eq!(s, StatusCode::CREATED, "{picture}");
    text(&picture["name"])
}
