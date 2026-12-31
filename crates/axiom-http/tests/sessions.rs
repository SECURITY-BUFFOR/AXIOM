//! Sessions: what ended stays ended, and nobody is told something else than what happened.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test sessions -- --include-ignored`.

mod common;

use axiom_core::AppContext;
use axiom_db::sqlx;
use common::*;
use http::{Method, StatusCode};
use serde_json::json;

const SELF: &str = "/api/v1/pentestusers/self";
const LOGIN: &str = "/api/v1/auth/login";

async fn sql(ctx: &AppContext, sql: &'static str) {
    sqlx::raw_sql(sql).execute(&ctx.db.pool).await.unwrap();
}

/// So little is left of all sessions that the next request makes them longer.
async fn nearly_over(ctx: &AppContext) {
    sql(
        ctx,
        "UPDATE sessions SET expires = now() + interval '1 hour'",
    )
    .await;
}

/// Nothing can be done with sessions in this way any more.
async fn refuse(ctx: &AppContext, what: &str) {
    let sql = format!(
        "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE EXCEPTION 'no'; END $$; \
         CREATE TRIGGER refuse BEFORE {what} ON sessions FOR EACH ROW EXECUTE FUNCTION refuse()"
    );
    sqlx::raw_sql(&sql).execute(&ctx.db.pool).await.unwrap();
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_session_that_ended_stays_ended() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let (name, password) = create_user(&ctx, false).await;
    let mut client = login(&ctx, &name, &password).await;
    nearly_over(&ctx).await;
    // Somebody holds a request open while the owner ends all sessions.
    let held = Held::send(&ctx, &client, Method::POST, "/api/v1/auth/login/code").await;
    sql(&ctx, "DELETE FROM sessions").await;
    let answer = held.finish(json!({"id": "x", "code": "1"})).await;
    assert_eq!(answer.status(), StatusCode::BAD_REQUEST);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions")
        .fetch_one(&ctx.db.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
    assert_eq!(client.get(SELF).await.0, StatusCode::UNAUTHORIZED);

    // The same when the request changes the session.
    let mut client = login(&ctx, &name, &password).await;
    let held = Held::send(&ctx, &client, Method::POST, LOGIN).await;
    sql(&ctx, "DELETE FROM sessions").await;
    let account = json!({"username": name, "password": password});
    held.finish(account).await;
    assert_eq!(client.get(SELF).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_late_request_does_not_bring_administrator_mode_back() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let (name, password) = create_user(&ctx, true).await;
    let mut admin = confirmed(&ctx, &name, &password).await;
    let enable = "/api/v1/pentestusers/self/admin/enable";
    let disable = "/api/v1/pentestusers/self/admin/disable";
    let is_on = async |c: &mut Client| {
        let settings = c.get("/api/v1/utils/configuration").await.0;
        settings == StatusCode::OK
    };

    assert_eq!(admin.post(enable, json!({})).await.0, StatusCode::OK);
    assert!(is_on(&mut admin).await);
    nearly_over(&ctx).await;
    let held = Held::send(&ctx, &admin, Method::POST, "/api/v1/auth/login/code").await;
    assert_eq!(admin.post(disable, json!({})).await.0, StatusCode::OK);
    held.finish(json!({"id": "x", "code": "1"})).await;
    assert!(!is_on(&mut admin).await);

    // One that changes the session itself is told that it came too late.
    assert_eq!(admin.post(enable, json!({})).await.0, StatusCode::OK);
    let held = Held::send(&ctx, &admin, Method::POST, LOGIN).await;
    assert_eq!(admin.post(disable, json!({})).await.0, StatusCode::OK);
    let account = json!({"username": name, "password": password});
    let answer = held.finish(account).await;
    assert_eq!(answer.status(), StatusCode::CONFLICT);
    assert!(!is_on(&mut admin).await);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn sessions_go_on_while_somebody_works() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let (name, password) = create_user(&ctx, false).await;
    let mut client = login(&ctx, &name, &password).await;
    nearly_over(&ctx).await;
    assert_eq!(client.get(SELF).await.0, StatusCode::OK);
    let hours: f64 = sqlx::query_scalar(
        "SELECT (extract(epoch FROM expires - now()) / 3600)::float8 FROM sessions",
    )
    .fetch_one(&ctx.db.pool)
    .await
    .unwrap();
    assert!(hours > 2.0, "{hours}");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn whoever_is_told_that_they_signed_out_did() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let (name, password) = create_user(&ctx, false).await;
    let mut client = login(&ctx, &name, &password).await;
    refuse(&ctx, "DELETE").await;
    let (status, said) = client.post("/api/v1/auth/logout", json!({})).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{said}");
    // They can try once more.
    assert_eq!(client.get(SELF).await.0, StatusCode::OK);
    sql(&ctx, "DROP TRIGGER refuse ON sessions").await;
    let (status, _) = client.post("/api/v1/auth/logout", json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(client.get(SELF).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn nobody_is_signed_in_without_a_session() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let (name, password) = create_user(&ctx, false).await;
    refuse(&ctx, "INSERT").await;
    let account = json!({"username": name, "password": password});
    let (status, said) = Client::new(ctx.clone()).post(LOGIN, account).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{said}");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_database_that_is_gone_signs_nobody_out() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let (name, password) = create_user(&ctx, false).await;
    let mut client = login(&ctx, &name, &password).await;
    ctx.db.pool.close().await;
    let (status, said) = client.get(SELF).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{said}");
    let (status, _) = client.post("/api/v1/auth/logout", json!({})).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(client.cookies.contains_key("sessionid"));
    // Files of the web interface have nothing to do with sessions.
    let file = client.get("/static/nothing.js").await.0;
    assert_eq!(file, StatusCode::NOT_FOUND);
}
