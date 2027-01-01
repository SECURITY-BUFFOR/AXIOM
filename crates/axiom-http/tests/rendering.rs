//! Report rendering through the API (spec S05): the corpus designs and the shipped AXIOM
//! Standard design render their previews and a project report without error messages; render
//! errors reach the publish check; generate answers 400 with the messages on errors.
//!
//! Needs DATABASE_URL, Chromium and the built bundle; the PDF service is used when
//! PDF_SIDECAR_URL is set (otherwise Chromium prints). Set `AXIOM_RENDER_OUT=<dir>` to keep
//! the PDFs for a visual check.
//!
//! `DATABASE_URL=… PDF_RENDER_SCRIPT_PATH=$PWD/web/rendering/dist/bundle.js
//!  PDF_SIDECAR_URL=http://127.0.0.1:8090 cargo test -p axiom-http --test rendering -- --include-ignored`

mod common;

use std::io::Read;
use std::path::PathBuf;

use base64::Engine as _;
use common::*;
use http::{Method, StatusCode, header};
use serde_json::{Map, Value, json};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Files of a corpus `.tar.gz` archive: `(name, content)`.
fn archive_files(name: &str) -> Vec<(String, Vec<u8>)> {
    let data = std::fs::read(repo().join("tests/parity/corpus").join(name)).unwrap();
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(&data[..]));
    let mut out = Vec::new();
    for e in ar.entries().unwrap() {
        let mut e = e.unwrap();
        let path = e.path().unwrap().to_string_lossy().into_owned();
        let mut buf = Vec::new();
        e.read_to_end(&mut buf).unwrap();
        out.push((path, buf));
    }
    out
}

/// A design object (v1 or v2) as a create request (v2 field definitions).
fn create_body(design: &Value, name: &str) -> Value {
    let fields = axiom_fields::DesignFields::from_design_json(design).expect("design fields");
    let mut body: Map<String, Value> = fields.to_json().as_object().unwrap().clone();
    for key in [
        "language",
        "status",
        "tags",
        "report_template",
        "report_styles",
        "report_preview_data",
        "default_notes",
    ] {
        if let Some(v) = design.get(key) {
            body.insert(key.into(), v.clone());
        }
    }
    body.insert("name".into(), json!(name));
    body.insert("scope".into(), json!("global"));
    Value::Object(body)
}

fn errors(v: &Value) -> Vec<Value> {
    v["messages"]
        .as_array()
        .unwrap_or_else(|| panic!("{v}"))
        .iter()
        .filter(|m| m["level"] == "error")
        .cloned()
        .collect()
}

fn keep_pdf(name: &str, pdf: &[u8]) {
    if let Ok(dir) = std::env::var("AXIOM_RENDER_OUT") {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(PathBuf::from(dir).join(name), pdf).unwrap();
    }
}

fn renderer_available(ctx: &axiom_core::AppContext) -> bool {
    match ctx.render.unavailable_reason() {
        Some(r) => {
            eprintln!("skipping: {r}");
            false
        }
        None => true,
    }
}

async fn admin(ctx: &axiom_core::AppContext) -> Client {
    let (username, password) = create_user(ctx, true).await;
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
    c
}

/// Creates the design, uploads its assets, renders the preview, then a project with the
/// preview findings; both must render without errors.
async fn render_design(c: &mut Client, label: &str, design: &Value, assets: &[(String, Vec<u8>)]) {
    let name = format!("{label} {}", axiom_crypto::hash::random_hex(3));
    let (s, created) = c
        .post("/api/v1/projecttypes/", create_body(design, &name))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{label}: {created}");
    let id = created["id"].as_str().unwrap().to_string();
    for (file, data) in assets {
        let (s, up) = c
            .post_multipart(
                &format!("/api/v1/projecttypes/{id}/assets/"),
                &[("name", file)],
                Some(("file", file, data)),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{label} asset {file}: {up}");
    }
    let (s, prev) = c
        .post(&format!("/api/v1/projecttypes/{id}/preview/"), json!({}))
        .await;
    assert_eq!(s, StatusCode::OK, "{label}: {prev}");
    assert!(
        errors(&prev).is_empty(),
        "{label} preview: {:?}",
        errors(&prev)
    );
    let pdf = base64::engine::general_purpose::STANDARD
        .decode(
            prev["pdf"]
                .as_str()
                .unwrap_or_else(|| panic!("{label}: {prev}")),
        )
        .unwrap();
    assert!(pdf.starts_with(b"%PDF-"));
    keep_pdf(&format!("{label}-preview.pdf"), &pdf);
    eprintln!(
        "{label}: preview {} bytes, {} warnings, timings {}",
        pdf.len(),
        prev["messages"].as_array().unwrap().len(),
        prev["timings"]
    );

    // A project with the preview content.
    let (s, project) = c
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": format!("{label} project"), "project_type": id}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{project}");
    let pid = project["id"].as_str().unwrap().to_string();
    let preview = design["report_preview_data"].clone();
    let (_, sections) = c
        .get(&format!("/api/v1/pentestprojects/{pid}/sections/"))
        .await;
    for s in sections.as_array().unwrap() {
        let key = s["id"].as_str().unwrap();
        let mut data = Map::new();
        for f in s["fields"].as_array().unwrap() {
            let f = f.as_str().unwrap();
            if let Some(v) = preview["report"].get(f).filter(|v| !v.is_null()) {
                data.insert(f.to_string(), v.clone());
            }
        }
        let (st, r) = c
            .patch(
                &format!("/api/v1/pentestprojects/{pid}/sections/{key}/"),
                json!({"data": data}),
            )
            .await;
        assert_eq!(st, StatusCode::OK, "{label} section {key}: {r}");
    }
    for f in preview["findings"].as_array().cloned().unwrap_or_default() {
        let mut data = f.as_object().cloned().unwrap();
        data.remove("id");
        let (st, r) = c
            .post(
                &format!("/api/v1/pentestprojects/{pid}/findings/"),
                json!({"data": data}),
            )
            .await;
        assert_eq!(st, StatusCode::CREATED, "{label} finding: {r}");
    }
    let (s, pdf, headers) = c
        .raw(
            Method::POST,
            &format!("/api/v1/pentestprojects/{pid}/generate/"),
            Some(json!({})),
        )
        .await;
    assert_eq!(
        s,
        StatusCode::OK,
        "{label} generate: {}",
        String::from_utf8_lossy(&pdf)
    );
    assert_eq!(headers[header::CONTENT_TYPE], "application/pdf");
    assert!(pdf.starts_with(b"%PDF-"));
    keep_pdf(&format!("{label}-report.pdf"), &pdf);
    // No render errors in the publish check.
    let (_, check) = c
        .get(&format!("/api/v1/pentestprojects/{pid}/check/"))
        .await;
    assert!(
        errors(&check)
            .iter()
            .all(|m| m["location"]["type"] != "design"),
        "{label} check: {check}"
    );
}

