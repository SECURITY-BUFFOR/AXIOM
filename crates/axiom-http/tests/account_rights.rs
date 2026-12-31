//! Who may do what with an account stays true, whatever else happens at the same moment.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test account_rights -- --include-ignored`.

mod common;

use axiom_core::AppContext;
use axiom_core::identities;
use axiom_core::reset;
use axiom_core::users::{User, UserService};
use axiom_db::sqlx;
use common::*;
use http::{Method, StatusCode};
use serde_json::{Value, json};

const USERS: &str = "/api/v1/pentestusers";
const SELF: &str = "/api/v1/pentestusers/self";
const LOGIN: &str = "/api/v1/auth/login";

async fn user(ctx: &AppContext, name: &str) -> User {
    UserService::by_username(ctx, name).await.unwrap().unwrap()
}

async fn sql(ctx: &AppContext, sql: &str, id: uuid::Uuid) {
    sqlx::query(sql)
        .bind(id)
        .execute(&ctx.db.pool)
        .await
        .unwrap();
}

async fn sign_in(ctx: &AppContext, name: &str, password: &str) -> (Client, Value) {
    let mut client = Client::new(ctx.clone());
    let account = json!({"username": name, "password": password});
    let (_, said) = client.post(LOGIN, account).await;
    (client, said)
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_late_change_of_the_own_profile_brings_no_rights_back() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    admin_mode(&ctx).await;
    let (name, password) = create_user(&ctx, true).await;
    let client = login(&ctx, &name, &password).await;
    let id = user(&ctx, &name).await.id;
    let held = Held::send(&ctx, &client, Method::PATCH, SELF).await;
    let demote = "UPDATE users SET is_superuser = false, is_active = false, \
                  must_change_password = true, first_name = 'New' WHERE id = $1";
    sql(&ctx, demote, id).await;
    held.finish(json!({"phone": "1"})).await;
    let now = user(&ctx, &name).await;
    assert!(!now.is_superuser && !now.is_active && now.must_change_password);
    // What somebody else changed meanwhile stays.
    assert_eq!(now.first_name.as_deref(), Some("New"));
}

/// Otherwise two people would know it, and nobody could tell what each of them did.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_password_from_an_administrator_is_only_for_the_next_sign_in() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut admin = admin_mode(&ctx).await;
    let (name, _) = create_user(&ctx, false).await;
    let url = format!("{USERS}/{}/reset-password", user(&ctx, &name).await.id);
    let new = json!({"password": "From-An-Admin-1!"});
    let (status, v) = admin.post(&url, new).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let (_, said) = sign_in(&ctx, &name, "From-An-Admin-1!").await;
    assert_eq!(said["status"], "password-change-required");

    // Programs can say something else.
    let new = json!({"password": "From-An-Admin-2!", "must_change_password": false});
    assert_eq!(admin.post(&url, new).await.0, StatusCode::OK);
    let (_, said) = sign_in(&ctx, &name, "From-An-Admin-2!").await;
    assert_eq!(said["status"], "success");
}

/// The second factor is there for the case that somebody else reads the emails.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_link_from_an_email_gives_no_new_tries_for_the_second_factor() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut admin = admin_mode(&ctx).await;
    let (name, _) = create_user(&ctx, false).await;
    allow_resets(&ctx);
    let id = user(&ctx, &name).await.id;
    sql(&ctx, "UPDATE users SET mfa_failures = 30 WHERE id = $1", id).await;
    let token = reset::issue_token(&ctx, &user(&ctx, &name).await);
    reset::reset(&ctx, &id.to_string(), &token, "Chosen-By-Me-1!")
        .await
        .unwrap();
    assert_eq!(user(&ctx, &name).await.mfa_failures, 30);
    // An administrator unlocks the account.
    let url = format!("{USERS}/{id}/reset-password");
    let new = json!({"password": "From-An-Admin-1!"});
    assert_eq!(admin.post(&url, new).await.0, StatusCode::OK);
    assert_eq!(user(&ctx, &name).await.mfa_failures, 0);
}

