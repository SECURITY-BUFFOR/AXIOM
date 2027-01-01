//! WebAssembly plugins that are slow, broken or curious do not harm the rest of AXIOM.
//!
//! Needs DATABASE_URL: `DATABASE_URL=… cargo test -p axiom-plugins --test wasm -- --include-ignored`

#![allow(clippy::result_large_err)]

#[path = "../../axiom-http/tests/common/mod.rs"]
mod common;
mod support;

use std::time::{Duration, Instant};

use axiom_core::AppContext;
use common::*;
use http::StatusCode;

const ID: &str = "0c5b7a0e-55b2-4a35-9b0b-3d0c39c0a002";

/// Starts AXIOM with a plugin in WebAssembly text, and more lines for its manifest.
async fn plugin(module: &str, more: &str) -> Option<(AppContext, axum::Router)> {
    let mut ctx = own_context(|_| {}).await?;
    let manifest = format!(
        "id = \"{ID}\"\nname = \"small\"\nversion = \"1.0.0\"\n[backend]\nkind = \"wasm\"\nmodule = \"plugin.wasm\"\n{more}"
    );
    let files = [("plugin.toml", manifest.as_str()), ("plugin.wasm", module)];
    support::external(&mut ctx, &files);
    let (router, registry) = support::app(&ctx, &["small"], &[]).await;
    let error = registry.get("small").unwrap().error.clone();
    assert_eq!(error, None);
    Some((ctx, router))
}

/// Each call takes some tenths of a second.
const SLOW: &str = r#"(module (func (export "handle_http") (result i32) (local $n i64)
    (local.set $n (i64.const 300000000))
    (loop $again
      (local.set $n (i64.sub (local.get $n) (i64.const 1)))
      (br_if $again (i64.ne (local.get $n) (i64.const 0))))
    (i32.const 0)))"#;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs DATABASE_URL"]
async fn a_slow_plugin_leaves_threads_for_others() {
    let Some((ctx, router)) = plugin(SLOW, "").await else {
        return;
    };
    let c = support::admin(&ctx, &router).await;
    let mut calls = tokio::task::JoinSet::new();
    for _ in 0..600 {
        let mut c = support::second(&c);
        calls.spawn(async move { c.get(&format!("/api/plugins/{ID}/api/x")).await.0 });
    }
    let mut next = async || calls.join_next().await.unwrap().unwrap();
    let mut refused = false;
    loop {
        match next().await {
            StatusCode::OK => break,
            status => refused |= status == StatusCode::SERVICE_UNAVAILABLE,
        }
    }
    let start = Instant::now();
    tokio::task::spawn_blocking(|| ()).await.unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "waited for the plugin"
    );
    // Not all of them may wait. The ones that may not are told at once, often before the first answer.
    while !refused {
        refused = next().await == StatusCode::SERVICE_UNAVAILABLE;
    }
    calls.abort_all();
}

/// Marks its memory and runs into an error; the next call sees whether the mark is still there.
const BROKEN: &str = r#"(module (memory 1) (func (export "handle_http") (result i32)
    (if (i32.load (i32.const 0)) (then (loop $forever (br $forever))))
    (i32.store (i32.const 0) (i32.const 1))
    unreachable))"#;

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_failed_call_leaves_nothing_behind() {
    let Some((ctx, router)) = plugin(BROKEN, "timeout_ms = 3000\n").await else {
        return;
    };
    let mut c = support::admin(&ctx, &router).await;
    for _ in 0..3 {
        let start = Instant::now();
        let (s, _) = c.get(&format!("/api/plugins/{ID}/api/x")).await;
        assert_eq!(s, StatusCode::BAD_GATEWAY);
        assert!(start.elapsed() < Duration::from_secs(2), "hangs");
    }
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_plugin_that_names_a_core_setting_does_not_start() {
    let Some(mut ctx) = own_context(|_| {}).await else {
        return;
    };
    let id = ctx.config.definition_json();
    let id = id["core"].as_array().unwrap()[0]["id"].as_str().unwrap();
    let manifest = format!(
        "id = \"{ID}\"\nname = \"small\"\nversion = \"1.0.0\"\n[backend]\nkind = \"wasm\"\nmodule = \"plugin.wasm\"\n[[configuration]]\nid = \"{id}\"\ntype = \"string\"\n"
    );
    let files = [("plugin.toml", manifest.as_str()), ("plugin.wasm", SLOW)];
    support::external(&mut ctx, &files);
    let (router, registry) = support::app(&ctx, &["small"], &[]).await;
    let plugin = registry.get("small").unwrap();
    assert!(!plugin.enabled);
    assert!(
        plugin.error.as_deref().unwrap().contains(id),
        "{:?}",
        plugin.error
    );
    let mut c = support::admin(&ctx, &router).await;
    let (s, body) = c.get(&format!("/api/plugins/{ID}/api/x")).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{body}");
    let (_, list) = c.get("/api/v1/utils/plugins/").await;
    assert!(list.to_string().contains("already used"), "{list}");
}
