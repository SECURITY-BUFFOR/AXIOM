//! Backup and restore round trip. DESTRUCTIVE: the restore replaces every row of the database
//! with the state at backup time, so this lives in its own test binary (nothing runs in
//! parallel with it).
//!
//! Run with `DATABASE_URL=… BACKUP_KEY=<20+ chars> cargo test -p axiom-http --test backup -- --include-ignored`.

#![allow(clippy::result_large_err)]

mod common;

use http::{Method, StatusCode};
use serde_json::json;

use common::*;

#[tokio::test]
#[ignore = "needs DATABASE_URL and BACKUP_KEY; replaces all data"]
async fn backup_and_restore_roundtrip() {
    let Some(ctx) = context().await else { return };
    let Some(key) = ctx.settings.backup_key.clone().filter(|k| k.len() >= 20) else {
        eprintln!("BACKUP_KEY not set, skipping");
        return;
    };
    let (admin_name, admin_pw) = create_user(&ctx, true).await;
    let mut a = Client::new(ctx.clone());
    for _ in 0..2 {
        assert_eq!(
            a.post(
                "/api/v1/auth/login/",
                json!({"username": &admin_name, "password": &admin_pw})
            )
            .await
            .0,
            StatusCode::OK
        );
    }
    assert_eq!(
        a.post("/api/v1/pentestusers/self/admin/enable/", json!({}))
            .await
            .0,
        StatusCode::OK
    );

    let (_, design) = a
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "Backup Design", "scope": "global"}),
        )
        .await;
    let before = format!("Before backup {}", axiom_crypto::hash::random_hex(3));
    let (_, project) = a
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": before, "project_type": design["id"]}),
        )
        .await;
    let pid = project["id"].as_str().unwrap().to_string();
    let (_, img) = a
        .post_multipart(
            &format!("/api/v1/pentestprojects/{pid}/upload/"),
            &[],
            Some(("file", "kept.png", &tiny_png())),
        )
        .await;
    let img_name = img["name"].as_str().unwrap().to_string();
    let (_, note) = a
        .post(
            &format!("/api/v1/pentestprojects/{pid}/notes/"),
            json!({"title": "Parent"}),
        )
        .await;
    a.post(
        &format!("/api/v1/pentestprojects/{pid}/notes/"),
        json!({"title": "Child", "parent": note["id"]}),
    )
    .await;

    // Wrong key, then a real backup through the API.
    let (s, _) = a
        .post(
            "/api/v1/utils/backup/",
            json!({"key": "definitely-not-the-backup-key"}),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, bytes, headers) = a
        .raw(
            Method::POST,
            "/api/v1/utils/backup/",
            Some(json!({"key": key})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        headers["content-disposition"]
            .to_str()
            .unwrap()
            .contains(".axiom-backup")
    );
    assert!(bytes.starts_with(b"AXIOMBK1"));
    assert!(
        !String::from_utf8_lossy(&bytes).contains(&before),
        "backups are encrypted"
    );
    let (_, status) = a.get("/api/v1/utils/backup/").await;
    assert_eq!(status["configured"], true);
    assert!(status["last_backup"].is_string());

    // Changes after the backup: a new project, and the image is deleted (row and stored file).
    let after = format!("After backup {}", axiom_crypto::hash::random_hex(3));
    let (_, p2) = a
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": after, "project_type": design["id"]}),
        )
        .await;
    let (_, images) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/images/"))
        .await;
    let image_id = images.as_array().unwrap()[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        a.delete(&format!("/api/v1/pentestprojects/{pid}/images/{image_id}/"))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let (s, _, _) = a
        .raw(
            Method::GET,
            &format!("/api/v1/pentestprojects/{pid}/images/name/{img_name}"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // A tampered backup is refused before anything is touched.
    let path = std::env::temp_dir().join(format!(
        "axiom-test-{}.axiom-backup",
        axiom_crypto::hash::random_hex(4)
    ));
    let mut tampered = bytes.clone();
    let n = tampered.len();
    tampered[n - 5] ^= 0xff;
    std::fs::write(&path, &tampered).unwrap();
    assert!(
        axiom_core::backup::restore(&ctx, &path, &key)
            .await
            .is_err()
    );
    assert_eq!(
        a.get(&format!(
            "/api/v1/pentestprojects/{}/",
            p2["id"].as_str().unwrap()
        ))
        .await
        .0,
        StatusCode::OK
    );

    // Restore: state at backup time comes back, later changes are gone.
    std::fs::write(&path, &bytes).unwrap();
    let summary = axiom_core::backup::restore(&ctx, &path, &key)
        .await
        .expect("restore");
    let _ = std::fs::remove_file(&path);
    assert!(summary["rows"].as_u64().unwrap() > 0);
    assert!(summary["files"].as_u64().unwrap() >= 1);

    // Sessions are restored too, so the client stays logged in.
    let (s, restored) = a.get(&format!("/api/v1/pentestprojects/{pid}/")).await;
    assert_eq!(s, StatusCode::OK, "{restored}");
    assert_eq!(restored["name"], before.as_str());
    assert_eq!(
        a.get(&format!(
            "/api/v1/pentestprojects/{}/",
            p2["id"].as_str().unwrap()
        ))
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let (s, body, _) = a
        .raw(
            Method::GET,
            &format!("/api/v1/pentestprojects/{pid}/images/name/{img_name}"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        body.starts_with(b"\x89PNG"),
        "the stored image file came back"
    );
    let (_, notes) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/notes/"))
        .await;
    let child = notes
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["title"] == "Child")
        .unwrap();
    assert_eq!(child["parent"], note["id"], "self references restored");
    // New rows still get fresh ids after the restore (serial sequences moved on; creating a
    // finding writes a history entry with a serial id).
    let (s, f) = a
        .post(
            &format!("/api/v1/pentestprojects/{pid}/findings/"),
            json!({"data": {"title": "After restore"}}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{f}");
}
