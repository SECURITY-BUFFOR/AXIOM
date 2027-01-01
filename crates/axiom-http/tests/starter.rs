//! Starter content: `seed` is idempotent, the starter design is usable for projects with the
//! starter finding templates, and it renders (with the PDF sidecar and pdftotext).
//!
//! Run with `DATABASE_URL=… [PDF_SIDECAR_URL=…] cargo test -p axiom-http --test starter -- --include-ignored`.

mod common;

use common::*;
use http::{Method, StatusCode};
use serde_json::json;

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn starter_content_seeds_and_renders() {
    let Some(ctx) = context().await else { return };
    let (name, pw) = create_user(&ctx, true).await;
    let admin = axiom_core::users::UserService::by_username(&ctx, &name)
        .await
        .unwrap()
        .unwrap();
    let first = axiom_core::starter::seed(&ctx, &admin).await.unwrap();
    let again = axiom_core::starter::seed(&ctx, &admin).await.unwrap();
    assert_eq!(
        again,
        axiom_core::starter::Seeded::default(),
        "second seed adds nothing (first added {first:?})"
    );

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
    let (_, designs) = c
        .get("/api/v1/projecttypes/?search=Security%20Buffor%20Penetration%20Test%20Report")
        .await;
    let design = designs["results"]
        .as_array()
        .unwrap_or_else(|| panic!("{designs}"))
        .iter()
        .find(|d| d["name"] == "Security Buffor Penetration Test Report")
        .expect("starter design")
        .clone();
    let (_, design) = c
        .get(&format!(
            "/api/v1/projecttypes/{}/",
            design["id"].as_str().unwrap()
        ))
        .await;
    assert_eq!(
        design["finding_fields"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["id"] == "cwe")
            .count(),
        1
    );
    let (_, templates) = c
        .get("/api/v1/findingtemplates/?tag=axiom-starter&page_size=100")
        .await;
    let list = templates["results"]
        .as_array()
        .unwrap_or_else(|| panic!("{templates}"));
    assert!(list.len() >= 18, "{}", list.len());

    // The design's own preview renders.
    let (s, prev) = c
        .post(
            &format!(
                "/api/v1/projecttypes/{}/preview/",
                design["id"].as_str().unwrap()
            ),
            json!({}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{prev}");
    assert!(
        prev["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["level"] != "error"),
        "{prev}"
    );

    // Render with the current starter design (the seeded copy may be from an older run).
    let mut fresh = axiom_core::starter::design_json();
    fresh["name"] = json!(format!(
        "Starter render {}",
        axiom_crypto::hash::random_hex(3)
    ));
    let archive = axiom_core::starter::archive(fresh.clone()).await.unwrap();
    let (s, imported) = c
        .post_multipart(
            "/api/v1/projecttypes/import/",
            &[],
            Some(("file", "d.tar.gz", &archive)),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{imported}");
    // With its fonts and pictures.
    let (_, assets) = c
        .get(&format!(
            "/api/v1/projecttypes/{}/assets/",
            imported[0]["id"].as_str().unwrap()
        ))
        .await;
    let names: Vec<&str> = assets
        .as_array()
        .or_else(|| assets["results"].as_array())
        .unwrap_or_else(|| panic!("{assets}"))
        .iter()
        .map(|a| a["name"].as_str().unwrap())
        .collect();
    for name in [
        "cover-computer.png",
        "IBM-VGA-9x16.woff2",
        "IBMPlex-OFL.txt",
    ] {
        assert!(names.contains(&name), "{name}: {names:?}");
    }
    let (_, project) = c
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "Starter project", "project_type": imported[0]["id"]}),
        )
        .await;
    let pid = project["id"].as_str().unwrap().to_string();
    for (key, cwe) in [
        ("axiom-starter:sqli", "CWE-89"),
        ("axiom-starter:headers", "CWE-693"),
    ] {
        let t = list
            .iter()
            .find(|t| t["tags"].as_array().unwrap().iter().any(|x| x == key))
            .unwrap();
        let (s, f) = c
            .post(
                &format!("/api/v1/pentestprojects/{pid}/findings/fromtemplate/"),
                json!({"template": t["id"]}),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{f}");
        assert_eq!(f["data"]["cwe"], cwe);
        assert!(f["data"]["description"].as_str().unwrap().len() > 40);
    }
    if std::env::var("PDF_SIDECAR_URL").is_err()
        || std::process::Command::new("pdftotext")
            .arg("-v")
            .output()
            .is_err()
    {
        return;
    }
    let (s, pdf, _) = c
        .raw(
            Method::POST,
            &format!("/api/v1/pentestprojects/{pid}/generate/"),
            Some(json!({})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&pdf));
    let dir = std::env::temp_dir().join(format!(
        "axiom-starter-{}",
        axiom_crypto::hash::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("r.pdf"), &pdf).unwrap();
    let text = String::from_utf8_lossy(
        &std::process::Command::new("pdftotext")
            .arg(dir.join("r.pdf"))
            .arg("-")
            .output()
            .unwrap()
            .stdout,
    )
    .to_string();
    let _ = std::fs::remove_dir_all(&dir);
    for expected in [
        "Penetration Test",
        "Contents",
        "Statement of Confidentiality",
        "Executive Summary",
        "Remediation Summary",
        "SQL injection",
        "Missing HTTP security headers",
        "CWE-89",
        "Severity Ratings",
    ] {
        assert!(text.contains(expected), "{expected:?} missing in:\n{text}");
    }
    // What nobody wrote is no empty chapter.
    assert!(!text.contains("Attack Walkthrough"), "{text}");
}
