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
