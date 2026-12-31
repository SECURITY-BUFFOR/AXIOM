//! What the tests of the plugins share: a server with plugins, and an administrator.

#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use axiom_core::AppContext;
use axiom_db::sqlx;
use axiom_plugins::PluginRegistry;
use axum::Json;
use http::StatusCode;
use serde_json::{Value, json};

use super::common::{Client, create_user};

/// The application with these plugins switched on and these settings. Needs a database of its own:
/// they are stored, because with Redis AXIOM reads the stored ones again at any time.
pub async fn app(
    ctx: &AppContext,
    plugins: &[&str],
    settings: &[(&str, Value)],
) -> (axum::Router, Arc<PluginRegistry>) {
    let mut settings = settings.to_vec();
    settings.push(("ENABLED_PLUGINS", json!(plugins)));
    for (id, value) in &settings {
        sqlx::query(
            "INSERT INTO config_values (id, value) VALUES ($1, $2)
             ON CONFLICT (id) DO UPDATE SET value = EXCLUDED.value",
        )
        .bind(id)
        .bind(ctx.cipher.enc_json(value).unwrap())
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    }
    ctx.config.set_db_values(settings);
    axiom_plugins::app(ctx)
}

/// An administrator in admin mode.
pub async fn admin(ctx: &AppContext, router: &axum::Router) -> Client {
    let (name, pw) = create_user(ctx, true).await;
    let mut c = Client::with_router(router.clone());
    // The second sign-in confirms the identity, which admin mode needs.
    for _ in 0..2 {
        let login = json!({"username": name, "password": pw});
        let (s, body) = c.post("/api/v1/auth/login/", login).await;
        assert_eq!(s, StatusCode::OK, "{body}");
    }
    let (s, body) = c
        .post("/api/v1/pentestusers/self/admin/enable/", json!({}))
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    c
}

/// The same person in a second tab.
pub fn second(c: &Client) -> Client {
    Client {
        app: c.app.clone(),
        cookies: c.cookies.clone(),
        bearer: None,
    }
}

/// A new project with the standard design.
pub async fn project(c: &mut Client) -> String {
    let (s, design) = c
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "Plugins", "scope": "global"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{design}");
    let (s, project) = c
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "Plugins", "project_type": design["id"]}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{project}");
    project["id"].as_str().unwrap().to_string()
}

/// A server that keeps what is sent to it and gives the prepared answers first, then 200.
#[derive(Clone, Default)]
pub struct Receiver {
    pub received: Arc<Mutex<Vec<Value>>>,
    pub answers: Arc<Mutex<VecDeque<u16>>>,
}

impl Receiver {
    /// Starts it; every path takes JSON.
    pub async fn start(&self) -> String {
        let this = self.clone();
        let app = axum::Router::new().fallback(async move |Json(v): Json<Value>| {
            let status = this.answers.lock().unwrap().pop_front().unwrap_or(200);
            if status == 200 {
                this.received.lock().unwrap().push(v);
            }
            StatusCode::from_u16(status).unwrap()
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    pub fn all(&self) -> Vec<Value> {
        self.received.lock().unwrap().clone()
    }

    pub async fn wait(&self, n: usize) -> Vec<Value> {
        super::common::eventually("enough requests", async || self.all().len() >= n).await;
        self.all()
    }
}

/// Makes `plugin.toml` and other files the only external plugin of `ctx`.
pub fn external(ctx: &mut AppContext, files: &[(&str, &str)]) {
    let name = format!("axiom-plugin-{}", axiom_crypto::hash::random_hex(6));
    let dir = std::env::temp_dir().join(name).join("plugin");
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let mut settings = (*ctx.settings).clone();
    settings.plugin_dirs = vec![dir.parent().unwrap().to_path_buf()];
    ctx.settings = Arc::new(settings);
}