fn allow_resets(ctx: &AppContext) {
    ctx.config
        .set_db_values([("FORGOT_PASSWORD_ENABLED", json!(true))]);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_link_to_reset_a_password_ends_with_the_address_it_went_to() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    allow_resets(&ctx);
    let (name, _) = create_user(&ctx, false).await;
    let id = user(&ctx, &name).await.id;
    let address = "UPDATE users SET email = 'old@example.com' WHERE id = $1";
    sql(&ctx, address, id).await;
    let token = reset::issue_token(&ctx, &user(&ctx, &name).await);
    let works = async || {
        let link = json!({"user": id, "token": token});
        let url = "/api/v1/auth/forgot-password/check";
        Client::new(ctx.clone()).post(url, link).await.0 == StatusCode::OK
    };
    assert!(works().await);
    // Another way to write the same address changes nothing.
    let address = "UPDATE users SET email = 'Old@Example.com' WHERE id = $1";
    sql(&ctx, address, id).await;
    assert!(works().await);
    ctx.config
        .set_db_values([("FORGOT_PASSWORD_ENABLED", json!(false))]);
    assert!(!works().await, "switched off");
    allow_resets(&ctx);
    let address = "UPDATE users SET email = 'new@example.com' WHERE id = $1";
    sql(&ctx, address, id).await;
    assert!(!works().await, "another address");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_sign_in_ends_when_the_password_changes_meanwhile() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut admin = admin_mode(&ctx).await;
    let (name, password) = create_user(&ctx, false).await;
    let id = user(&ctx, &name).await.id;
    sql(
        &ctx,
        "UPDATE users SET must_change_password = true WHERE id = $1",
        id,
    )
    .await;
    let (mut stranger, said) = sign_in(&ctx, &name, &password).await;
    assert_eq!(said["status"], "password-change-required");
    let url = format!("{USERS}/{id}/reset-password");
    let new = json!({"password": "From-An-Admin-1!"});
    assert_eq!(admin.post(&url, new).await.0, StatusCode::OK);
    let mine = json!({"password": "Now-It-Is-Mine-1!"});
    let (status, v) = stranger
        .post(&format!("{LOGIN}/change-password"), mine)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");
    let (_, said) = sign_in(&ctx, &name, "From-An-Admin-1!").await;
    assert_eq!(said["status"], "password-change-required");
}

/// Hashes of old programs are renewed at a sign-in, but only if nobody changed the password.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn an_old_password_does_not_come_back_as_a_better_hash() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let (name, _) = create_user(&ctx, false).await;
    let id = user(&ctx, &name).await.id;
    let pool = &ctx.db.pool;
    let stored = async || {
        let row = axiom_db::users::get(pool, id).await.unwrap();
        row.unwrap().password_hash.unwrap()
    };
    let hash = stored().await;
    let renewed = axiom_db::users::replace_hash(pool, id, "outdated", "new").await;
    assert!(!renewed.unwrap());
    assert_eq!(stored().await, hash);
    let renewed = axiom_db::users::replace_hash(pool, id, &hash, "new").await;
    assert!(renewed.unwrap());
}

