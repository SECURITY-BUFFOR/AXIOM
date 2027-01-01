//! The audit log: what it says and how it is read; and the notifications of the bell.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test audit -- --include-ignored`.

mod common;

use std::collections::HashSet;

use axiom_core::{AppContext, notifications, tasks};
use axiom_db::sqlx;
use common::*;
use http::StatusCode;
use serde_json::{Value, json};

/// Details of the entries with this code about `subject`, the newest first.
async fn details(admin: &mut Client, event: &str, subject: &str) -> Vec<Value> {
    let path = format!("/api/v1/utils/auditlog/?type={event}&page_size=1000");
    let (s, log) = admin.get(&path).await;
    assert_eq!(s, StatusCode::OK, "{event}: {log}");
    let entries = log["results"].as_array().unwrap().iter();
    let about = entries.filter(|e| e["subject"]["id"] == subject);
    about.map(|e| e["data"].clone()).collect()
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn the_log_says_what_was_changed_about_an_account() {
    let Some(ctx) = context().await else { return };
    let mut admin = admin_mode(&ctx).await;
    let (name, password) = create_user(&ctx, false).await;
    let mut user = login(&ctx, &name, &password).await;
    let (_, me) = user.get("/api/v1/pentestusers/self/").await;
    let (id, before) = (text(&me["id"]), &me["email"]);
    let account = format!("/api/v1/pentestusers/{id}/");
    let new = format!("{name}@example.net");
    let change = json!({"email": new, "can_login_local": true});
    let (s, answer) = admin.patch(&account, change).await;
    assert_eq!(s, StatusCode::OK, "{answer}");
    let email = json!({"changed": ["email"], "old": {"email": before}, "new": {"email": new}});
    assert_eq!(details(&mut admin, "user.updated", &id).await, [email]);

    let change = json!({"first_name": "Ada"});
    let own = "/api/v1/pentestusers/self/";
    assert_eq!(user.patch(own, change).await.0, StatusCode::OK);
    let entry = &details(&mut admin, "user.updated", &id).await[0];
    assert_eq!(entry["new"], json!({"first_name": "Ada"}), "{entry}");

    let change = json!({"is_designer": true});
    assert_eq!(admin.patch(&account, change).await.0, StatusCode::OK);
    let entry = &details(&mut admin, "user.roles.changed", &id).await[0];
    assert_eq!(entry["changed"], json!(["is_designer"]), "{entry}");
    assert_eq!(entry["old"], json!({"is_designer": false}), "{entry}");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn changes_of_keys_second_factors_and_notices_are_logged() {
    let Some(ctx) = context().await else { return };
    let mut admin = admin_mode(&ctx).await;
    let (name, password) = create_user(&ctx, false).await;
    let mut user = confirmed(&ctx, &name, &password).await;
    let (_, me) = user.get("/api/v1/pentestusers/self/").await;
    let id = text(&me["id"]);
    let key = axiom_db::public_keys::insert(
        &ctx.db.pool,
        id_of(&id),
        "Laptop",
        "-",
        &json!({"fingerprint": "AA11"}),
    )
    .await
    .unwrap();
    let key = format!("/api/v1/pentestusers/self/publickeys/{}/", key.id);
    let (s, answer) = user.patch(&key, json!({"enabled": false})).await;
    assert_eq!(s, StatusCode::OK, "{answer}");
    let entries = details(&mut admin, "account.public_key.updated", &id).await;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["new"], json!({"enabled": false}));
    assert_eq!(entries[0]["public_key"]["fingerprint"], "AA11");

    let app = add_app(&ctx, &id, "Phone").await;
    let app = format!("/api/v1/pentestusers/self/mfa/{app}/");
    let (s, answer) = user.patch(&app, json!({"name": "Old phone"})).await;
    assert_eq!(s, StatusCode::OK, "{answer}");
    let entries = details(&mut admin, "account.mfa.updated", &id).await;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["old"], json!({"name": "Phone"}));

    let notices = "/api/v1/utils/notifications/custom/";
    let notice = json!({"title": "Maintenance", "text": "Tonight"});
    let (s, notice) = admin.post(notices, notice).await;
    assert_eq!(s, StatusCode::CREATED, "{notice}");
    let id = text(&notice["id"]);
    let path = format!("{notices}{id}/");
    let change = json!({"text": "Tomorrow"});
    assert_eq!(admin.patch(&path, change).await.0, StatusCode::OK);
    assert_eq!(admin.delete(&path).await.0, StatusCode::NO_CONTENT);
    for event in ["notice.created", "notice.updated", "notice.deleted"] {
        assert_eq!(details(&mut admin, event, &id).await.len(), 1, "{event}");
    }
}