#[tokio::test]
#[ignore = "needs DATABASE_URL, Chromium and the built render bundle"]
async fn corpus_and_standard_designs_render() {
    let Some(ctx) = context().await else { return };
    if !renderer_available(&ctx) {
        return;
    }
    let mut c = admin(&ctx).await;

    for archive in ["design-v1.tar.gz", "design-v2.tar.gz"] {
        let files = archive_files(archive);
        let (_, json_bytes) = files
            .iter()
            .find(|(n, _)| n.ends_with(".json"))
            .expect("design json");
        let design: Value = serde_json::from_slice(json_bytes).unwrap();
        let assets: Vec<(String, Vec<u8>)> = files
            .iter()
            .filter(|(n, _)| n.contains("-assets/"))
            .map(|(n, d)| (n.rsplit('/').next().unwrap().to_string(), d.clone()))
            .collect();
        render_design(
            &mut c,
            archive.trim_end_matches(".tar.gz"),
            &design,
            &assets,
        )
        .await;
    }

    let dir = repo().join("designs/security-buffor-report");
    let mut design: Value =
        serde_json::from_slice(&std::fs::read(dir.join("design.json")).unwrap()).unwrap();
    design["report_template"] = json!(std::fs::read_to_string(dir.join("template.html")).unwrap());
    design["report_styles"] = json!(std::fs::read_to_string(dir.join("styles.css")).unwrap());
    let assets: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir.join("assets"))
        .unwrap()
        .map(|f| f.unwrap().path())
        .map(|f| {
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read(&f).unwrap())
        })
        .collect();
    render_design(&mut c, "security-buffor-report", &design, &assets).await;
}