/// Whoever has no password needs single sign-on, and the other way round.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn some_administrator_can_always_sign_in() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let clients = json!({"corp": {
        "client_id": "axiom", "server_metadata_url": "https://sso.example.com/about",
    }});
    let clients = json!(clients.to_string());
    ctx.config
        .set_db_values([("OIDC_AUTHLIB_OAUTH_CLIENTS", clients)]);
    let mut admin = admin_mode(&ctx).await;
    let (_, me) = admin.get(SELF).await;
    let own = format!("{USERS}/{}", me["id"].as_str().unwrap());
    let settings = "/api/v1/utils/configuration";
    let refused = async |admin: &mut Client, url: &str, body: Value| {
        let (status, v) = admin.patch(url, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");
        assert!(v.to_string().contains("superuser"), "{v}");
    };
    refused(&mut admin, &own, json!({"is_superuser": false})).await;
    refused(&mut admin, &own, json!({"can_login_local": false})).await;
    let off = json!({"LOCAL_USER_AUTH_ENABLED": false});
    refused(&mut admin, settings, off.clone()).await;

    // Another way in is enough.
    let actor = user(&ctx, me["username"].as_str().unwrap()).await;
    let linked = identities::create(&ctx, &actor, "corp", "me@example.com", &actor).await;
    let link = format!(
        "{own}/identities/{}",
        linked.unwrap()["id"].as_str().unwrap()
    );
    let (status, v) = admin.patch(settings, off).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let (status, v) = admin.delete(&link).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");
    let on = json!({"LOCAL_USER_AUTH_ENABLED": true});
    assert_eq!(admin.patch(settings, on).await.0, StatusCode::OK);
    assert_eq!(admin.delete(&link).await.0, StatusCode::NO_CONTENT);

    // Two who take the rights from each other at the same moment.
    let (other, _) = create_user(&ctx, true).await;
    let other = user(&ctx, &other).await;
    let mut second = admin_mode(&ctx).await;
    sql(
        &ctx,
        "UPDATE users SET is_superuser = false WHERE id = $1",
        other.id,
    )
    .await;
    let (_, them) = second.get(SELF).await;
    let theirs = format!("{USERS}/{}", them["id"].as_str().unwrap());
    let demote = json!({"is_superuser": false});
    tokio::join!(
        admin.patch(&theirs, demote.clone()),
        second.patch(&own, demote.clone()),
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE is_superuser")
        .fetch_one(&ctx.db.pool)
        .await
        .unwrap();
    assert_eq!(left, 1);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn addresses_that_are_not_shown_are_not_found_either() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut admin = admin_mode(&ctx).await;
    let (name, _) = create_user(&ctx, false).await;
    let id = user(&ctx, &name).await.id;
    let address = "UPDATE users SET email = 'hidden@example.com' WHERE id = $1";
    sql(&ctx, address, id).await;
    let (member, password) = create_user(&ctx, false).await;
    let mut member = login(&ctx, &member, &password).await;
    let search = format!("{USERS}?search=hidden@");
    let found = async |c: &mut Client| c.get(&search).await.1["results"].as_array().unwrap().len();
    assert_eq!(found(&mut admin).await, 1);
    assert_eq!(found(&mut member).await, 0);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn superusers_who_manage_users_can_change_their_own_page() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let (name, password) = create_user(&ctx, true).await;
    let id = user(&ctx, &name).await.id;
    sql(
        &ctx,
        "UPDATE users SET is_user_manager = true WHERE id = $1",
        id,
    )
    .await;
    let mut client = login(&ctx, &name, &password).await;
    let own = format!("{USERS}/{id}");
    let (status, v) = client.patch(&own, json!({"color": "#112233"})).await;
    assert_eq!((status, &v["color"]), (StatusCode::OK, &json!("#112233")));
}

/// These keys open archives, so a stolen token must not be enough to add one.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn keys_for_archives_need_a_confirmed_identity() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let (name, password) = create_user(&ctx, false).await;
    let id = uuid::Uuid::new_v4();
    let keys = format!("{SELF}/publickeys");
    let mut client = login(&ctx, &name, &password).await;
    let begin = json!({"name": "x", "public_key": "x"});
    for (method, url, body) in [
        (
            Method::POST,
            format!("{keys}/register/begin"),
            begin.clone(),
        ),
        (
            Method::PATCH,
            format!("{keys}/{id}"),
            json!({"enabled": true}),
        ),
        (Method::DELETE, format!("{keys}/{id}"), json!({})),
    ] {
        let (status, v, _) = client.call(method, &url, Some(body), &[]).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{url} {v}");
        assert_eq!(v["code"], "reauth-required", "{url}");
    }
    let mut client = confirmed(&ctx, &name, &password).await;
    let (status, v) = client.post(&format!("{keys}/register/begin"), begin).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "it is no key: {v}");
}

/// The database takes some letters for others.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn other_letters_are_another_identity() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let (name, _) = create_user(&ctx, false).await;
    let user = user(&ctx, &name).await;
    identities::create(&ctx, &user, "corp", "admin@example.com", &user)
        .await
        .unwrap();
    for (says, is_known) in [
        ("admin@example.com", true),
        ("Admin@Example.com", true),
        ("adm\u{130}n@example.com", false),
        ("admin@example.\u{212a}om", false),
    ] {
        let found = identities::find_user(&ctx, "corp", says).await.unwrap();
        assert_eq!(found.is_some(), is_known, "{says}");
    }
}
