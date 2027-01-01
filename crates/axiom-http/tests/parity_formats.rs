//! Format parity: archives in the reference export format (tests/parity/corpus, written by
//! scripts/make-parity-corpus.py) import, export again with the same content, and re-import.
//!
//! Content comparison is "expected ⊆ exported": every value in the corpus must come back
//! unchanged; ids of designs/templates/projects and timestamps may differ, defaults may be added.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test parity_formats -- --include-ignored`.

mod common;

use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;

use common::*;
use http::{Method, StatusCode};
use serde_json::{Value, json};

fn corpus(name: &str) -> Vec<u8> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/parity/corpus")
        .join(name);
    std::fs::read(&p)
        .unwrap_or_else(|e| panic!("{}: {e} (run scripts/make-parity-corpus.py)", p.display()))
}

/// JSON objects and other files of a `.tar.gz` export.
fn unpack(data: &[u8]) -> (Vec<Value>, HashMap<String, Vec<u8>>) {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(data));
    let (mut objs, mut files) = (Vec::new(), HashMap::new());
    for e in archive.entries().unwrap() {
        let mut e = e.unwrap();
        let path = e
            .path()
            .unwrap()
            .to_string_lossy()
            .trim_start_matches("./")
            .to_string();
        let mut buf = Vec::new();
        e.read_to_end(&mut buf).unwrap();
        if !path.contains('/') && path.ends_with(".json") {
            objs.push(serde_json::from_slice(&buf).unwrap());
        } else {
            files.insert(path, buf);
        }
    }
    (objs, files)
}

fn first_json(data: &[u8]) -> Value {
    unpack(data).0.into_iter().next().expect("one object")
}

/// `expected ⊆ actual`; returns the paths that differ.
fn subset(expected: &Value, actual: &Value, path: &str, out: &mut Vec<String>) {
    match (expected, actual) {
        (Value::Object(e), Value::Object(a)) => {
            for (k, v) in e {
                match a.get(k) {
                    Some(av) => subset(v, av, &format!("{path}.{k}"), out),
                    None if v.is_null() => {}
                    None => out.push(format!("{path}.{k}: missing (expected {v})")),
                }
            }
        }
        (Value::Array(e), Value::Array(a)) if e.len() == a.len() => {
            for (i, (ev, av)) in e.iter().zip(a).enumerate() {
                subset(ev, av, &format!("{path}[{i}]"), out);
            }
        }
        (Value::Number(e), Value::Number(a)) if e.as_f64() == a.as_f64() => {}
        (e, a) if e == a => {}
        (e, a) => out.push(format!("{path}: expected {e}, got {a}")),
    }
}

fn assert_subset(expected: &Value, actual: &Value, what: &str) {
    let mut diffs = Vec::new();
    subset(expected, actual, what, &mut diffs);
    assert!(
        diffs.is_empty(),
        "{what} differs after the round trip:\n{}",
        diffs.join("\n")
    );
}

fn pick(v: &Value, keys: &[&str]) -> Value {
    Value::Object(
        keys.iter()
            .filter_map(|k| v.get(*k).map(|x| (k.to_string(), x.clone())))
            .collect(),
    )
}

fn by_id<'a>(list: &'a Value, id: &Value) -> &'a Value {
    list.as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == *id)
        .unwrap_or_else(|| panic!("{id} not in {list}"))
}

/// An import keeps the ids of findings only while no other project has them. The tests that import the
/// corpus project therefore take turns, and the one that does not compare ids deletes its copy.
static CORPUS_PROJECT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const DESIGN_KEYS: &[&str] = &[
    "name",
    "language",
    "status",
    "tags",
    "report_sections",
    "finding_fields",
    "finding_ordering",
    "finding_grouping",
    "report_template",
    "report_styles",
    "report_preview_data",
];

