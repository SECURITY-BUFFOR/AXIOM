//! What a sidecar receives, checked by a server that records raw requests: users cannot reach
//! the event endpoint or another path than the signed one, and the signature covers the whole
//! request.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-plugins --test sidecar -- --include-ignored`.

#![allow(clippy::result_large_err)]

#[path = "../../axiom-http/tests/common/mod.rs"]
mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axiom_core::AppContext;
use common::*;
use hmac::{Hmac, Mac};
use http::{HeaderMap, Method, StatusCode};
use serde_json::json;
use sha2::{Digest, Sha256};

const ID: &str = "0b9f4a58-5f0f-4a77-9d62-6f3a3f0b7c21";

#[derive(Clone, Debug)]
struct Received {
    method: String,
    /// Path and query as they were on the wire.
    path: String,
    query: String,
    headers: HeaderMap,
    body: Vec<u8>,
}

type Log = Arc<Mutex<Vec<Received>>>;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The check a sidecar has to make, written from the documentation.
fn signature_v2(secret: &str, r: &Received) -> String {
    let h = |k: &str| {
        r.headers
            .get(k)
            .map(|v| v.to_str().unwrap().to_string())
            .unwrap_or_default()
    };
    let message = [
        "v2",
        &h("x-axiom-timestamp"),
        &h("x-axiom-request-id"),
        &r.method,
        &urlencoding::decode(&r.path).unwrap(),
        &r.query,
        &hex(&Sha256::digest(&r.body)),
        &h("x-axiom-user"),
    ]
    .join("\n");
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(message.as_bytes());
    hex(&mac.finalize().into_bytes())
}

fn header(r: &Received, name: &str) -> String {
    r.headers
        .get(name)
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default()
}

