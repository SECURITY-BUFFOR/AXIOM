//! The Markdown export: noted in the audit log, and complete also when a file was lost.
//!
//! Needs DATABASE_URL: `DATABASE_URL=… cargo test -p axiom-plugins --test markdown_export -- --include-ignored`

#![allow(clippy::result_large_err)]

#[path = "../../axiom-http/tests/common/mod.rs"]
mod common;
mod support;

use axiom_db::sqlx;
use axiom_plugins::builtin::mdexport;
use common::*;
use http::{Method, StatusCode};
use serde_json::{Value, json};

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_lost_picture_does_not_end_the_export_and_the_audit_log_knows_of_it() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let (router, _) = support::app(&ctx, &["mdexport"], &[]).await;
    let mut c = support::admin(&ctx, &router).await;
    let project = support::project(&mut c).await;
    let api = format!("/api/v1/pentestprojects/{project}");
    for name in ["kept.png", "lost.png"] {
        let (s, body) = c
            .post_multipart(
                &format!("{api}/images/"),
                &[("name", name)],
                Some(("file", name, &tiny_png())),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{body}");
    }
    let text = "![a](/images/name/kept.png) ![b](/images/name/lost.png)";
    let finding = json!({"data": {"title": "x", "description": text}});
    let (s, body) = c.post(&format!("{api}/findings/"), finding).await;
    assert_eq!(s, StatusCode::CREATED, "{body}");
    let key: String =
        sqlx::query_scalar("SELECT storage_key FROM stored_files ORDER BY created DESC LIMIT 1")
            .fetch_one(&ctx.db.pool)
            .await
            .unwrap();
    ctx.storages.images.delete(&key).await.unwrap();

    let export = format!(
        "/api/plugins/{}/api/projects/{project}/export",
        mdexport::ID
    );
    let (s, zip, _) = c.raw(Method::GET, &export, None).await;
    assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&zip));
    let has = |text: &[u8]| zip.windows(text.len()).any(|w| w == text);
    assert!(has(b"/images/kept.png") && !has(b"/images/lost.png"));
    assert!(has(b"/missing-files.txt"));
    // Pictures are compressed already: they are stored as they are.
    assert!(has(&tiny_png()));

    let (s, _, _) = c
        .raw(Method::GET, &format!("{export}?format=md"), None)
        .await;
    assert_eq!(s, StatusCode::OK);
    let events: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT details FROM audit_log WHERE event = 'project.exported' ORDER BY created",
    )
    .fetch_all(&ctx.db.pool)
    .await
    .unwrap();
    let formats: Vec<Value> = events
        .iter()
        .map(|e| ctx.cipher.dec_json::<Value>(e).unwrap())
        .map(|e| json!([e["details"]["ids"], e["details"]["format"]]))
        .collect();
    assert_eq!(
        formats,
        [json!([[project], "zip"]), json!([[project], "md"])]
    );
}
