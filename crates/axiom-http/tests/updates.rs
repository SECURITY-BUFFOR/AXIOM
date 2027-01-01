//! Superusers hear that a newer version is out.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test updates -- --include-ignored`.

#![allow(clippy::result_large_err)]

use std::sync::{Arc, Mutex};

use axiom_core::AppContext;
use axiom_core::tasks::run_task;
use axum::Router;
use axum::extract::State;
use axum::routing::get;
use http::StatusCode;
use serde_json::{Value, json};

mod common;
use common::*;

const OWN: &str = env!("CARGO_PKG_VERSION");

/// `Cargo.toml` as GitHub has it. Other versions come before and after the one that counts.
fn manifest(version: &str) -> String {
    format!(
        "[workspace.metadata]\nversion = \"77.0.0\"\n\n[workspace.package]\nedition = \"2024\"\n\
         version = \"{version}\"\n\n[workspace.dependencies.serde]\nversion = \"88.0.0\"\n"
    )
}

/// What the stand-in for GitHub answers, and how often it was asked.
#[derive(Clone)]
struct Source {
    answer: Arc<Mutex<(StatusCode, String)>>,
    asked: Arc<Mutex<Vec<http::HeaderMap>>>,
}

impl Source {
    async fn start(version: &str) -> (Self, String) {
        let source = Self {
            answer: Arc::new(Mutex::new((StatusCode::OK, manifest(version)))),
            asked: Arc::default(),
        };
        let answer = |State(s): State<Source>, headers: http::HeaderMap| async move {
            s.asked.lock().unwrap().push(headers);
            s.answer.lock().unwrap().clone()
        };
        let app = Router::new()
            .route("/Cargo.toml", get(answer))
            .with_state(source.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/Cargo.toml", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (source, url)
    }

    fn says(&self, status: StatusCode, text: &str) {
        *self.answer.lock().unwrap() = (status, text.into());
    }

    fn asked(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

/// What the web interface of this person is told.
async fn told(c: &mut Client) -> Option<Value> {
    let (status, body) = c.get("/api/public/utils/settings/").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body.get("update").cloned()
}

/// One test, because all of it is about the same row of the database.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn superusers_are_told_until_the_server_is_updated() {
    let Some(ctx) = context().await else { return };
    let (source, url) = Source::start("99.10.0").await;
    let with = async |update_check_url| {
        let mut settings = (*ctx.settings).clone();
        settings.update_check_url = update_check_url;
        settings.image = Some(format!("registry.test/axiom:{OWN}"));
        AppContext::init(settings).await.unwrap()
    };
    let ctx = with(Some(url)).await;
    axiom_db::sqlx::query("DELETE FROM periodic_tasks WHERE id = 'check_updates'")
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    let (name, password) = create_user(&ctx, true).await;
    let mut admin = login(&ctx, &name, &password).await;
    assert_eq!(told(&mut admin).await, Some(Value::Null), "not asked yet");

    let summary = run_task(&ctx, "check_updates").await.unwrap();
    assert_eq!(summary, format!("99.10.0 is out, this is {OWN}"));
    // Superuser mode is off here.
    let update = json!({
        "version": "99.10.0", "running": OWN,
        "command": "deploy/update.sh --image registry.test/axiom:99.10.0",
    });
    assert_eq!(told(&mut admin).await, Some(update));
    // Nobody else learns that this server is old.
    let (name, password) = create_user(&ctx, false).await;
    assert_eq!(told(&mut login(&ctx, &name, &password).await).await, None);
    assert_eq!(told(&mut Client::new(ctx.clone())).await, None);

    // Without a usable answer the last one stays.
    for (status, text) in [
        (StatusCode::NOT_FOUND, "404: Not Found"),
        (StatusCode::OK, "<html>Sign in to the network</html>"),
        (StatusCode::OK, "[workspace.package]\nversion = \"<b>\"\n"),
    ] {
        source.says(status, text);
        let problem = run_task(&ctx, "check_updates").await.unwrap_err();
        let problem = problem.message();
        assert!(problem.contains("127.0.0.1"), "{problem}");
        assert!(problem.contains("UPDATE_CHECK=false"), "{problem}");
        assert_eq!(told(&mut admin).await.unwrap()["version"], "99.10.0");
    }

    // Switched off, nobody asks and nobody is told.
    let asked = source.asked();
    let off = with(None).await;
    let summary = run_task(&off, "check_updates").await.unwrap();
    assert_eq!(summary, "switched off");
    assert_eq!(source.asked(), asked);
    assert_eq!(axiom_core::updates::available(&off).await.unwrap(), None);

    // As after an update: the newest version is the one that runs.
    source.says(StatusCode::OK, &manifest(OWN));
    let summary = run_task(&ctx, "check_updates").await.unwrap();
    assert_eq!(summary, format!("{OWN} is the newest version"));
    assert_eq!(told(&mut admin).await, Some(Value::Null));
    // A server that is ahead, for example one of a developer.
    source.says(StatusCode::OK, &manifest("0.0.1"));
    run_task(&ctx, "check_updates").await.unwrap();
    assert_eq!(told(&mut admin).await, Some(Value::Null));

    // The question says nothing about this server.
    for headers in source.asked.lock().unwrap().iter() {
        let names: Vec<_> = headers.keys().map(|k| k.as_str()).collect();
        assert!(
            names.iter().all(|n| ["accept", "host"].contains(n)),
            "{names:?}"
        );
    }
}