/// An authenticator app, without the steps of registering one.
async fn add_app(ctx: &AppContext, user: &str, name: &str) -> uuid::Uuid {
    let sealed = ctx
        .cipher
        .enc_json(&json!({"secret": "JBSWY3DPEHPK3PXP", "last_step": 0}))
        .unwrap();
    axiom_db::mfa::insert(&ctx.db.pool, id_of(user), "totp", name, true, &sealed)
        .await
        .unwrap()
        .id
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn all_second_factors_are_removed_at_once() {
    let Some(ctx) = context().await else { return };
    let mut admin = admin_mode(&ctx).await;
    let (name, password) = create_user(&ctx, false).await;
    let mut user = login(&ctx, &name, &password).await;
    let (_, me) = user.get("/api/v1/pentestusers/self/").await;
    let id = text(&me["id"]);
    add_app(&ctx, &id, "Phone").await;
    let sealed = ctx.cipher.enc_json(&json!({"digests": ["x"]})).unwrap();
    axiom_db::mfa::insert(&ctx.db.pool, id_of(&id), "backup", "Codes", false, &sealed)
        .await
        .unwrap();
    let factors = format!("/api/v1/pentestusers/{id}/mfa/");
    assert_eq!(
        user.delete(&factors).await.0,
        StatusCode::FORBIDDEN,
        "without a confirmed identity"
    );
    assert_eq!(admin.delete(&factors).await.0, StatusCode::NO_CONTENT);
    assert_eq!(admin.get(&factors).await.1, json!([]));
    let entries = details(&mut admin, "account.mfa.removed", &id).await;
    assert_eq!(entries.len(), 2, "{entries:?}");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn the_next_page_repeats_nothing() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut admin = admin_mode(&ctx).await;
    let mut more = async |n: usize| {
        for _ in 0..n {
            new_project(&mut admin, "Logged").await;
        }
        // Entries of the same moment have an order, too.
        sqlx::query("UPDATE audit_log SET created = date_trunc('minute', created)")
            .execute(&ctx.db.pool)
            .await
            .unwrap();
    };
    more(7).await;
    let mut reader = admin_mode(&ctx).await;
    let mut seen = HashSet::new();
    let mut next = Some("/api/v1/utils/auditlog/?type=project.created&page_size=3".to_string());
    let mut pages = 0;
    while let Some(path) = next {
        let (s, page) = reader.get(&path).await;
        assert_eq!(s, StatusCode::OK, "{page}");
        for entry in page["results"].as_array().unwrap() {
            assert!(seen.insert(text(&entry["id"])), "twice: {entry}");
        }
        pages += 1;
        next = page["next"]
            .as_str()
            .map(|url| url[url.find("/api/").unwrap()..].to_string());
        if pages == 1 {
            sqlx::query(
                "INSERT INTO audit_log (event, details, created) \
                 SELECT event, details, now() + interval '1 hour' FROM audit_log \
                 WHERE event = 'project.created' LIMIT 2",
            )
            .execute(&ctx.db.pool)
            .await
            .unwrap();
        }
    }
    assert_eq!((seen.len(), pages), (7, 3));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn the_bell_shows_the_newest_hundred() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let (name, password) = create_user(&ctx, false).await;
    let mut user = login(&ctx, &name, &password).await;
    let (_, me) = user.get("/api/v1/pentestusers/self/").await;
    let id = id_of(&text(&me["id"]));
    let gone = uuid::Uuid::new_v4();
    for n in 0..120 {
        let message = notifications::Message {
            title: format!("Number {n}"),
            text: String::new(),
            link_url: None,
        };
        // Somebody whose account is deleted meanwhile does not keep it from the others.
        notifications::notify(&ctx, &[gone, id], "assigned", None, None, &message).await;
    }
    let bell = "/api/v1/pentestusers/self/notifications/";
    let (_, list) = user.get(bell).await;
    let titles = list.as_array().unwrap();
    assert_eq!(titles.len(), 100);
    assert_eq!(titles[0]["content"]["title"], "Number 119");

    for (read, days, upto) in [(false, 400, 10), (false, 300, 20), (true, 100, 30)] {
        sqlx::query(
            "UPDATE notifications SET read = $1, created = now() - $2 * interval '1 day' \
             WHERE id IN (SELECT id FROM notifications WHERE created > now() - interval '1 day' \
                          ORDER BY created LIMIT $3)",
        )
        .bind(read)
        .bind(days)
        .bind(upto)
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    }
    tasks::run_task(&ctx, "cleanup_notifications")
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM notifications")
        .fetch_one(&ctx.db.pool)
        .await
        .unwrap();
    assert_eq!(
        left, 80,
        "without those read long ago and those of last year"
    );
}
