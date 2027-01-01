//! A scanned host answers with template code; the finding made from the scan shows it as text.
//!
//! Needs DATABASE_URL, Chromium and the built bundle:
//! `DATABASE_URL=… PDF_RENDER_SCRIPT_PATH=$PWD/web/rendering/dist/bundle.js
//!  cargo test -p axiom-plugins --test scan_injection -- --include-ignored`

#![allow(clippy::result_large_err)]

#[path = "../../axiom-http/tests/common/mod.rs"]
mod common;

use common::*;
use http::StatusCode;
use serde_json::json;

#[tokio::test]
#[ignore = "needs DATABASE_URL, Chromium and the built render bundle"]
async fn scan_text_is_not_evaluated_in_reports() {
    let Some(ctx) = context().await else { return };
    let mut db = std::collections::HashMap::new();
    db.insert("ENABLED_PLUGINS".to_string(), json!(["scanimport"]));
    ctx.config.set_db_values(db);
    let (router, _) = axiom_plugins::app(&ctx);
    let (name, pw) = create_user(&ctx, true).await;
    let mut c = Client::with_router(router);
    // The second sign-in confirms the identity, which admin mode needs.
    for _ in 0..2 {
        let (s, body) = c
            .post(
                "/api/v1/auth/login/",
                json!({"username": name, "password": pw}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{body}");
    }
    let (s, body) = c
        .post("/api/v1/pentestusers/self/admin/enable/", json!({}))
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    let (_, design) = c
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "Scan", "scope": "global"}),
        )
        .await;
    let (s, project) = c
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "Scan", "project_type": design["id"]}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{project}");
    let id = project["id"].as_str().unwrap();

    // `code` runs when the renderer evaluates it, as an expression or as a directive.
    let code = r#"''.constructor.constructor('return "RAN-"+(6+36)')()"#;
    let scan = format!(
        "<issues><issue><name>Banner</name><type>1</type><severity>High</severity><host>http://h</host><path>/</path>\
         <issueBackground><![CDATA[<p>Banner {{{{ {code} }}}}</p><p>Line {{v-bind:title=&quot;{}&quot;}}</p>\
         <p>Code <code>a</code><code>b`{{{{ {code} }}}}</code></p>]]></issueBackground></issue></issues>",
        code.replace('"', "`")
    );
    let (s, imported) = c
        .post_multipart(
            &format!(
                "/api/plugins/{}/api/projects/{id}/import/",
                axiom_plugins::builtin::scans::ID
            ),
            &[],
            Some(("file", "burp.xml", scan.as_bytes())),
        )
        .await;
    assert!(s.is_success(), "{imported}");
    let (s, html) = c
        .post(&format!("/api/v1/pentestprojects/{id}/md2html/"), json!({}))
        .await;
    assert_eq!(s, StatusCode::OK, "{html}");
    let html = html["findings"].to_string();
    assert!(html.contains("Banner"), "{html}");
    assert!(!html.contains("RAN-42"), "{html}");
    assert!(html.contains("constructor"), "shown as text: {html}");
}
