//! End-to-end smoke tests against a real PostgreSQL database.
//!
//! Run with `DATABASE_URL=postgres://axiom:axiom@localhost:5432/axiom cargo test -p axiom-http -- --include-ignored`.
//! Migrations are applied on the configured database; users get random names so runs do not collide.

use http::{Method, StatusCode, header};
use serde_json::{Value, json};

mod common;
use common::*;

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn healthcheck_and_public_settings() {
    let Some(ctx) = context().await else { return };
    let mut c = Client::new(ctx);
    let (status, body) = c.get("/api/public/utils/healthcheck/").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["database"], json!(true));
    assert_eq!(body["migrations"], json!(true));

    let (status, body) = c.get("/api/public/utils/settings/").await;
    assert_eq!(status, StatusCode::OK);
    // No licence edition is reported.
    assert!(body.get("license").is_none(), "{body}");
    assert!(
        body["auth_providers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["type"] == "local")
    );
    assert!(
        body.get("statuses").is_none(),
        "anonymous payload must not include authenticated settings"
    );

    let (status, body) = c.get("/api/v1/pentestusers/self/").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["code"], json!("not_authenticated"));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn login_logout_and_sudo_flow() {
    let Some(ctx) = context().await else { return };
    let (username, password) = create_user(&ctx, true).await;
    let mut c = Client::new(ctx.clone());

    let (status, body) = c
        .post(
            "/api/v1/auth/login/",
            json!({"username": &username, "password": "wrong"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["non_field_errors"][0],
        json!("Invalid username or password")
    );

    let (status, body) = c
        .post(
            "/api/v1/auth/login/",
            json!({"username": &username, "password": &password}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("success"));
    assert_eq!(body["first_login"], json!(true));
    assert!(c.cookies.contains_key("sessionid"));

    let (status, body) = c.get("/api/v1/pentestusers/self/").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["username"], json!(username));
    assert!(
        !body["scope"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "admin"),
        "superuser must not be admin before sudo"
    );

    // Sudo needs a recent re-authentication: first attempt is refused, a second login counts as re-auth.
    let (status, body) = c
        .post("/api/v1/pentestusers/self/admin/enable/", json!({}))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], json!("reauth-required"));
    let (status, _) = c
        .post(
            "/api/v1/auth/login/",
            json!({"username": &username, "password": &password}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = c
        .post("/api/v1/pentestusers/self/admin/enable/", json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["scope"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "admin")
    );

    // Authenticated settings payload and configuration round-trip.
    let (status, body) = c.get("/api/public/utils/settings/").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["statuses"].is_array());
    let (status, body) = c
        .patch(
            "/api/v1/utils/configuration/",
            json!({"DISABLE_SHARING": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["DISABLE_SHARING"], json!(true));
    let (_, body) = c.get("/api/public/utils/settings/").await;
    assert_eq!(body["features"]["sharing"], json!(false));
    let (status, _) = c
        .patch(
            "/api/v1/utils/configuration/",
            json!({"DISABLE_SHARING": false}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = c
        .patch(
            "/api/v1/utils/configuration/",
            json!({"ARCHIVING_THRESHOLD": 0}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["ARCHIVING_THRESHOLD"].is_array());

    let (status, _) = c.post("/api/v1/auth/logout/", json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = c.get("/api/v1/pentestusers/self/").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn totp_mfa_and_api_tokens() {
    let Some(ctx) = context().await else { return };
    let (username, password) = create_user(&ctx, false).await;
    let mut c = Client::new(ctx.clone());
    for _ in 0..2 {
        let (status, _) = c
            .post(
                "/api/v1/auth/login/",
                json!({"username": &username, "password": &password}),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
    }

    // Register TOTP.
    let (status, begin) = c
        .post(
            "/api/v1/pentestusers/self/mfa/register/totp/begin/",
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{begin}");
    let secret = begin["s"].as_str().unwrap().to_string();
    assert!(
        begin["qrcode"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );
    let totp = totp_rs::TOTP::new_unchecked(
        totp_rs::Algorithm::SHA1,
        6,
        1,
        30,
        totp_rs::Secret::Encoded(secret.clone()).to_bytes().unwrap(),
        None,
        String::new(),
    );
    let (status, body) = c
        .post(
            "/api/v1/pentestusers/self/mfa/register/totp/complete/",
            json!({"code": "000000"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = c
        .post(
            "/api/v1/pentestusers/self/mfa/register/totp/complete/",
            json!({"code": totp.generate_current().unwrap()}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["method_type"], json!("totp"));
    assert_eq!(body["is_primary"], json!(true));
    let mfa_id = body["id"].as_str().unwrap().to_string();

    // Backup codes.
    let (status, codes) = c
        .post(
            "/api/v1/pentestusers/self/mfa/register/backup/begin/",
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let backup_code = codes["backup_codes"][0].as_str().unwrap().to_string();
    let (status, body) = c
        .post(
            "/api/v1/pentestusers/self/mfa/register/backup/complete/",
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let backup_id = body["id"].as_str().unwrap().to_string();

    // API token (while re-authenticated).
    let (status, tok) = c
        .post(
            "/api/v1/pentestusers/self/apitokens/",
            json!({"name": "ci"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{tok}");
    let token = tok["token"].as_str().unwrap().to_string();
    assert!(token.starts_with("axiom_"));

    // Login now requires MFA.
    let (status, _) = c.post("/api/v1/auth/logout/", json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = c
        .post(
            "/api/v1/auth/login/",
            json!({"username": &username, "password": &password}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], json!("mfa-required"));
    assert_eq!(body["mfa"].as_array().unwrap().len(), 2);
    let (status, _) = c.get("/api/v1/pentestusers/self/").await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "half-logged-in session must not authenticate"
    );
    let (status, body) = c
        .post(
            "/api/v1/auth/login/code/",
            json!({"id": &mfa_id, "code": "123456"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = c
        .post(
            "/api/v1/auth/login/code/",
            json!({"id": &mfa_id, "code": totp.generate(chrono::Utc::now().timestamp() as u64 + 30)}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("success"));
    let (status, body) = c.get("/api/v1/pentestusers/self/").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["is_mfa_enabled"], json!(true));

    // Backup code works once.
    let (_, _) = c.post("/api/v1/auth/logout/", json!({})).await;
    let (_, _) = c
        .post(
            "/api/v1/auth/login/",
            json!({"username": &username, "password": &password}),
        )
        .await;
    let (status, body) = c
        .post(
            "/api/v1/auth/login/code/",
            json!({"id": &backup_id, "code": &backup_code}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, _) = c.post("/api/v1/auth/logout/", json!({})).await;
    let (_, _) = c
        .post(
            "/api/v1/auth/login/",
            json!({"username": &username, "password": &password}),
        )
        .await;
    let (status, _) = c
        .post(
            "/api/v1/auth/login/code/",
            json!({"id": &backup_id, "code": &backup_code}),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "consumed backup code must be rejected"
    );

    // Bearer token authentication, and token-forbidden operations.
    let mut t = Client::new(ctx.clone());
    t.bearer = Some(token);
    let (status, body) = t.get("/api/v1/pentestusers/self/").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["username"], json!(username));
    let (status, body) = t.get("/api/v1/pentestusers/self/mfa/").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], json!("permission_denied_with_apitoken_auth"));
    let mut bad = Client::new(ctx.clone());
    bad.bearer = Some("axiom_bm90LWEtdG9rZW4=".into());
    let (status, _) = bad.get("/api/v1/pentestusers/self/").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn csrf_and_security_headers() {
    let Some(ctx) = context().await else { return };
    let mut c = Client::new(ctx);
    let (status, _, headers) = c.call(Method::GET, "/", None, &[]).await;
    assert_eq!(status, StatusCode::OK);
    let csp = headers
        .get(header::CONTENT_SECURITY_POLICY)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(csp.contains("default-src 'none'") && csp.contains("'nonce-"));
    assert_eq!(headers.get(header::X_FRAME_OPTIONS).unwrap(), "SAMEORIGIN");
    assert!(headers.get("permissions-policy").is_some());
    assert!(c.cookies.contains_key("csrftoken"));

    // Form-encoded POST without a token is refused; JSON is exempt (CORS never allows it cross-origin).
    let (status, body, _) = c
        .call(
            Method::POST,
            "/api/v1/auth/logout/",
            None,
            &[("content-type", "application/x-www-form-urlencoded")],
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let token = c.cookies["csrftoken"].clone();
    let (status, _, _) = c
        .call(
            Method::POST,
            "/api/v1/auth/logout/",
            None,
            &[
                ("content-type", "application/x-www-form-urlencoded"),
                ("x-csrftoken", token.as_str()),
            ],
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = c.post("/api/v1/auth/logout/", json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn designs_projects_findings_templates_flow() {
    let Some(ctx) = context().await else { return };
    let (username, password) = create_user(&ctx, true).await;
    let mut c = Client::new(ctx.clone());
    for _ in 0..2 {
        let (status, _) = c
            .post(
                "/api/v1/auth/login/",
                json!({"username": &username, "password": &password}),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
    }
    let (status, _) = c
        .post("/api/v1/pentestusers/self/admin/enable/", json!({}))
        .await;
    assert_eq!(status, StatusCode::OK);

    // Design with defaults.
    let (status, design) = c
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "Smoke Design", "scope": "global"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{design}");
    let design_id = design["id"].as_str().unwrap().to_string();
    assert_eq!(design["scope"], json!("global"));
    assert!(
        design["finding_fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "title" && f["origin"] == "core")
    );
    assert!(design["report_sections"].as_array().unwrap().len() >= 4);
    assert_eq!(
        design["report_preview_data"]["findings"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let (status, body) = c
        .get("/api/v1/projecttypes/predefinedfields/findings/")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.as_array().unwrap().iter().any(|f| f["id"] == "cvss"));

    // Add a custom finding field, lock semantics.
    let mut fields = design["finding_fields"].clone();
    fields
        .as_array_mut()
        .unwrap()
        .push(json!({"id": "custom_note", "type": "string", "label": "Custom", "default": "x"}));
    let (status, body) = c
        .post(
            &format!("/api/v1/projecttypes/{design_id}/lock/"),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body["lock_info"]["user"]["username"] == json!(username));
    let (status, body) = c
        .patch(
            &format!("/api/v1/projecttypes/{design_id}/"),
            json!({"finding_fields": fields, "report_template": "<h1>{{ report.title }}</h1>"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["finding_fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "custom_note" && f["origin"] == "custom")
    );
    let (status, _) = c
        .post(
            &format!("/api/v1/projecttypes/{design_id}/unlock/"),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // Project from design: snapshot design, sections, default member.
    let (status, project) = c
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "Smoke Project", "project_type": design_id, "tags": ["smoke"]}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let project_id = project["id"].as_str().unwrap().to_string();
    let snapshot_id = project["project_type"].as_str().unwrap().to_string();
    assert_ne!(
        snapshot_id, design_id,
        "project must use a snapshot of the design"
    );
    assert_eq!(project["members"][0]["username"], json!(username));
    assert!(
        project["members"][0]["roles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "lead")
    );
    let sections = project["sections"].as_array().unwrap();
    assert!(
        sections
            .iter()
            .any(|s| s["id"] == "other" && s["data"]["title"] == "Smoke Project")
    );
    let (status, snapshot) = c.get(&format!("/api/v1/projecttypes/{snapshot_id}/")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(snapshot["scope"], json!("project"));
    assert_eq!(snapshot["source"], json!("snapshot"));
    let (_, orig) = c.get(&format!("/api/v1/projecttypes/{design_id}/")).await;
    assert_eq!(orig["usage_count"], json!(1));

    // Section update with validation.
    let (status, body) = c.patch(&format!("/api/v1/pentestprojects/{project_id}/sections/scope/"), json!({"data": {"duration": "3 days", "start_date": "2026-11-01"}, "status": "finished"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["duration"], json!("3 days"));
    assert_eq!(body["status"], json!("finished"));
    let (status, body) = c
        .patch(
            &format!("/api/v1/pentestprojects/{project_id}/sections/scope/"),
            json!({"data": {"start_date": "not-a-date"}}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // Findings: create, update, sort, delete.
    let (status, f1) = c.post(&format!("/api/v1/pentestprojects/{project_id}/findings/"), json!({"data": {"title": "SQL Injection", "cvss": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"}})).await;
    assert_eq!(status, StatusCode::CREATED, "{f1}");
    assert_eq!(f1["assignee"]["username"], json!(username));
    assert_eq!(
        f1["data"]["custom_note"],
        json!("x"),
        "defaults filled from design"
    );
    let f1_id = f1["id"].as_str().unwrap().to_string();
    let (status, f2) = c
        .post(
            &format!("/api/v1/pentestprojects/{project_id}/findings/"),
            json!({"data": {"title": "XSS"}}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let f2_id = f2["id"].as_str().unwrap().to_string();
    assert_eq!(f2["order"], json!(2));
    let (status, body) = c
        .patch(
            &format!("/api/v1/pentestprojects/{project_id}/findings/{f1_id}/"),
            json!({"data": {"cvss": "garbage"}}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}"); // cvss strings are free text at the API level, scoring treats them as n/a
    let (status, body) = c
        .patch(
            &format!("/api/v1/pentestprojects/{project_id}/findings/{f1_id}/"),
            json!({"data": {"title": 5}}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, sorted) = c
        .post(
            &format!("/api/v1/pentestprojects/{project_id}/findings/sort/"),
            json!([{"id": f2_id, "order": 1}, {"id": f1_id, "order": 2}]),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{sorted}");
    assert_eq!(sorted[0]["id"], json!(f2_id));

    // Template from finding, then finding from template with inheritance.
    let (status, template) = c
        .post(
            "/api/v1/findingtemplates/fromfinding/",
            json!({"project": project_id, "finding": f2_id}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{template}");
    let template_id = template["id"].as_str().unwrap().to_string();
    assert_eq!(template["translations"][0]["is_main"], json!(true));
    assert_eq!(template["translations"][0]["data"]["title"], json!("XSS"));
    let main_tid = template["translations"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, body) = c
        .post(
            &format!("/api/v1/findingtemplates/{template_id}/translations/"),
            json!({"language": "de-DE", "data": {"title": "XSS (de)"}}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = c.patch(&format!("/api/v1/findingtemplates/{template_id}/"), json!({"tags": ["web"], "translations": [{"id": main_tid, "is_main": true, "data": {"title": "XSS", "cvss": "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:C/C:L/I:L/A:N"}}, {"id": body["id"], "language": "de-DE", "data": {"title": "XSS (de)"}}]})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["translations"][0]["risk_score"], json!(6.1));
    assert_eq!(body["translations"][0]["risk_level"], json!("medium"));
    let (status, body) = c
        .post(
            &format!("/api/v1/pentestprojects/{project_id}/findings/fromtemplate/"),
            json!({"template": template_id, "template_language": "de-DE"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["data"]["title"], json!("XSS (de)"));
    assert_eq!(
        body["data"]["cvss"],
        json!("CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:C/C:L/I:L/A:N"),
        "missing fields inherit from the main translation"
    );
    assert_eq!(body["template"], json!(template_id));
    let (_, t) = c
        .get(&format!("/api/v1/findingtemplates/{template_id}/"))
        .await;
    assert_eq!(t["usage_count"], json!(1));
    let (status, list) = c.get("/api/v1/findingtemplates/?search=XSS").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        list["results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == json!(template_id))
    );

    // Pre-publish checks: TODO default text and unfinished statuses are reported with locations.
    let (status, checks) = c
        .get(&format!("/api/v1/pentestprojects/{project_id}/check/"))
        .await;
    assert_eq!(status, StatusCode::OK, "{checks}");
    let msgs = checks["messages"].as_array().unwrap();
    assert!(
        msgs.iter()
            // AXIOM's own message wording.
            .any(|m| m["message"] == "To-do marker left in the text"
                && m["location"]["type"] == "section"),
        "{checks}"
    );
    assert!(
        msgs.iter()
            .any(|m| m["message"] == "Not marked as finished"
                && m["location"]["type"] == "finding"),
        "{checks}"
    );

    // Readonly blocks content writes but allows metadata; delete finding first.
    let (status, _) = c
        .delete(&format!(
            "/api/v1/pentestprojects/{project_id}/findings/{f1_id}/"
        ))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = c
        .patch(
            &format!("/api/v1/pentestprojects/{project_id}/readonly/"),
            json!({"readonly": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = c
        .post(
            &format!("/api/v1/pentestprojects/{project_id}/findings/"),
            json!({"data": {"title": "nope"}}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = c
        .patch(
            &format!("/api/v1/pentestprojects/{project_id}/"),
            json!({"tags": ["smoke", "done"]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // Copy, list, tags, delete.
    let (status, copied) = c
        .post(
            &format!("/api/v1/pentestprojects/{project_id}/copy/"),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{copied}");
    assert_eq!(copied["name"], json!("Copy of Smoke Project"));
    assert_eq!(copied["findings"].as_array().unwrap().len(), 2);
    let (status, list) = c
        .get("/api/v1/pentestprojects/?tag=smoke&page_size=1")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["results"].as_array().unwrap().len(), 1);
    assert!(list["next"].as_str().unwrap().contains("cursor="));
    let (status, tags) = c.get("/api/v1/pentestprojects/tags/").await;
    assert_eq!(status, StatusCode::OK);
    assert!(tags.as_array().unwrap().iter().any(|t| t == "smoke"));
    for id in [project_id, copied["id"].as_str().unwrap().to_string()] {
        let (status, _) = c.delete(&format!("/api/v1/pentestprojects/{id}/")).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    let (status, _) = c.get(&format!("/api/v1/projecttypes/{snapshot_id}/")).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "snapshot design is deleted with its project"
    );

    // User administration: create, update permissions, visibility for a plain user, delete.
    let (status, created) = c.post("/api/v1/pentestusers/", json!({"username": format!("plain-{}", axiom_crypto::hash::random_hex(4)), "password": "Plain-User-Pw-1!", "is_designer": false})).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let plain_id = created["id"].as_str().unwrap().to_string();
    let (status, body) = c
        .patch(
            &format!("/api/v1/pentestusers/{plain_id}/"),
            json!({"is_designer": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["is_designer"], json!(true));
    let (status, _) = c
        .post(
            &format!("/api/v1/pentestusers/{plain_id}/reset-password/"),
            json!({"password": "Another-Pw-2!", "must_change_password": false}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let mut p = Client::new(ctx.clone());
    let (status, body) = p
        .post(
            "/api/v1/auth/login/",
            json!({"username": created["username"], "password": "Another-Pw-2!"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = p
        .post("/api/v1/pentestusers/", json!({"username": "x"}))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = p
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "by designer", "scope": "global"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, _) = p.get(&format!("/api/v1/projecttypes/{design_id}/")).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "global designs are readable by everyone"
    );
    let (status, _) = c.delete(&format!("/api/v1/pentestusers/{plain_id}/")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = c
        .delete(&format!("/api/v1/projecttypes/{design_id}/"))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn files_and_import_export_roundtrip() {
    let Some(ctx) = context().await else { return };
    let (username, password) = create_user(&ctx, true).await;
    let mut c = Client::new(ctx.clone());
    for _ in 0..2 {
        c.post(
            "/api/v1/auth/login/",
            json!({"username": &username, "password": &password}),
        )
        .await;
    }
    c.post("/api/v1/pentestusers/self/admin/enable/", json!({}))
        .await;

    let (_, design) = c.post("/api/v1/projecttypes/", json!({"name": "IO Design", "scope": "global", "report_template": "<p>{{ report.title }}</p>", "report_styles": "@import '/assets/name/style.css';"})).await;
    let design_id = design["id"].as_str().unwrap().to_string();
    let (status, asset) = c
        .post_multipart(
            &format!("/api/v1/projecttypes/{design_id}/assets/"),
            &[("name", "style.css")],
            Some(("file", "style.css", b"body { color: red }")),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{asset}");
    assert_eq!(asset["resource"], json!("/assets/name/style.css"));
    let (status, body, _) = c
        .raw(
            Method::GET,
            &format!("/api/v1/projecttypes/{design_id}/assets/name/style.css"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, b"body { color: red }");

    let (_, project) = c
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "IO Project", "project_type": design_id}),
        )
        .await;
    let project_id = project["id"].as_str().unwrap().to_string();
    let (status, img) = c
        .post_multipart(
            &format!("/api/v1/pentestprojects/{project_id}/upload/"),
            &[],
            Some(("file", "shot.png", &tiny_png())),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{img}");
    let image_name = img["name"].as_str().unwrap().to_string();
    assert!(
        image_name.ends_with(".png"),
        "random name keeps the extension: {image_name}"
    );
    let (status, bad) = c
        .post_multipart(
            &format!("/api/v1/pentestprojects/{project_id}/images/"),
            &[],
            Some(("file", "x.png", b"not an image")),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    let (status, file) = c
        .post_multipart(
            &format!("/api/v1/pentestprojects/{project_id}/upload/"),
            &[("name", "notes.txt")],
            Some(("file", "notes.txt", b"plain text")),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{file}");
    assert!(
        file["resource"]
            .as_str()
            .unwrap()
            .starts_with("/files/name/")
    );
    let (status, body, headers) = c
        .raw(
            Method::GET,
            &format!("/api/v1/pentestprojects/{project_id}/images/name/{image_name}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get(header::CONTENT_TYPE).unwrap(), "image/png");
    assert_eq!(body.len(), tiny_png().len());

    // Reference the image from a finding so it is part of the export; the file is referenced from a note (export_all only).
    let (status, f) = c.post(&format!("/api/v1/pentestprojects/{project_id}/findings/"), json!({"data": {"title": "With image", "description": format!("![shot](/images/name/{image_name})")}})).await;
    assert_eq!(status, StatusCode::CREATED, "{f}");
    let (status, archive, headers) = c
        .raw(
            Method::POST,
            &format!("/api/v1/pentestprojects/{project_id}/export/"),
            Some(json!({"export_all": true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get(header::CONTENT_TYPE).unwrap(),
        "application/octet-stream"
    );
    assert!(archive.len() > 100);

    // Inspect the archive layout.
    let gz = flate2::read::GzDecoder::new(std::io::Cursor::new(archive.clone()));
    let mut tar = tar::Archive::new(gz);
    let mut names: Vec<String> = Vec::new();
    let mut project_json = Value::Null;
    for e in tar.entries().unwrap() {
        let mut e = e.unwrap();
        let p = e.path().unwrap().to_string_lossy().to_string();
        if p == format!("{project_id}.json") {
            let mut s = String::new();
            std::io::Read::read_to_string(&mut e, &mut s).unwrap();
            project_json = serde_json::from_str(&s).unwrap();
        }
        names.push(p);
    }
    assert!(names.contains(&format!("{project_id}.json")), "{names:?}");
    assert!(
        names.contains(&format!("{project_id}-images/{image_name}")),
        "{names:?}"
    );
    assert!(
        names.contains(&format!(
            "{}-assets/style.css",
            project["project_type"].as_str().unwrap()
        )),
        "{names:?}"
    );
    assert_eq!(project_json["format"], json!("projects/v2"));
    assert_eq!(
        project_json["project_type"]["format"],
        json!("projecttypes/v2")
    );
    assert_eq!(project_json["report_data"]["title"], json!("IO Project"));
    assert_eq!(project_json["findings"].as_array().unwrap().len(), 1);
    assert_eq!(project_json["members"][0]["username"], json!(username));

    // Import it back: new ids, same content, design restored as dependency, image available.
    let (status, imported) = c
        .post_multipart(
            "/api/v1/pentestprojects/import/",
            &[],
            Some(("file", "export.tar.gz", &archive)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{imported}");
    let imp = &imported[0];
    assert_ne!(imp["id"], json!(project_id));
    assert_eq!(imp["name"], json!("IO Project"));
    assert_eq!(imp["source"], json!("imported"));
    assert_eq!(imp["findings"][0]["data"]["title"], json!("With image"));
    assert_eq!(
        imp["sections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == "other")
            .unwrap()["data"]["title"],
        json!("IO Project")
    );
    let imp_id = imp["id"].as_str().unwrap().to_string();
    let (status, body, _) = c
        .raw(
            Method::GET,
            &format!("/api/v1/pentestprojects/{imp_id}/images/name/{image_name}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.len(), tiny_png().len());
    let (_, imp_design) = c
        .get(&format!(
            "/api/v1/projecttypes/{}/",
            imp["project_type"].as_str().unwrap()
        ))
        .await;
    assert_eq!(imp_design["source"], json!("imported_dependency"));
    assert_eq!(
        imp_design["report_styles"],
        json!("@import '/assets/name/style.css';")
    );

    // Design export/import and template export/import.
    let (status, darch, _) = c
        .raw(
            Method::POST,
            &format!("/api/v1/projecttypes/{design_id}/export/"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, dimp) = c
        .post_multipart(
            "/api/v1/projecttypes/import/",
            &[("scope", "global")],
            Some(("file", "d.tar.gz", &darch)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{dimp}");
    assert_eq!(dimp[0]["name"], json!("IO Design"));
    assert_eq!(dimp[0]["source"], json!("imported"));
    let (status, t) = c.post("/api/v1/findingtemplates/", json!({"tags": ["io"], "translations": [{"language": "en-US", "is_main": true, "data": {"title": "Tpl", "cvss": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"}}]})).await;
    assert_eq!(status, StatusCode::CREATED, "{t}");
    let (status, tarch, _) = c
        .raw(
            Method::POST,
            "/api/v1/findingtemplates/export/",
            Some(json!({"ids": [t["id"]]})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, timp) = c
        .post_multipart(
            "/api/v1/findingtemplates/import/",
            &[],
            Some(("file", "t.tar.gz", &tarch)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{timp}");
    assert_eq!(timp[0]["translations"][0]["data"]["title"], json!("Tpl"));
    assert_eq!(timp[0]["translations"][0]["risk_score"], json!(9.8));

    // Garbage archive is rejected cleanly.
    let (status, bad) = c
        .post_multipart(
            "/api/v1/findingtemplates/import/",
            &[],
            Some(("file", "x.tar.gz", b"garbage")),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL, Chromium and the built render bundle"]
async fn pdf_preview_and_generate() {
    let Some(ctx) = context().await else { return };
    if !std::path::Path::new(&ctx.settings.chromium_executable).exists()
        || !ctx.settings.pdf_render_script_path.exists()
    {
        eprintln!("skipping: chromium or render bundle missing");
        return;
    }
    let (username, password) = create_user(&ctx, true).await;
    let mut c = Client::new(ctx.clone());
    for _ in 0..2 {
        c.post(
            "/api/v1/auth/login/",
            json!({"username": &username, "password": &password}),
        )
        .await;
    }
    c.post("/api/v1/pentestusers/self/admin/enable/", json!({}))
        .await;
    let (_, design) = c.post("/api/v1/projecttypes/", json!({"name": "Render Design", "scope": "global", "report_template": "<h1 id=\"t\" class=\"in-toc\">{{ report.title }}</h1><markdown :text=\"report.executive_summary\" /><div v-for=\"f in findings\"><h2>{{ f.title }} ({{ f.cvss.score }})</h2><markdown :text=\"f.description\" /></div><teleport to=\"head\"><meta name=\"axiom-filename\" :content=\"`custom-${'name'}`\"></teleport>", "report_styles": "@import \"/assets/global/base.css\";"})).await;
    let design_id = design["id"].as_str().unwrap().to_string();
    let (status, prev) = c.post(&format!("/api/v1/projecttypes/{design_id}/preview/"), json!({"report_template": "<h1>{{ report.title }}</h1>", "report_styles": "", "report_preview_data": {"report": {"title": "Preview"}, "findings": []}})).await;
    assert_eq!(status, StatusCode::OK, "{prev}");
    assert!(
        prev["pdf"].as_str().is_some_and(|p| !p.is_empty()),
        "{prev}"
    );
    assert!(
        prev["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["level"] != "error"),
        "{prev}"
    );

    let (_, project) = c
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "Render Project", "project_type": design_id}),
        )
        .await;
    let project_id = project["id"].as_str().unwrap().to_string();
    c.post(&format!("/api/v1/pentestprojects/{project_id}/findings/"), json!({"data": {"title": "XSS", "cvss": "CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:C/C:L/I:L/A:N", "description": "**bold** text with payload `{{7*7}}`, see [the summary](#summary)\n\n```mermaid\ngraph LR; A-->B\n```\n\n$x^2$"}})).await;
    let (status, prev) = c
        .post(
            &format!("/api/v1/pentestprojects/{project_id}/preview/"),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{prev}");
    assert!(prev["pdf"].as_str().is_some(), "{prev}");
    assert_eq!(prev["filename"], json!("custom-name.pdf"));
    assert!(
        prev["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["level"] != "error"
                && m["message"] != "Mermaid diagram error"
                && m["message"] != "Invalid LaTeX"),
        "{prev}"
    );

    let (status, body, headers) = c
        .raw(
            Method::POST,
            &format!("/api/v1/pentestprojects/{project_id}/generate/"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        headers.get(header::CONTENT_TYPE).unwrap(),
        "application/pdf"
    );
    assert!(
        headers
            .get(header::CONTENT_DISPOSITION)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("custom-name.pdf")
    );
    assert!(body.starts_with(b"%PDF-"));

    let (status, md) = c
        .post(
            &format!("/api/v1/pentestprojects/{project_id}/md2html/"),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{md}");
    let desc = md["findings"][0]["data"]["description"].as_str().unwrap();
    assert!(desc.contains("<strong>bold</strong>"), "{desc}");
    // Code from finding text is never evaluated as a template expression.
    assert!(desc.contains("{{7*7}}") && !desc.contains(">49<"), "{desc}");
    assert!(desc.contains("katex"), "{desc}");
    // Links to anchors in the document become <ref> (class "ref", styled as text), keeping
    // their own text as the title. The link text is a custom body, which adds the class
    // `ref-custom` ("ref ref-custom").
    assert!(
        desc.contains("class=\"ref ref-custom\"")
            && desc.contains("<span class=\"ref-title\">the summary</span>"),
        "{desc}"
    );

    // Template errors are reported, not swallowed.
    let (status, bad) = c.post(&format!("/api/v1/projecttypes/{design_id}/preview/"), json!({"report_template": "<div v-for=\"x in\">{{ report.title </div>", "report_styles": "", "report_preview_data": {"report": {}, "findings": []}})).await;
    assert_eq!(status, StatusCode::OK);
    assert!(bad["pdf"].is_null(), "{bad}");
    assert!(
        bad["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["level"] == "error"),
        "{bad}"
    );
}