fn file_names(v: &Value, key: &str) -> Vec<String> {
    let mut n: Vec<String> = v[key]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|f| f["name"].as_str().unwrap().to_string())
        .collect();
    n.sort();
    n
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn reference_archives_round_trip() {
    let Some(ctx) = context().await else { return };
    let _turn = CORPUS_PROJECT.lock().await;
    let (name, pw) = create_user(&ctx, true).await;
    let mut c = Client::new(ctx.clone());
    for _ in 0..2 {
        c.post(
            "/api/v1/auth/login/",
            json!({"username": &name, "password": &pw}),
        )
        .await;
    }
    assert_eq!(
        c.post("/api/v1/pentestusers/self/admin/enable/", json!({}))
            .await
            .0,
        StatusCode::OK
    );
    // ---- designs ----
    for file in ["design-v2.tar.gz", "design-v1.tar.gz"] {
        let input = first_json(&corpus(file));
        let (s, imported) = c
            .post_multipart(
                "/api/v1/projecttypes/import/",
                &[],
                Some(("file", file, &corpus(file))),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{file}: {imported}");
        let id = imported[0]["id"].as_str().unwrap().to_string();
        let (s, body, _) = c
            .raw(
                Method::POST,
                &format!("/api/v1/projecttypes/{id}/export/"),
                Some(json!({"export_all": true})),
            )
            .await;
        assert_eq!(s, StatusCode::OK);
        let (objs, files) = unpack(&body);
        let out = &objs[0];
        assert_eq!(
            out["format"], "projecttypes/v2",
            "exports use the current format"
        );
        if file == "design-v2.tar.gz" {
            assert_subset(&pick(&input, DESIGN_KEYS), out, file);
            assert_eq!(out["default_notes"].as_array().unwrap().len(), 2);
            assert_subset(
                &input["default_notes"],
                &out["default_notes"],
                "default_notes",
            );
            assert_eq!(file_names(out, "assets"), ["corpus-logo.png"]);
            assert!(
                files.contains_key(&format!("{id}-assets/corpus-logo.png")),
                "asset bytes exported"
            );
        } else {
            // Legacy dict fields become ordered field lists.
            let ids: Vec<&str> = out["finding_fields"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f["id"].as_str().unwrap())
                .collect();
            assert_eq!(ids, ["title", "cvss", "description", "ports"]);
            assert_eq!(out["finding_fields"][3]["items"]["type"], "number");
            assert_eq!(out["report_sections"][0]["fields"][1]["id"], "summary");
            assert_eq!(out["report_sections"][0]["fields"][1]["type"], "markdown");
            assert_subset(
                &pick(&input, &["name", "language", "status", "report_template"]),
                out,
                file,
            );
        }
        // The export imports again.
        let (s, again) = c
            .post_multipart(
                "/api/v1/projecttypes/import/",
                &[],
                Some(("file", "again.tar.gz", &body)),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{again}");
    }

    // ---- templates ----
    let (objs, _) = unpack(&corpus("templates.tar.gz"));
    let (s, imported) = c
        .post_multipart(
            "/api/v1/findingtemplates/import/",
            &[],
            Some(("file", "t.tar.gz", &corpus("templates.tar.gz"))),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{imported}");
    assert_eq!(imported.as_array().unwrap().len(), 2);
    for t in imported.as_array().unwrap() {
        let id = t["id"].as_str().unwrap();
        let (s, body, _) = c
            .raw(
                Method::POST,
                &format!("/api/v1/findingtemplates/{id}/export/"),
                Some(json!({"export_all": true})),
            )
            .await;
        assert_eq!(s, StatusCode::OK);
        let (o, files) = unpack(&body);
        let out = &o[0];
        assert_eq!(out["format"], "templates/v2");
        let input = objs
            .iter()
            .find(|x| x["tags"] == out["tags"])
            .expect("matching template");
        if input["format"] == "templates/v2" {
            for tr in input["translations"].as_array().unwrap() {
                let got = out["translations"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|x| x["language"] == tr["language"])
                    .unwrap();
                assert_subset(
                    &pick(tr, &["language", "is_main", "status", "data"]),
                    got,
                    "translation",
                );
            }
            assert_eq!(file_names(out, "images"), ["xss-proof.png"]);
            assert!(files.keys().any(|k| k.ends_with("-images/xss-proof.png")));
        } else {
            assert_eq!(out["translations"].as_array().unwrap().len(), 1);
            assert_subset(
                &pick(input, &["language", "status", "data"]),
                &out["translations"][0],
                "v1 template",
            );
            assert_eq!(out["translations"][0]["is_main"], true);
        }
    }

    // ---- projects ----
    for file in ["project-v2.tar.gz", "project-v1.tar.gz"] {
        let mut input = first_json(&corpus(file));
        // Values of fields the design does not define are kept but not exported (as in the
        // reference platform, which exports `data`, not `data_all`).
        if let Some(rd) = input["report_data"].as_object_mut() {
            rd.remove("unknown_legacy_key");
        }
        let (s, imported) = c
            .post_multipart(
                "/api/v1/pentestprojects/import/",
                &[],
                Some(("file", file, &corpus(file))),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{file}: {imported}");
        let pid = imported[0]["id"].as_str().unwrap().to_string();
        let (s, body, _) = c
            .raw(
                Method::POST,
                &format!("/api/v1/pentestprojects/{pid}/export/"),
                Some(json!({"export_all": true})),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        let (objs, files) = unpack(&body);
        let out = &objs[0];
        assert_eq!(out["format"], "projects/v2");
        assert_subset(
            &pick(&input, &["name", "language", "tags", "report_data"]),
            out,
            file,
        );
        for f in input["findings"].as_array().unwrap() {
            // Template links survive only when the template exists here (imported templates get
            // new ids), as in the reference platform.
            let got = by_id(&out["findings"], &f["id"]);
            assert_subset(
                &pick(f, &["id", "status", "order", "data"]),
                got,
                &format!("{file} finding"),
            );
            assert!(got["template"].is_null() || got["template"] == f["template"]);
        }
        for s in input["sections"].as_array().unwrap() {
            assert_subset(
                &pick(s, &["id", "status"]),
                by_id(&out["sections"], &s["id"]),
                &format!("{file} section"),
            );
        }
        let members: Vec<&str> = out["members"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["username"].as_str())
            .collect();
        let expected_member = if file == "project-v2.tar.gz" {
            "former-tester"
        } else {
            "legacy-user"
        };
        assert!(
            members.contains(&expected_member),
            "unknown members are kept: {members:?}"
        );
        if file == "project-v2.tar.gz" {
            for n in input["notes"].as_array().unwrap() {
                assert_subset(
                    &pick(
                        n,
                        &[
                            "id",
                            "type",
                            "title",
                            "text",
                            "checked",
                            "icon_emoji",
                            "order",
                            "parent",
                            "excalidraw_data",
                        ],
                    ),
                    by_id(&out["notes"], &n["id"]),
                    "note",
                );
            }
            assert_eq!(file_names(out, "images"), ["network.png"]);
            assert_eq!(file_names(out, "files"), ["scan.txt"]);
            assert_eq!(
                files
                    .iter()
                    .find(|(k, _)| k.ends_with("-files/scan.txt"))
                    .map(|(_, v)| v.as_slice()),
                Some(&b"443/tcp open https\n"[..])
            );
            let cm = &out["comments"][0];
            assert_subset(
                &pick(
                    &input["comments"][0],
                    &["path", "text_range", "text_original", "text"],
                ),
                cm,
                "comment",
            );
            assert_eq!(cm["answers"][0]["text"], "Done.");
            assert_subset(
                &pick(&input["project_type"], DESIGN_KEYS),
                &out["project_type"],
                "embedded design",
            );
        } else {
            assert_eq!(
                by_id(&out["findings"], &input["findings"][0]["id"])["data"]["ports"],
                json!([22, 80, 443])
            );
        }
        let (s, again) = c
            .post_multipart(
                "/api/v1/pentestprojects/import/",
                &[],
                Some(("file", "again.tar.gz", &body)),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "re-import: {again}");
        let (_, findings) = c
            .get(&format!(
                "/api/v1/pentestprojects/{}/findings/",
                again[0]["id"].as_str().unwrap()
            ))
            .await;
        assert_eq!(
            findings.as_array().unwrap().len(),
            input["findings"].as_array().unwrap().len()
        );
    }

    // ---- notes ----
    let input = first_json(&corpus("notes.tar.gz"));
    let (s, created) = c
        .post_multipart(
            "/api/v1/pentestusers/self/notes/import/",
            &[],
            Some(("file", "n.tar.gz", &corpus("notes.tar.gz"))),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{created}");
    let root = created
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["title"] == "Personal checklist")
        .unwrap()
        .clone();
    let (s, body, _) = c
        .raw(
            Method::POST,
            &format!(
                "/api/v1/pentestusers/self/notes/{}/export/",
                root["id"].as_str().unwrap()
            ),
            Some(json!({"export_all": true})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (objs, files) = unpack(&body);
    let out = &objs[0];
    assert_eq!(out["format"], "notes/v1");
    let titles: Vec<&str> = out["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles.len(), 2, "{titles:?}");
    let child = out["notes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["title"] == "Report written")
        .unwrap();
    assert_eq!(child["parent"], root["id"]);
    assert_subset(
        &pick(&input["notes"][1], &["checked", "text"]),
        child,
        "child note",
    );
    assert_eq!(file_names(out, "images").len(), 1);
    assert_eq!(files.len(), 1);
}

/// The corpus project renders with its own design: cover, summary and both findings in CVSS
/// order (highest first), with markdown rendered. Needs the PDF sidecar (PDF_SIDECAR_URL) and
/// `pdftotext`.
#[tokio::test]
#[ignore = "needs DATABASE_URL and the PDF sidecar"]
async fn reference_project_renders() {
    let Some(ctx) = context().await else { return };
    if std::env::var("PDF_SIDECAR_URL").is_err()
        || std::process::Command::new("pdftotext")
            .arg("-v")
            .output()
            .is_err()
    {
        eprintln!("skipped: PDF_SIDECAR_URL or pdftotext missing");
        return;
    }
    let _turn = CORPUS_PROJECT.lock().await;
    let (name, pw) = create_user(&ctx, true).await;
    let mut c = Client::new(ctx.clone());
    for _ in 0..2 {
        c.post(
            "/api/v1/auth/login/",
            json!({"username": &name, "password": &pw}),
        )
        .await;
    }
    c.post("/api/v1/pentestusers/self/admin/enable/", json!({}))
        .await;
    let (s, imported) = c
        .post_multipart(
            "/api/v1/pentestprojects/import/",
            &[],
            Some(("file", "p.tar.gz", &corpus("project-v2.tar.gz"))),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{imported}");
    let pid = imported[0]["id"].as_str().unwrap();
    let (s, pdf, _) = c
        .raw(
            Method::POST,
            &format!("/api/v1/pentestprojects/{pid}/generate/"),
            Some(json!({})),
        )
        .await;
    let (deleted, _) = c.delete(&format!("/api/v1/pentestprojects/{pid}/")).await;
    assert_eq!(deleted, StatusCode::NO_CONTENT);
    assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&pdf));
    assert!(pdf.starts_with(b"%PDF-"));
    let dir = std::env::temp_dir().join(format!(
        "axiom-parity-{}",
        axiom_crypto::hash::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("r.pdf"), &pdf).unwrap();
    let out = std::process::Command::new("pdftotext")
        .arg(dir.join("r.pdf"))
        .arg("-")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let _ = std::fs::remove_dir_all(&dir);
    for expected in [
        "ACME Web Application Test",
        "Executive Summary",
        "Two findings, one high.",
        "Reflected cross-site scripting",
        "Verbose server banner",
        "Payload <svg onload=alert(1)>.",
    ] {
        assert!(
            text.contains(expected),
            "{expected:?} missing in rendered PDF:\n{text}"
        );
    }
    let xss = text.find("Reflected cross-site scripting").unwrap();
    let banner = text.find("Verbose server banner").unwrap();
    assert!(xss < banner, "findings ordered by CVSS, highest first");
    assert!(
        text.contains("CVSS 6.1 (medium)") && text.contains("CVSS 5.3 (medium)"),
        "{text}"
    );
}

/// Template features that imported designs rely on: `{{ … }}` inside markdown fields sees the
/// report data, `<comma-and-join>` adds no stray spaces, appendix headings are numbered "A"
/// (not "Appendix A:") and references to them read "A …". Renders
/// the design preview; needs the PDF sidecar (PDF_SIDECAR_URL) and `pdftotext`.
#[tokio::test]
#[ignore = "needs DATABASE_URL and the PDF sidecar"]
async fn design_template_features_render() {
    let Some(ctx) = context().await else { return };
    if std::env::var("PDF_SIDECAR_URL").is_err()
        || std::process::Command::new("pdftotext")
            .arg("-v")
            .output()
            .is_err()
    {
        eprintln!("skipped: PDF_SIDECAR_URL or pdftotext missing");
        return;
    }
    let (name, pw) = create_user(&ctx, true).await;
    let mut c = Client::new(ctx.clone());
    for _ in 0..2 {
        c.post(
            "/api/v1/auth/login/",
            json!({"username": &name, "password": &pw}),
        )
        .await;
    }
    c.post("/api/v1/pentestusers/self/admin/enable/", json!({}))
        .await;

    let mut design = axiom_core::starter::design_json();
    design["name"] = json!(format!(
        "Template features {}",
        axiom_crypto::hash::random_hex(3)
    ));
    design["report_styles"] = json!("@import \"/assets/global/base.css\";");
    design["report_template"] = json!(
        r#"<section>
<h1 class="numbered" id="intro">Introduction</h1>
<markdown :text="report.executive_summary" />
<p>Joined: <comma-and-join comma=", " and=" and "><template #a><strong>alpha</strong></template><template #b><strong>beta</strong></template><template #c><strong>gamma</strong></template></comma-and-join>.</p>
<p>See <ref to="extra" /> for more.</p>
</section>
<section class="appendix">
<h1 class="numbered" id="extra">Extra material</h1>
<h2 class="numbered">Hosts</h2>
</section>"#
    );
    design["report_preview_data"]["report"]["customer_short"] = json!("Example Corp");
    design["report_preview_data"]["report"]["executive_summary"] =
        json!("Prepared for {{ report.customer_short }} by the test team.");
    let mut w = axiom_core::import_export::ArchiveWriter::start();
    w.add_json(uuid::Uuid::new_v4(), design).await;
    let archive = w.finish().await.unwrap();
    let (s, imported) = c
        .post_multipart(
            "/api/v1/projecttypes/import/",
            &[],
            Some(("file", "d.tar.gz", &archive)),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{imported}");
    let (s, prev) = c
        .post(
            &format!(
                "/api/v1/projecttypes/{}/preview/",
                imported[0]["id"].as_str().unwrap()
            ),
            json!({}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{prev}");
    let errors: Vec<_> = prev["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["level"] == "error")
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    use base64::Engine as _;
    let pdf = base64::engine::general_purpose::STANDARD
        .decode(prev["pdf"].as_str().expect("pdf"))
        .unwrap();
    let dir = std::env::temp_dir().join(format!(
        "axiom-features-{}",
        axiom_crypto::hash::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("r.pdf"), &pdf).unwrap();
    let out = std::process::Command::new("pdftotext")
        .arg(dir.join("r.pdf"))
        .arg("-")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let _ = std::fs::remove_dir_all(&dir);
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for expected in [
        "Prepared for Example Corp by the test team.",
        "Joined: alpha, beta and gamma.",
        "See A Extra material for more.",
        "A Extra material",
        "A.1 Hosts",
        "1 Introduction",
    ] {
        assert!(flat.contains(expected), "{expected:?} missing in:\n{text}");
    }
    assert!(!flat.contains("Appendix A"), "{text}");
}
