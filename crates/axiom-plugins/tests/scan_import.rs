//! Importing the findings of a scan: all of them or none, also when something goes wrong.
//!
//! Needs DATABASE_URL: `DATABASE_URL=… cargo test -p axiom-plugins --test scan_import -- --include-ignored`

#![allow(clippy::result_large_err)]

#[path = "../../axiom-http/tests/common/mod.rs"]
mod common;
mod support;

use axiom_core::AppContext;
use common::*;
use http::StatusCode;
use serde_json::{Value, json};

async fn scan_admin(ctx: &AppContext) -> Client {
    let (router, _) = support::app(ctx, &["scanimport"], &[]).await;
    support::admin(ctx, &router).await
}

/// A project with a number as own finding field, and its import address.
async fn project(c: &mut Client) -> (String, String) {
    let (s, design) = c
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "Scan", "scope": "global"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{design}");
    let id = design["id"].as_str().unwrap();
    let mut fields = design["finding_fields"].as_array().unwrap().clone();
    fields.push(json!({"id": "count", "type": "number", "label": "Count"}));
    let (s, body) = c
        .patch(
            &format!("/api/v1/projecttypes/{id}/"),
            json!({"finding_fields": fields}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    let (s, project) = c
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "Scan", "project_type": id}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{project}");
    let id = project["id"].as_str().unwrap().to_string();
    let import = format!(
        "/api/plugins/{}/api/projects/{id}/import/",
        axiom_plugins::builtin::scans::ID
    );
    (id, import)
}

async fn titles(c: &mut Client, project: &str) -> Vec<String> {
    let (s, list) = c
        .get(&format!("/api/v1/pentestprojects/{project}/findings/"))
        .await;
    assert_eq!(s, StatusCode::OK, "{list}");
    let list = list.as_array().unwrap().iter();
    let mut titles: Vec<String> = list
        .map(|f| f["data"]["title"].as_str().unwrap().to_string())
        .collect();
    titles.sort();
    titles
}

fn finding(title: &str) -> Value {
    json!({"data": {"title": title}})
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_refused_entry_leaves_no_findings() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut c = scan_admin(&ctx).await;
    let (id, import) = project(&mut c).await;
    let list = json!({"findings": [
        finding("one"), finding("two"), {"data": {"title": "three", "count": "many"}},
    ]});
    let (s, body) = c.post(&import, list).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_string().contains("Entry 3"), "{body}");
    assert_eq!(titles(&mut c, &id).await, Vec::<String>::new());
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn line_breaks_are_stored_as_the_editor_counts_them() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut c = scan_admin(&ctx).await;
    let (id, import) = project(&mut c).await;
    let list = json!({"findings": [{"data": {"title": "x", "description": "a\r\nb"}}]});
    let (s, body) = c.post(&import, list).await;
    assert_eq!(s, StatusCode::CREATED, "{body}");
    let (_, list) = c
        .get(&format!("/api/v1/pentestprojects/{id}/findings/"))
        .await;
    assert_eq!(list[0]["data"]["description"], "a\nb");
}

/// Somebody closes the page while the findings are created.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn an_import_ends_also_when_nobody_waits_for_it() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut c = scan_admin(&ctx).await;
    let (id, import) = project(&mut c).await;
    let names: Vec<String> = (10..60).map(|n| format!("f{n}")).collect();
    let list: Vec<Value> = names.iter().map(|n| finding(n)).collect();
    let mut other = support::second(&c);
    let request = tokio::spawn(async move { other.post(&import, json!({"findings": list})).await });
    while titles(&mut c, &id).await.is_empty() {}
    request.abort();
    eventually("the rest of the findings", async || {
        titles(&mut c, &id).await.len() == names.len()
    })
    .await;
    assert_eq!(titles(&mut c, &id).await, names);
}

/// The database fails after the first finding.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn an_error_in_the_middle_says_what_was_created() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut c = scan_admin(&ctx).await;
    let (id, import) = project(&mut c).await;
    axiom_db::sqlx::raw_sql(
        "CREATE FUNCTION only_one() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
           IF (SELECT count(*) FROM findings) > 0 THEN RAISE EXCEPTION 'full'; END IF;
           RETURN NEW; END $$;
         CREATE TRIGGER only_one BEFORE INSERT ON findings FOR EACH ROW EXECUTE FUNCTION only_one()",
    )
    .execute(&ctx.db.pool)
    .await
    .unwrap();
    let list = json!({"findings": [finding("one"), finding("two"), finding("three")]});
    let (s, body) = c.post(&import, list).await;
    assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["created"], 1, "{body}");
    assert_eq!(body["findings"][0]["title"], "one");
    assert!(
        body["detail"]
            .as_str()
            .unwrap()
            .starts_with("Created 1 of 3")
    );
    assert_eq!(titles(&mut c, &id).await, ["one"]);
}