async fn recorder(log: Log) -> String {
    let app = axum::Router::new().fallback(move |req: axum::extract::Request| {
        let log = log.clone();
        async move {
            let (parts, body) = req.into_parts();
            let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
            log.lock().unwrap().push(Received {
                method: parts.method.to_string(),
                path: parts.uri.path().to_string(),
                query: parts.uri.query().unwrap_or("").to_string(),
                headers: parts.headers,
                body: body.to_vec(),
            });
            axum::Json(json!({}))
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

/// Router with one sidecar plugin, a signed-in user, the plugin's secret and what it received. The
/// secret can be one that the plugin brings.
async fn setup(ctx: &mut AppContext, own: Option<&str>) -> (Client, String, Log) {
    let log = Log::default();
    let base = recorder(log.clone()).await;
    let dir = std::env::temp_dir().join(format!(
        "axiom-sidecar-test-{}",
        axiom_crypto::hash::random_hex(4)
    ));
    std::fs::create_dir_all(dir.join("rec")).unwrap();
    let line = own.map(|s| format!("secret = \"{s}\"\n"));
    let line = line.unwrap_or_default();
    std::fs::write(
        dir.join("rec/plugin.toml"),
        format!("id = \"{ID}\"\nname = \"rec\"\nversion = \"1.0.0\"\n[backend]\nkind = \"sidecar\"\nurl = \"{base}\"\n{line}[hooks]\nevents = [\"project.created\"]\n"),
    )
    .unwrap();
    let mut settings = (*ctx.settings).clone();
    settings.plugin_dirs = vec![dir.clone()];
    ctx.settings = Arc::new(settings);
    let mut db = std::collections::HashMap::new();
    db.insert("ENABLED_PLUGINS".to_string(), json!(["rec"]));
    ctx.config.set_db_values(db);
    let (router, _) = axiom_plugins::app(ctx);
    std::fs::remove_dir_all(&dir).unwrap();
    let (name, pw) = create_user(ctx, true).await;
    let mut c = Client::with_router(router);
    // The second sign-in confirms the identity, which admin mode needs.
    for _ in 0..2 {
        let (s, body) = c
            .post(
                "/api/v1/auth/login/",
                json!({"username": name, "password": pw}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{body}");
    }
    let (s, body) = c
        .post("/api/v1/pentestusers/self/admin/enable/", json!({}))
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    let derived = axiom_plugins::sidecar::derived_secret(ctx, ID.parse().unwrap());
    let secret = own.map_or(derived, String::from);
    (c, secret, log)
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn users_reach_only_the_path_that_is_signed() {
    let Some(mut ctx) = context().await else {
        return;
    };
    let (mut c, secret, log) = setup(&mut ctx, None).await;
    let api = format!("/api/plugins/{ID}/api");

    // Events come from AXIOM only. Sidecars often ignore case and extra slashes in paths.
    for path in [
        "events",
        "events%2F",
        "/events",
        "%2Fevents",
        "Events",
        "%65vents",
    ] {
        let (s, body, _) = c
            .call(
                Method::POST,
                &format!("{api}/{path}"),
                Some(json!({"event": {"type": "project.deleted"}})),
                &[],
            )
            .await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{path}: {body}");
    }
    // Paths that HTTP clients and servers rewrite.
    for path in [
        "../admin",
        "..%2F..%2Fadmin",
        "a/%2e%2e/admin",
        "a/./b",
        "a%5C..%5Cadmin",
        "a%0Ab",
    ] {
        let (s, body) = c.get(&format!("{api}/{path}")).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{path}: {body}");
    }
    assert!(log.lock().unwrap().is_empty(), "{log:?}");

    // Everything else arrives as one path: reserved characters stay part of it.
    for (path, wire) in [
        ("reports", "/reports"),
        // AXIOM drops a trailing slash before routing.
        ("reports/", "/reports"),
        ("events/list", "/events/list"),
        ("x%3Fadmin=1%23y", "/x%3Fadmin=1%23y"),
        ("100%25/a%20b", "/100%25/a%20b"),
        ("caf%C3%A9", "/caf%C3%A9"),
    ] {
        let (s, body) = c.get(&format!("{api}/{path}")).await;
        assert_eq!(s, StatusCode::OK, "{path}: {body}");
        let r = log.lock().unwrap().pop().unwrap();
        assert_eq!((r.path.as_str(), r.query.as_str()), (wire, ""), "{path}");
        assert_eq!(
            header(&r, "x-axiom-signature-v2"),
            signature_v2(&secret, &r),
            "{path}"
        );
    }
    let (s, _) = c.get(&api).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(log.lock().unwrap().pop().unwrap().path, "/");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn the_signature_covers_query_and_body() {
    let Some(mut ctx) = context().await else {
        return;
    };
    let (mut c, secret, log) = setup(&mut ctx, Some(&"own-".repeat(8))).await;
    let (s, body) = c
        .post(
            &format!("/api/plugins/{ID}/api/items?b=2&a=%27x%20y%27&'q'"),
            json!({"amount": 1}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    let r = log.lock().unwrap().pop().unwrap();
    assert_eq!(r.body, br#"{"amount":1}"#);
    let sent = header(&r, "x-axiom-signature-v2");
    assert_eq!(sent, signature_v2(&secret, &r));
    for changed in [
        Received {
            query: "b=3".into(),
            ..r.clone()
        },
        Received {
            body: br#"{"amount":9}"#.to_vec(),
            ..r.clone()
        },
    ] {
        assert_ne!(sent, signature_v2(&secret, &changed));
    }

    // Sidecars written for the first signature keep working.
    assert_eq!(
        header(&r, "x-axiom-signature"),
        axiom_plugins::sidecar::sign(
            &secret,
            &header(&r, "x-axiom-timestamp"),
            &header(&r, "x-axiom-request-id"),
            "POST",
            "/items",
            &header(&r, "x-axiom-user"),
        )
    );

    // Events are signed the same way, without a user.
    let (_, design) = c
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "Sidecar", "scope": "global"}),
        )
        .await;
    let (s, project) = c
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "Sidecar", "project_type": design["id"]}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{project}");
    let mut event = None;
    for _ in 0..50 {
        event = log.lock().unwrap().pop();
        if event.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let r = event.expect("event delivered");
    assert_eq!((r.method.as_str(), r.path.as_str()), ("POST", "/events"));
    assert_eq!(header(&r, "x-axiom-user"), "");
    assert_eq!(header(&r, "content-type"), "application/json");
    assert_eq!(
        header(&r, "x-axiom-signature-v2"),
        signature_v2(&secret, &r)
    );
}
