//! Limits on password guessing: attempts per username are capped per client address and window,
//! a correct password resets that count, and guessing from one address does not lock the account
//! owner out from another.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test throttle -- --include-ignored`
//! (optionally with REDIS_URL to count in Redis).

mod common;

use std::sync::Arc;

use common::*;
use http::{Method, StatusCode};
use serde_json::json;

async fn attempt(
    ctx: &axiom_core::AppContext,
    from: &str,
    username: &str,
    password: &str,
) -> StatusCode {
    let mut c = Client::new(ctx.clone());
    c.call(
        Method::POST,
        "/api/v1/auth/login/",
        Some(json!({"username": username, "password": password})),
        &[("x-forwarded-for", &format!("198.51.100.250, {from}"))],
    )
    .await
    .0
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn password_guessing_is_limited() {
    let Some(mut ctx) = context().await else {
        return;
    };
    // Behind a reverse proxy that reports the client address.
    let mut settings = (*ctx.settings).clone();
    settings.use_x_forwarded_for = true;
    ctx.settings = Arc::new(settings);
    let (name, pw) = create_user(&ctx, false).await;
    let tag = axiom_crypto::hash::random_hex(2);
    let attacker = format!("203.0.113.{}", u8::from_str_radix(&tag[..2], 16).unwrap());
    let owner = "192.0.2.10";

    // A correct password clears earlier failures.
    for _ in 0..9 {
        assert_eq!(
            attempt(&ctx, &attacker, &name, "wrong").await,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(attempt(&ctx, &attacker, &name, &pw).await, StatusCode::OK);

    // Ten attempts in a row from one address: further ones from there are refused, even with the
    // right password and in other spellings of the username.
    for _ in 0..10 {
        assert_eq!(
            attempt(&ctx, &attacker, &name, "wrong").await,
            StatusCode::BAD_REQUEST
        );
    }
    for (user, password) in [
        (name.as_str(), "wrong"),
        (&name, &pw),
        (&name.to_uppercase(), &pw),
    ] {
        assert_eq!(
            attempt(&ctx, &attacker, user, password).await,
            StatusCode::TOO_MANY_REQUESTS
        );
    }
    // The owner, elsewhere, still logs in.
    assert_eq!(attempt(&ctx, owner, &name, &pw).await, StatusCode::OK);

    // Unknown usernames are limited the same way (no hint that the account does not exist).
    let ghost = format!("ghost-{tag}");
    for _ in 0..10 {
        assert_eq!(
            attempt(&ctx, &attacker, &ghost, "x").await,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        attempt(&ctx, &attacker, &ghost, "x").await,
        StatusCode::TOO_MANY_REQUESTS
    );

    // Guessing spread over many addresses stops at the per-account limit (100 per window):
    // each address contributes at most 10 attempts.
    let (spread, spw) = create_user(&ctx, false).await;
    for a in 0..10 {
        for _ in 0..10 {
            assert_eq!(
                attempt(&ctx, &format!("198.18.{a}.1"), &spread, "wrong").await,
                StatusCode::BAD_REQUEST
            );
        }
    }
    assert_eq!(
        attempt(&ctx, "198.18.99.1", &spread, &spw).await,
        StatusCode::TOO_MANY_REQUESTS
    );

    // Other accounts are unaffected.
    let (other, opw) = create_user(&ctx, false).await;
    assert_eq!(attempt(&ctx, &attacker, &other, &opw).await, StatusCode::OK);
}

/// A server behind a reverse proxy that reports the client address.
async fn behind_a_proxy() -> Option<axiom_core::AppContext> {
    own_context(|s| s.use_x_forwarded_for = true).await
}

/// Whoever has one IPv6 connection can take another address for every try.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_whole_ipv6_network_counts_as_one_client() {
    let Some(ctx) = behind_a_proxy().await else {
        return;
    };
    let (name, password) = create_user(&ctx, false).await;
    for n in 1..=10 {
        let from = format!("2001:db8:77:1::{n}");
        let status = attempt(&ctx, &from, &name, "wrong").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    let same = attempt(&ctx, "2001:db8:77:1:ab::1", &name, &password).await;
    assert_eq!(same, StatusCode::TOO_MANY_REQUESTS);
    let other = attempt(&ctx, "2001:db8:77:2::1", &name, &password).await;
    assert_eq!(other, StatusCode::OK);

    // The same IPv4 address in two spellings.
    for n in 0..10 {
        let from = ["192.0.2.177", "::ffff:192.0.2.177"][n % 2];
        let status = attempt(&ctx, from, &name, "wrong").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    let same = attempt(&ctx, "192.0.2.177", &name, &password).await;
    assert_eq!(same, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn proxies_can_add_the_port_of_the_client() {
    let Some(ctx) = behind_a_proxy().await else {
        return;
    };
    let (name, password) = create_user(&ctx, false).await;
    for (one, other) in [
        ("203.0.113.177", "203.0.113.178"),
        ("[2001:db8:78:1::1]", "[2001:db8:78:2::1]"),
    ] {
        for port in 50_000..50_010 {
            let status = attempt(&ctx, &format!("{one}:{port}"), &name, "wrong").await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{one}");
        }
        let same = attempt(&ctx, one, &name, &password).await;
        assert_eq!(same, StatusCode::TOO_MANY_REQUESTS, "{one}");
        // Not everybody behind the proxy is meant.
        let other = attempt(&ctx, &format!("{other}:443"), &name, &password).await;
        assert_eq!(other, StatusCode::OK, "{one}");
    }
}

/// Every try takes a while and a lot of memory, whatever the name is.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn one_client_cannot_try_out_any_number_of_names() {
    let Some(ctx) = behind_a_proxy().await else {
        return;
    };
    let (name, password) = create_user(&ctx, false).await;
    let from = "198.51.100.77";
    // Right passwords do not count: a whole company can have one address.
    for _ in 0..5 {
        assert_eq!(attempt(&ctx, from, &name, &password).await, StatusCode::OK);
    }
    let names: Vec<String> = (0..200).map(|n| format!("nobody-{n}")).collect();
    for some in names.chunks(20) {
        let tries = some.iter().map(|name| attempt(&ctx, from, name, "x"));
        for status in futures_util::future::join_all(tries).await {
            assert_eq!(status, StatusCode::BAD_REQUEST);
        }
    }
    let more = attempt(&ctx, from, "nobody-else", "x").await;
    assert_eq!(more, StatusCode::TOO_MANY_REQUESTS);
    let other = attempt(&ctx, "198.51.100.78", &name, &password).await;
    assert_eq!(other, StatusCode::OK);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn one_client_cannot_ask_for_any_number_of_new_passwords() {
    let Some(ctx) = behind_a_proxy().await else {
        return;
    };
    ctx.config
        .set_db_values([("FORGOT_PASSWORD_ENABLED", json!(true))]);
    let ask = async |from: &str, n: usize| {
        let body = json!({"email": format!("nobody-{n}@example.com")});
        let header = [("x-forwarded-for", from)];
        let mut client = Client::new(ctx.clone());
        let url = "/api/v1/auth/forgot-password";
        let answer = client.call(Method::POST, url, Some(body), &header);
        answer.await.0
    };
    for n in 0..20 {
        assert_eq!(ask("198.51.100.87", n).await, StatusCode::OK);
    }
    let more = ask("198.51.100.87", 20).await;
    assert_eq!(more, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(ask("198.51.100.88", 21).await, StatusCode::OK);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn right_passwords_do_not_use_up_the_attempts_of_an_account() {
    let Some(ctx) = behind_a_proxy().await else {
        return;
    };
    let (name, pw) = create_user(&ctx, false).await;
    // One attempt less than an account has in a quarter of an hour.
    for address in 0..11 {
        for _ in 0..9 {
            let from = format!("192.0.2.{address}");
            let answer = attempt(&ctx, &from, &name, "wrong").await;
            assert_eq!(answer, StatusCode::BAD_REQUEST);
        }
    }
    for _ in 0..3 {
        let answer = attempt(&ctx, "192.0.2.99", &name, &pw).await;
        assert_eq!(answer, StatusCode::OK);
    }
}
