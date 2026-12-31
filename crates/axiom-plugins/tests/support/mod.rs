//! What the tests of the plugins share: a server with plugins, and an administrator.

#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::Arc;

use axiom_core::AppContext;
use axiom_plugins::PluginRegistry;
use http::StatusCode;
use serde_json::{Value, json};

use super::common::{Client, create_user};

/// The application with these builtin plugins switched on and these settings.
pub fn app(
    ctx: &AppContext,
    plugins: &[&str],
    settings: &[(&str, Value)],
) -> (axum::Router, Arc<PluginRegistry>) {
    let settings = settings.iter().map(|(k, v)| (k.to_string(), v.clone()));
    let mut db: HashMap<String, Value> = settings.collect();
    db.insert("ENABLED_PLUGINS".into(), json!(plugins));
    ctx.config.set_db_values(db);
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
