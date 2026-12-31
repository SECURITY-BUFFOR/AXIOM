//! Under which name people reach the server, and what browsers keep of it.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test hosts -- --include-ignored`.

mod common;

use common::*;
use http::{Method, StatusCode, header};

const LOGOUT: &str = "/api/v1/auth/logout";

/// Sends a form as a browser does. Only the check of its origin can refuse it.
async fn form(client: &mut Client, to: &str, extra: &[(&str, &str)]) -> StatusCode {
    let token = client.cookies["csrftoken"].clone();
    let mut all = vec![
        ("content-type", "multipart/form-data; boundary=x"),
        ("x-csrftoken", token.as_str()),
    ];
    all.extend(extra);
    client.call(Method::POST, to, None, &all).await.0
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn forms_arrive_through_a_proxy_that_says_the_name() {
    let Some(ctx) = own_context(|s| {
        s.use_x_forwarded_host = true;
        s.allowed_hosts = vec!["*".into()];
    })
    .await
    else {
        return;
    };
    let mut client = Client::new(ctx);
    client.get("/api/public/utils/settings").await;
    let mut headers = vec![
        ("host", "axiom:8000"),
        ("x-forwarded-host", "axiom.example.com"),
        ("origin", "https://axiom.example.com"),
    ];
    assert_eq!(
        form(&mut client, LOGOUT, &headers).await,
        StatusCode::NO_CONTENT
    );
    headers[2].1 = "https://axiom:8000";
    let refused = form(&mut client, LOGOUT, &headers).await;
    assert_eq!(refused, StatusCode::FORBIDDEN);

    // Without the setting, anybody could have written it.
    let Some(ctx) = own_context(|s| s.allowed_hosts = vec!["*".into()]).await else {
        return;
    };
    let mut client = Client::new(ctx);
    client.get("/api/public/utils/settings").await;
    let refused = form(&mut client, LOGOUT, &headers[..2]).await;
    assert_eq!(refused, StatusCode::NO_CONTENT, "no origin");
    headers[2].1 = "https://axiom.example.com";
    let refused = form(&mut client, LOGOUT, &headers).await;
    assert_eq!(refused, StatusCode::FORBIDDEN);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn browsers_keep_files_that_did_not_change() {
    let name = format!("axiom-web-{}", axiom_crypto::hash::random_hex(4));
    let folder = std::env::temp_dir().join(name);
    std::fs::create_dir_all(folder.join("static/assets")).unwrap();
    for file in ["static/logo.svg", "static/assets/index-1a2b.js"] {
        std::fs::write(folder.join(file), "x").unwrap();
    }
    let Some(ctx) = own_context(|s| {
        s.frontend_dir = folder.clone();
        s.debug = false;
    })
    .await
    else {
        return;
    };
    let mut client = Client::new(ctx);
    for (path, kept) in [
        ("/static/logo.svg", "public, max-age=60"),
        (
            "/static/assets/index-1a2b.js",
            "public, max-age=604800, immutable",
        ),
    ] {
        let (status, _, headers) = client.call(Method::GET, path, None, &[]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CACHE_CONTROL], kept);
        let since = headers[header::LAST_MODIFIED].to_str().unwrap();
        let again = [("if-modified-since", since)];
        let (status, _, headers) = client.call(Method::GET, path, None, &again).await;
        assert_eq!(status, StatusCode::NOT_MODIFIED);
        assert_eq!(headers[header::CACHE_CONTROL], kept, "{path}");
    }
    std::fs::remove_dir_all(folder).unwrap();
}

/// AXIOM also opens under an address in brackets, whose colons are no port.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn an_ipv6_address_can_be_allowed() {
    let allow = |s: &mut axiom_config::Settings| s.allowed_hosts = vec!["[::1]".into()];
    let Some(ctx) = own_context(allow).await else {
        return;
    };
    let mut client = Client::new(ctx);
    client.get("/api/public/utils/settings").await;
    for (origin, expected) in [
        ("http://[::1]:8000", StatusCode::NO_CONTENT),
        ("http://[::1]", StatusCode::NO_CONTENT),
        ("http://[::2]:8000", StatusCode::FORBIDDEN),
    ] {
        let status = form(&mut client, LOGOUT, &[("origin", origin)]).await;
        assert_eq!(status, expected, "{origin}");
    }
}
