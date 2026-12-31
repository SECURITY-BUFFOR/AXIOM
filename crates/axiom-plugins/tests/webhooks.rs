//! Webhooks: deliveries arrive in order, survive a restart, and keep the address secret.
//!
//! Needs DATABASE_URL: `DATABASE_URL=… cargo test -p axiom-plugins --test webhooks -- --include-ignored`

#![allow(clippy::result_large_err)]

#[path = "../../axiom-http/tests/common/mod.rs"]
mod common;
mod support;

use axiom_config::Settings;
use axiom_core::{AppContext, events};
use axiom_db::sqlx;
use axiom_plugins::builtin::hooks;
use common::*;
use http::StatusCode;
use serde_json::{Value, json};
use support::Receiver;
use tokio::runtime::Runtime;

fn endpoints(urls: &[String]) -> (&'static str, Value) {
    let list: Vec<Value> = urls.iter().map(|url| json!({"url": url})).collect();
    (hooks::ENDPOINTS, json!(json!(list).to_string()))
}

fn emit(ctx: &AppContext, object: String) {
    events::emit(ctx, "note.created", None, Some(object), None, json!({}));
}

fn objects(received: &[Value]) -> Vec<String> {
    let ids = received.iter().map(|e| &e["data"]["object_id"]);
    ids.map(|id| id.as_str().unwrap().to_string()).collect()
}

async fn log(c: &mut Client) -> Vec<Value> {
    let (s, list) = c
        .get(&format!("/api/plugins/{}/api/deliveries", hooks::ID))
        .await;
    assert_eq!(s, StatusCode::OK, "{list}");
    list.as_array().unwrap().clone()
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn deliveries_arrive_in_order_and_are_logged_without_the_address() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let receiver = Receiver::default();
    let urls = [
        format!("{}/hook/TOKEN", receiver.start().await),
        // Nobody listens here.
        "http://user:TOKEN@127.0.0.1:9/hook/TOKEN?key=TOKEN".to_string(),
    ];
    let (router, _) = support::app(&ctx, &["hooks"], &[endpoints(&urls)]).await;
    let ids: Vec<String> = (0..60).map(|n| n.to_string()).collect();
    ids.iter().for_each(|id| emit(&ctx, id.clone()));
    assert_eq!(objects(&receiver.wait(ids.len()).await), ids);
    let mut c = support::admin(&ctx, &router).await;
    eventually("both results", async || {
        let log = log(&mut c).await;
        let has = |status: &str| log.iter().any(|d| d["status"] == status);
        has("delivered") && has("retrying")
    })
    .await;
    let log = json!(log(&mut c).await).to_string();
    assert!(log.contains("http://127.0.0.1:9\""), "{log}");
    assert!(!log.contains("TOKEN"), "{log}");
    let stored: Vec<String> = sqlx::query_scalar("SELECT value::text FROM plugin_kv")
        .fetch_all(&ctx.db.pool)
        .await
        .unwrap();
    assert!(!stored.concat().contains("TOKEN"));
}

/// Starts AXIOM with these addresses in a runtime of its own, which can be stopped.
fn start(url: &str, urls: &[String]) -> (Runtime, AppContext, axum::Router) {
    let runtime = Runtime::new().unwrap();
    let (ctx, router) = runtime.block_on(async {
        let mut settings: Settings = (*context().await.unwrap().settings).clone();
        settings.database_url = url.into();
        let ctx = AppContext::init(settings).await.unwrap();
        let (router, _) = support::app(&ctx, &["hooks"], &[endpoints(urls)]).await;
        (ctx, router)
    });
    (runtime, ctx, router)
}

#[test]
#[ignore = "needs DATABASE_URL"]
fn deliveries_go_on_after_a_restart() {
    if std::env::var("DATABASE_URL").is_err() {
        return;
    }
    let outside = Runtime::new().unwrap();
    let receiver = Receiver::default();
    receiver.answers.lock().unwrap().push_back(503);
    let (database, address) = outside.block_on(async {
        let ctx = own_context(|_| {}).await.unwrap();
        (ctx.settings.database_url.clone(), receiver.start().await)
    });
    let urls = [address, "http://127.0.0.1:9/".to_string()];

    let (first, ctx, _) = start(&database, &urls);
    emit(&ctx, "x".into());
    outside.block_on(eventually("a refused attempt", async || {
        receiver.answers.lock().unwrap().is_empty()
    }));
    std::thread::sleep(std::time::Duration::from_millis(500));
    first.shutdown_background();
    assert!(receiver.all().is_empty());

    // The second address is gone from the settings.
    let (second, ctx, router) = start(&database, &urls[..1]);
    outside.block_on(receiver.wait(1));
    assert_eq!(objects(&receiver.all()), ["x"]);
    second.block_on(async {
        let mut c = support::admin(&ctx, &router).await;
        eventually("both ends", async || {
            let log = log(&mut c).await;
            let mut ends: Vec<&str> = log.iter().map(|d| d["status"].as_str().unwrap()).collect();
            ends.sort();
            ends == ["delivered", "failed"]
        })
        .await;
    });
}
