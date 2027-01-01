//! The numbering plugin: every new project gets one number, and none is lost.
//!
//! Needs DATABASE_URL: `DATABASE_URL=… cargo test -p axiom-plugins --test numbering -- --include-ignored`

#![allow(clippy::result_large_err)]

#[path = "../../axiom-http/tests/common/mod.rs"]
mod common;
mod support;

use axiom_db::sqlx;
use axiom_plugins::builtin::numbering;
use common::*;
use http::StatusCode;
use serde_json::{Value, json};

async fn tags(c: &mut Client, project: &str) -> Vec<String> {
    let (s, p) = c.get(&format!("/api/v1/pentestprojects/{project}/")).await;
    assert_eq!(s, StatusCode::OK, "{p}");
    let tags = p["tags"].as_array().unwrap().iter();
    tags.map(|t| t.as_str().unwrap().to_string()).collect()
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_copy_has_only_its_own_number() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let format = ("PLUGIN_NUMBERING_FORMAT", json!("P-{n:04}"));
    let (router, _) = support::app(&ctx, &["numbering"], &[format]).await;
    let mut c = support::admin(&ctx, &router).await;
    let first = support::project(&mut c).await;
    eventually("the first number", async || {
        !tags(&mut c, &first).await.is_empty()
    })
    .await;
    let (s, body) = c
        .patch(
            &format!("/api/v1/pentestprojects/{first}/"),
            json!({"tags": ["P-0001", "web"]}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    let (s, copy) = c
        .post(&format!("/api/v1/pentestprojects/{first}/copy/"), json!({}))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{copy}");
    let copy = copy["id"].as_str().unwrap();
    eventually("the second number", async || {
        tags(&mut c, copy).await.contains(&"P-0002".to_string())
    })
    .await;
    assert_eq!(tags(&mut c, copy).await, ["web", "P-0002"]);
    assert_eq!(tags(&mut c, &first).await, ["P-0001", "web"]);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn an_error_gives_no_number_away() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let (router, _) = support::app(&ctx, &[], &[]).await;
    let mut c = support::admin(&ctx, &router).await;
    let id = support::project(&mut c).await;
    let sql = |sql: &'static str| sqlx::raw_sql(sql).execute(&ctx.db.pool);
    sql("CREATE FUNCTION no() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'no'; END $$;
         CREATE TRIGGER no BEFORE UPDATE ON projects FOR EACH ROW EXECUTE FUNCTION no()")
    .await
    .unwrap();
    let project = id.parse().unwrap();
    assert!(numbering::assign(&ctx, project).await.is_err());
    sql("DROP TRIGGER no ON projects").await.unwrap();
    let tag = numbering::assign(&ctx, project).await.unwrap();
    assert_eq!(tag.as_deref(), Some("#1"));
    assert_eq!(tags(&mut c, &id).await, ["#1"]);
    assert_eq!(numbering::assign(&ctx, project).await.unwrap(), None);
}

/// The server stopped before the plugin heard of the project.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_restart_leaves_no_project_without_a_number() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let (router, _) = support::app(&ctx, &[], &[]).await;
    let mut c = support::admin(&ctx, &router).await;
    let old = support::project(&mut c).await;
    sqlx::query("UPDATE projects SET created = now() - interval '1 day'")
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    let new = support::project(&mut c).await;
    let _ = support::app(&ctx, &["numbering"], &[]).await;
    eventually("a number", async || !tags(&mut c, &new).await.is_empty()).await;
    assert_eq!(tags(&mut c, &old).await, Vec::<String>::new());
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_format_without_a_number_is_refused() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let (router, _) = support::app(&ctx, &["numbering"], &[]).await;
    let mut c = support::admin(&ctx, &router).await;
    let mut save = async |format: &str| {
        let change: Value = json!({"PLUGIN_NUMBERING_FORMAT": format});
        c.patch("/api/v1/utils/configuration/", change).await.0
    };
    assert_eq!(save("CUSTOMER").await, StatusCode::BAD_REQUEST);
    assert_eq!(save("P-{year:4}-{n:03}").await, StatusCode::OK);
    assert_eq!(save("").await, StatusCode::OK);
}