#[tokio::test]
#[ignore = "needs DATABASE_URL, Chromium and the built render bundle"]
async fn render_errors_reach_check_and_generate() {
    let Some(ctx) = context().await else { return };
    if !renderer_available(&ctx) {
        return;
    }
    let mut c = admin(&ctx).await;
    let (_, design) = c
        .post(
            "/api/v1/projecttypes/",
            json!({
                "name": format!("Broken {}", axiom_crypto::hash::random_hex(3)),
                "scope": "global",
                "report_template": "<h1>{{ report.title }}</h1>\n<p>{{ report.missing.deeper }}</p>",
                "report_styles": "@import \"/assets/global/base.css\";",
            }),
        )
        .await;
    let did = design["id"].as_str().unwrap().to_string();
    let (_, project) = c
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "Broken report", "project_type": did}),
        )
        .await;
    let pid = project["id"].as_str().unwrap().to_string();

    // The check lists the template error, located in the design.
    let (s, check) = c
        .get(&format!("/api/v1/pentestprojects/{pid}/check/"))
        .await;
    assert_eq!(s, StatusCode::OK);
    let errs = errors(&check);
    assert!(
        errs.iter()
            .any(|m| m["location"]["type"] == "design" && m["message"] == "Template error"),
        "{check}"
    );

    // Preview still shows what rendered, with the error; generate refuses.
    let (s, prev) = c
        .post(
            &format!("/api/v1/pentestprojects/{pid}/preview/"),
            json!({}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(!errors(&prev).is_empty(), "{prev}");
    assert_eq!(prev["filename"], "Broken report.pdf");
    let (s, body, _) = c
        .raw(
            Method::POST,
            &format!("/api/v1/pentestprojects/{pid}/generate/"),
            Some(json!({"password": "secret"})),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["code"], "render_failed", "{v}");
    assert!(!errors(&v).is_empty(), "{v}");

    // Fixed template: generate with a password gives an encrypted PDF (PDF service only).
    c.patch(
        &format!(
            "/api/v1/projecttypes/{}/",
            project["project_type"].as_str().unwrap()
        ),
        json!({"report_template": "<h1>{{ report.title }}</h1>"}),
    )
    .await;
    let (s, check) = c
        .get(&format!("/api/v1/pentestprojects/{pid}/check/"))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        errors(&check)
            .iter()
            .all(|m| m["location"]["type"] != "design"),
        "{check}"
    );
    if std::env::var("PDF_SIDECAR_URL").is_ok() {
        let (s, pdf, headers) = c
            .raw(
                Method::POST,
                &format!("/api/v1/pentestprojects/{pid}/generate/"),
                Some(json!({"password": "secret"})),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&pdf));
        assert!(pdf.windows(8).any(|w| w == b"/Encrypt"));
        assert!(
            headers[header::CONTENT_DISPOSITION]
                .to_str()
                .unwrap()
                .contains("Broken report.pdf")
        );
    }

    // Unsaved designer state is rendered instead of the stored template.
    let (s, prev) = c
        .post(
            &format!("/api/v1/projecttypes/{did}/preview/"),
            json!({
                "report_template": "<p>{{ report.title }} / {{ findings.length }} / {{ pentesters[0].name }}</p><teleport to=\"head\"><meta name=\"axiom-filename\" content=\"draft\"></teleport>",
                "report_preview_data": {
                    "report": {"title": "Draft"},
                    "findings": [{"title": "A"}],
                    "pentesters": [{"id": "p1", "name": "Pat Doe", "roles": ["lead"]}]
                },
            }),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(errors(&prev).is_empty(), "{prev}");
    assert_eq!(prev["filename"], "draft.pdf");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL, Chromium and the built render bundle"]
async fn a_text_that_fails_names_its_finding_or_section() {
    let Some(ctx) = context().await else { return };
    if !renderer_available(&ctx) {
        return;
    }
    let mut c = admin(&ctx).await;
    let (s, design) = c
        .post(
            "/api/v1/projecttypes/",
            json!({
                "name": format!("Texts {}", axiom_crypto::hash::random_hex(3)),
                "scope": "global",
                "report_sections": [{"id": "intro", "label": "Introduction", "fields": [
                    {"id": "title", "type": "string", "label": "Title"},
                    {"id": "summary", "type": "markdown", "label": "Summary"},
                ]}],
                "finding_fields": [
                    {"id": "title", "type": "string", "label": "Title"},
                    {"id": "description", "type": "markdown", "label": "Description"},
                ],
                "finding_ordering": [],
                "report_template": "<markdown :text=\"report.summary\" /><markdown v-for=\"f in findings\" :text=\"f.description\" />",
            }),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{design}");
    let (_, project) = c
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "Payloads", "project_type": design["id"]}),
        )
        .await;
    let base = format!(
        "/api/v1/pentestprojects/{}",
        project["id"].as_str().unwrap()
    );
    let (s, finding) = c
        .post(
            &format!("{base}/findings/"),
            json!({"data": {
                "title": "Template injection",
                "description": "Before the payload.\n\nThe form shows {{config.items()}} to everybody.",
            }}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{finding}");
    let (s, section) = c
        .patch(
            &format!("{base}/sections/intro/"),
            json!({"data": {"summary": "We used List<String> here."}}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{section}");

    let (_, check) = c.get(&format!("{base}/check/")).await;
    let place_of = |message: &str| {
        errors(&check)
            .iter()
            .find(|m| m["message"] == message)
            .map(|m| m["location"].clone())
            .unwrap_or_else(|| panic!("{message}: {check}"))
    };
    assert_eq!(
        place_of("Template expression in a text failed"),
        json!({"type": "finding", "id": finding["id"], "name": "Template injection", "path": "description"})
    );
    assert_eq!(
        place_of("Markdown compilation error"),
        json!({"type": "section", "id": "intro", "name": "Introduction", "path": "summary"})
    );
    assert!(
        errors(&check)
            .iter()
            .all(|m| m["location"]["type"] != "design"),
        "{check}"
    );
    let (_, preview) = c.post(&format!("{base}/preview/"), json!({})).await;
    assert!(
        errors(&preview)
            .iter()
            .any(|m| m["location"]["id"] == "intro" && m["location"]["type"] == "section"),
        "{preview}"
    );

    // The rest of the text is there.
    let (_, html) = c.post(&format!("{base}/md2html/"), json!({})).await;
    let description = html["findings"][0]["data"]["description"]
        .as_str()
        .unwrap_or_else(|| panic!("{html}"));
    assert!(description.contains("Before the payload."), "{html}");
    assert!(description.contains("{{config.items()}}"), "{html}");
}
