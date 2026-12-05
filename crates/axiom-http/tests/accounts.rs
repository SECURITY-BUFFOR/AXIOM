//! Account flows not covered by the other suites: forced password
//! change at sign-in, migrated pbkdf2 hashes, user administration limits, guest visibility,
//! pagination links, sessions ended by a password change, admin-only endpoints and the API
//! error envelope.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test accounts -- --include-ignored`.

mod common;

use base64::Engine;
use common::*;
use http::{Method, StatusCode};
use serde_json::{Value, json};

async fn admin(ctx: &axiom_core::AppContext) -> (Client, String, String) {
    let (name, pw) = create_user(ctx, true).await;
    let mut a = Client::new(ctx.clone());
    for _ in 0..2 {
        a.post(
            "/api/v1/auth/login/",
            json!({"username": &name, "password": &pw}),
        )
        .await;
    }
    assert_eq!(
        a.post("/api/v1/pentestusers/self/admin/enable/", json!({}))
            .await
            .0,
        StatusCode::OK
    );
    (a, name, pw)
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn forced_password_change_and_migrated_hashes() {
    let Some(ctx) = context().await else { return };
    let (mut a, _, _) = admin(&ctx).await;
    let name = format!("newbie-{}", axiom_crypto::hash::random_hex(4));
    let (s, created) = a
        .post(
            "/api/v1/pentestusers/",
            json!({"username": &name, "password": "First-Pass-123!", "must_change_password": true}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{created}");

    let mut c = Client::new(ctx.clone());
    let (s, body) = c
        .post(
            "/api/v1/auth/login/",
            json!({"username": &name, "password": "First-Pass-123!"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body["status"], "password-change-required");
    assert_eq!(
        c.get("/api/v1/pentestusers/self/").await.0,
        StatusCode::UNAUTHORIZED
    );
    let (s, _) = c
        .post(
            "/api/v1/auth/login/change-password/",
            json!({"password": "First-Pass-123!"}),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "same password refused");
    let (s, _) = c
        .post(
            "/api/v1/auth/login/change-password/",
            json!({"password": "short"}),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, body) = c
        .post(
            "/api/v1/auth/login/change-password/",
            json!({"password": "Second-Pass-456!"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "success");
    let (_, me) = c.get("/api/v1/pentestusers/self/").await;
    assert_eq!(me["must_change_password"], false);

    // A pbkdf2_sha256 hash (account migrated from elsewhere) signs in and is replaced.
    let mut dk = [0u8; 32];
    pbkdf2_sha256(b"Legacy-Pass-789!", b"oldsalt", 1200, &mut dk);
    let legacy = format!(
        "pbkdf2_sha256$1200$oldsalt${}",
        base64::engine::general_purpose::STANDARD.encode(dk)
    );
    axiom_db::sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2::uuid")
        .bind(&legacy)
        .bind(created["id"].as_str().unwrap())
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    let mut l = Client::new(ctx.clone());
    let (s, body) = l
        .post(
            "/api/v1/auth/login/",
            json!({"username": name.to_uppercase(), "password": "Legacy-Pass-789!"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    let stored: String =
        axiom_db::sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1::uuid")
            .bind(created["id"].as_str().unwrap())
            .fetch_one(&ctx.db.pool)
            .await
            .unwrap();
    assert!(stored.starts_with("argon2$argon2id$"), "{stored}");
}

/// PBKDF2-HMAC-SHA256 written out for the test (RFC 8018), independent of the server code.
fn pbkdf2_sha256(password: &[u8], salt: &[u8], rounds: u32, out: &mut [u8; 32]) {
    use hmac::{Hmac, Mac};
    let mac = |data: &[&[u8]]| {
        let mut m = Hmac::<sha2::Sha256>::new_from_slice(password).unwrap();
        for d in data {
            m.update(d);
        }
        m.finalize().into_bytes()
    };
    let mut u = mac(&[salt, &1u32.to_be_bytes()]);
    let mut t = u;
    for _ in 1..rounds {
        u = mac(&[&u]);
        for (a, b) in t.iter_mut().zip(u.iter()) {
            *a ^= b;
        }
    }
    out.copy_from_slice(&t);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn administration_limits_and_visibility() {
    let Some(ctx) = context().await else { return };
    let (mut a, admin_name, _) = admin(&ctx).await;
    let tag = axiom_crypto::hash::random_hex(4);
    let mk = |n: &str, extra: Value| {
        let mut v = json!({"username": format!("{n}-{tag}"), "password": "Some-Pass-2026!", "first_name": n});
        if let (Value::Object(m), Value::Object(e)) = (&mut v, extra) {
            m.extend(e);
        }
        v
    };
    let (_, manager) = a
        .post(
            "/api/v1/pentestusers/",
            mk("manager", json!({"is_user_manager": true})),
        )
        .await;
    let (_, guest) = a
        .post(
            "/api/v1/pentestusers/",
            mk("guest", json!({"is_guest": true})),
        )
        .await;
    let (_, plain) = a
        .post("/api/v1/pentestusers/", mk("plain", json!({})))
        .await;
    let (_, me) = a.get("/api/v1/pentestusers/self/").await;
    assert!(manager["is_user_manager"] == true && guest["is_guest"] == true);

    // User managers administer accounts but not superusers, and cannot make superusers.
    let mut m = login(
        &ctx,
        manager["username"].as_str().unwrap(),
        "Some-Pass-2026!",
    )
    .await;
    let (s, body) = m
        .patch(
            &format!("/api/v1/pentestusers/{}/", plain["id"].as_str().unwrap()),
            json!({"is_designer": true, "last_name": "Plain"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    assert_eq!(body["name"], "plain Plain");
    let (s, _) = m
        .patch(
            &format!("/api/v1/pentestusers/{}/", plain["id"].as_str().unwrap()),
            json!({"is_superuser": true}),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = m
        .patch(
            &format!("/api/v1/pentestusers/{}/", me["id"].as_str().unwrap()),
            json!({"first_name": "X"}),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "managers cannot edit superusers");
    let (s, body) = m
        .post(
            "/api/v1/pentestusers/",
            json!({"username": format!("x-{tag}"), "is_superuser": true}),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{body}");
    let (s, body) = m
        .post(
            "/api/v1/pentestusers/",
            json!({"username": format!("plain-{tag}")}),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "duplicate username: {body}");
    assert!(body["username"].is_array());

    // Users cannot change their own roles; personal fields are fine.
    let mut p = login(&ctx, plain["username"].as_str().unwrap(), "Some-Pass-2026!").await;
    let (s, body) = p
        .patch(
            "/api/v1/pentestusers/self/",
            json!({"is_superuser": true, "is_user_manager": true, "phone": "+1 555"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    assert_eq!(body["is_superuser"], false);
    assert_eq!(body["is_user_manager"], false);
    assert_eq!(body["phone"], "+1 555");
    assert_eq!(
        p.post("/api/v1/pentestusers/self/admin/enable/", json!({}))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        p.get("/api/v1/utils/configuration/").await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        p.get("/api/v1/utils/auditlog/").await.0,
        StatusCode::FORBIDDEN
    );
    // Regular users see other users in short form.
    let (_, list) = p
        .get(&format!("/api/v1/pentestusers/?search={admin_name}"))
        .await;
    assert_eq!(list["results"][0]["username"], admin_name.as_str());
    assert!(list["results"][0].get("email").is_none());

    // Guests only see themselves (and people they share projects with) unless allowed.
    let mut g = login(&ctx, guest["username"].as_str().unwrap(), "Some-Pass-2026!").await;
    let (_, list) = g.get("/api/v1/pentestusers/").await;
    let names: Vec<&str> = list["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["username"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec![guest["username"].as_str().unwrap()]);
    assert_eq!(
        g.get(&format!(
            "/api/v1/pentestusers/{}/",
            plain["id"].as_str().unwrap()
        ))
        .await
        .0,
        StatusCode::NOT_FOUND
    );

    // Pagination envelope with absolute links that keep the other parameters.
    let (_, page1) = a
        .get(&format!(
            "/api/v1/pentestusers/?search={tag}&page_size=2&ordering=username"
        ))
        .await;
    assert_eq!(page1["results"].as_array().unwrap().len(), 2);
    assert!(page1["previous"].is_null());
    let next = page1["next"].as_str().unwrap();
    assert!(
        next.starts_with("http://") && next.contains("page_size=2") && next.contains("cursor="),
        "{next}"
    );
    let path = next.split_once("://").unwrap().1;
    let path = &path[path.find('/').unwrap()..];
    let (_, page2) = a.get(path).await;
    assert_eq!(page2["results"].as_array().unwrap().len(), 1);
    assert!(page2["next"].is_null() && page2["previous"].is_string());

    // Deleting: not oneself; others yes. Audit log records it.
    assert_eq!(
        a.delete(&format!(
            "/api/v1/pentestusers/{}/",
            me["id"].as_str().unwrap()
        ))
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        m.delete(&format!(
            "/api/v1/pentestusers/{}/",
            guest["id"].as_str().unwrap()
        ))
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let (s, log) = a.get("/api/v1/utils/auditlog/?type=user.deleted").await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        log["results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["actor"]["id"] == manager["id"])
    );
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn sessions_tokens_and_conventions() {
    let Some(ctx) = context().await else { return };
    let (name, pw) = create_user(&ctx, false).await;
    let mut first = login(&ctx, &name, &pw).await;
    let mut second = login(&ctx, &name, &pw).await;
    // Sensitive operations need a fresh confirmation, also for the password change.
    assert_eq!(
        second
            .post(
                "/api/v1/pentestusers/self/change-password/",
                json!({"password": "Brand-New-Pass-1!"})
            )
            .await
            .1["code"],
        "reauth-required"
    );
    second
        .post(
            "/api/v1/auth/login/",
            json!({"username": &name, "password": &pw}),
        )
        .await;
    let (s, body) = second
        .post(
            "/api/v1/pentestusers/self/change-password/",
            json!({"password": "Brand-New-Pass-1!"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    // The other session ends, this one stays.
    assert_eq!(
        first.get("/api/v1/pentestusers/self/").await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        second.get("/api/v1/pentestusers/self/").await.0,
        StatusCode::OK
    );

    // Tokens: expiry in the past refused, listing hides secrets, revoked tokens stop working.
    let (s, _) = second
        .post(
            "/api/v1/pentestusers/self/apitokens/",
            json!({"name": "old", "expire_date": "2000-01-01"}),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, tok) = second
        .post(
            "/api/v1/pentestusers/self/apitokens/",
            json!({"name": "ci", "expire_date": "2999-12-31"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{tok}");
    let (_, list) = second.get("/api/v1/pentestusers/self/apitokens/").await;
    assert!(list[0].get("token").is_none());
    let mut t = Client::new(ctx.clone());
    t.bearer = Some(tok["token"].as_str().unwrap().into());
    assert_eq!(t.get("/api/v1/pentestusers/self/").await.0, StatusCode::OK);
    assert_eq!(
        t.post("/api/v1/pentestusers/self/admin/enable/", json!({}))
            .await
            .1["code"],
        "permission_denied_with_apitoken_auth"
    );
    assert_eq!(
        second
            .delete(&format!(
                "/api/v1/pentestusers/self/apitokens/{}/",
                tok["id"].as_str().unwrap()
            ))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        t.get("/api/v1/pentestusers/self/").await.0,
        StatusCode::UNAUTHORIZED
    );

    // Notifications are listed and marked as read by their owner.
    let (_, me) = second.get("/api/v1/pentestusers/self/").await;
    let uid: uuid::Uuid = me["id"].as_str().unwrap().parse().unwrap();
    axiom_core::notifications::notify(
        &ctx,
        &[uid],
        "test",
        None,
        None,
        &axiom_core::notifications::Message {
            title: "Hello".into(),
            text: "World".into(),
            link_url: None,
        },
    )
    .await
    .unwrap();
    let (_, n) = second
        .get("/api/v1/pentestusers/self/notifications/?read=false")
        .await;
    assert_eq!(n[0]["content"]["title"], "Hello");
    let (s, n1) = second
        .patch(
            &format!(
                "/api/v1/pentestusers/self/notifications/{}/",
                n[0]["id"].as_str().unwrap()
            ),
            json!({"read": true}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(n1["read"], true);
    let (_, n) = second
        .get("/api/v1/pentestusers/self/notifications/?read=false")
        .await;
    assert_eq!(n.as_array().unwrap().len(), 0);

    // Conventions: trailing slash optional, JSON 404 and 405, settings without licence.
    assert_eq!(
        second.get("/api/v1/pentestusers/self").await.0,
        StatusCode::OK
    );
    let (s, body) = second.get("/api/v1/does-not-exist/").await;
    assert_eq!(
        (s, body["code"].clone()),
        (StatusCode::NOT_FOUND, json!("not_found"))
    );
    let (s, body, _) = second
        .call(Method::DELETE, "/api/v1/auth/login/", None, &[])
        .await;
    assert_eq!(
        (s, body["code"].clone()),
        (StatusCode::METHOD_NOT_ALLOWED, json!("method_not_allowed"))
    );
    let (_, settings) = second.get("/api/public/utils/settings/").await;
    assert!(settings.get("license").is_none());
    assert!(
        settings["statuses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "finished")
    );
    assert_eq!(
        second.get("/api/v1/utils/license/").await.0,
        StatusCode::NOT_FOUND
    );
    let (s, _) = Client::new(ctx.clone())
        .get("/api/public/utils/openapi/")
        .await;
    assert_eq!(s, StatusCode::OK);
}
