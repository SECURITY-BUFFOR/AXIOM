//! Pictures and files whose names have blanks, brackets, quotes or umlauts.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test file_names -- --include-ignored`.

mod common;

use axiom_core::files::{self, FileKind, Owner, StoredFile, Upload};
use axiom_core::{AppContext, lookup};
use axiom_db::sqlx;
use common::*;
use http::{Method, StatusCode};
use serde_json::json;

const ODD: &str = "a (1)'s %20.png";

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn uploads_get_names_that_fit_into_a_link() {
    let Some(ctx) = context().await else { return };
    let mut a = admin_mode(&ctx).await;
    let pid = new_project(&mut a, "Names").await;
    for name in [
        ODD,
        "Screenshot 2026-12-31 at 10.02.png",
        "Übersicht <x>#1?.png",
        "[x]&`|.png",
    ] {
        let stored = upload_picture(&mut a, &pid, name).await;
        let link = format!("![x](/images/name/{stored})");
        let found = files::referenced_names(&link);
        assert_eq!(found, vec![(FileKind::Image, stored.clone())], "{name}");
        assert!(
            !stored.contains([' ', '(', ')', '[', ']', '<', '>', '%', '&']),
            "{stored}"
        );
        let path = format!(
            "/api/v1/pentestprojects/{pid}/images/name/{}",
            urlencoding::encode(&stored)
        );
        let (s, _, _) = a.raw(Method::GET, &path, None).await;
        assert_eq!(s, StatusCode::OK, "{stored}");
    }
    assert!(
        upload_picture(&mut a, &pid, "Übersicht.png")
            .await
            .starts_with("Übersicht")
    );
}

/// One grey pixel.
fn tiny_tiff() -> Vec<u8> {
    let mut tiff = b"MM\x00\x2a\x00\x00\x00\x08\x00\x08".to_vec();
    // Width, height, bits, no compression, black is 0, where the pixel is, rows, its length.
    for (tag, value) in [
        (0x100, 1),
        (0x101, 1),
        (0x102, 8),
        (0x103, 1),
        (0x106, 1),
        (0x111, 8),
        (0x116, 1),
        (0x117, 1),
    ] {
        tiff.extend(u16::to_be_bytes(tag));
        tiff.extend(b"\x00\x03\x00\x00\x00\x01");
        tiff.extend(u16::to_be_bytes(value));
        tiff.extend(b"\x00\x00");
    }
    tiff.extend([0; 4]);
    tiff
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn scans_become_pictures_that_browsers_show() {
    let Some(ctx) = context().await else { return };
    let mut a = admin_mode(&ctx).await;
    let pid = new_project(&mut a, "Scans").await;
    let path = format!("/api/v1/pentestprojects/{pid}/upload/");
    let file = Some(("file", "scan.TIFF", &tiny_tiff()[..]));
    let (s, picture) = a.post_multipart(&path, &[], file).await;
    assert_eq!(s, StatusCode::CREATED, "{picture}");
    let name = text(&picture["name"]);
    assert!(name.starts_with("scan") && name.ends_with(".png"), "{name}");
    let path = format!("/api/v1/pentestprojects/{pid}/images/name/{name}");
    let (_, content, _) = a.raw(Method::GET, &path, None).await;
    assert!(content.starts_with(b"\x89PNG"));
}

/// The picture once more under a name as older versions stored it.
async fn add_as(ctx: &AppContext, picture: &StoredFile, name: &str) {
    let digests = lookup::digests(ctx, lookup::Purpose::FileName)
        .await
        .unwrap();
    let row = &picture.row;
    let file = axiom_db::files::NewFile {
        id: uuid::Uuid::new_v4(),
        owner_kind: &row.owner_kind,
        owner_id: row.owner_id,
        kind: &row.kind,
        name: &ctx.cipher.enc_str(name).unwrap(),
        name_digest: &digests.of(name.as_bytes()),
        storage_key: &row.storage_key,
        size: row.size,
        uploaded_by_id: None,
    };
    axiom_db::files::insert(&ctx.db.pool, &file)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn pictures_with_odd_names_are_not_lost() {
    let Some(ctx) = context().await else { return };
    let mut a = admin_mode(&ctx).await;
    let pid = new_project(&mut a, "Odd names").await;
    let owner = Owner::project(id_of(&pid));
    let stored = upload_picture(&mut a, &pid, "x.png").await;
    let picture = files::get_by_name(&ctx, owner, FileKind::Image, &stored)
        .await
        .unwrap();
    add_as(&ctx, &picture, ODD).await;
    sqlx::query("UPDATE stored_files SET created = now() - interval '3 days' WHERE owner_id = $1")
        .bind(id_of(&pid))
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    let written = format!("![x](/images/name/{ODD})");
    let finding = json!({"data": {"title": "x", "description": written}});
    let base = format!("/api/v1/pentestprojects/{pid}");
    a.post(&format!("{base}/findings/"), finding).await;
    let (_, note) = a
        .post(
            &format!("{base}/notes/"),
            json!({"title": "n", "text": written}),
        )
        .await;
    let link = format!("{base}/notes/{}/shareinfos/", text(&note["id"]));
    let (s, link) = a.post(&link, json!({"expire_date": "2199-01-01"})).await;
    assert_eq!(s, StatusCode::CREATED, "{link}");

    axiom_core::tasks::run_task(&ctx, "cleanup_unreferenced_files")
        .await
        .unwrap();
    let path = format!("images/name/{}", urlencoding::encode(ODD));
    let (s, _, _) = a.raw(Method::GET, &format!("{base}/{path}"), None).await;
    assert_eq!(s, StatusCode::OK, "it is still in use");
    let gone = files::get_by_name(&ctx, owner, FileKind::Image, &stored).await;
    assert!(gone.is_err(), "nobody uses the other one");
    let public = format!("/api/public/shareinfos/{}/notes/{path}", text(&link["id"]));
    let (s, _, _) = Client::new(ctx.clone())
        .raw(Method::GET, &public, None)
        .await;
    assert_eq!(s, StatusCode::OK, "the link serves it");

    // An export without everything has it, and the import gives it a name that fits.
    let (_, archive, _) = a
        .raw(Method::POST, &format!("{base}/export/"), Some(json!({})))
        .await;
    let file = Some(("file", "p.tar.gz", &archive[..]));
    let (s, created) = a
        .post_multipart("/api/v1/pentestprojects/import/", &[], file)
        .await;
    assert_eq!(s, StatusCode::CREATED, "{created}");
    let copy = format!("/api/v1/pentestprojects/{}", text(&created[0]["id"]));
    let (_, pictures) = a.get(&format!("{copy}/images/")).await;
    let name = text(&pictures[0]["name"]);
    let (_, findings) = a.get(&format!("{copy}/findings/")).await;
    let description = text(&findings[0]["data"]["description"]);
    assert_eq!(
        files::referenced_names(&description),
        vec![(FileKind::Image, name)]
    );
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn default_notes_keep_their_pictures() {
    let Some(ctx) = context().await else { return };
    let mut a = admin_mode(&ctx).await;
    let design = json!({"name": "Default notes", "scope": "global"});
    let (_, design) = a.post("/api/v1/projecttypes/", design).await;
    let design = text(&design["id"]);
    for name in ["my plan (1).png", "a.png"] {
        let upload = Upload {
            name: Some(name.into()),
            filename: None,
            data: tiny_png(),
        };
        files::upload(
            &ctx,
            Owner::design(id_of(&design)),
            FileKind::Asset,
            upload,
            None,
        )
        .await
        .unwrap();
    }
    let written =
        "![](/assets/name/my%20plan%20%281%29.png) ![](/assets/name/a.png) /assets/name/a.png.bak";
    let notes = json!({"default_notes": [{"id": uuid::Uuid::new_v4(), "title": "N", "text": written, "parent": null, "order": 1}]});
    let (s, answer) = a
        .patch(&format!("/api/v1/projecttypes/{design}/"), notes)
        .await;
    assert_eq!(s, StatusCode::OK, "{answer}");
    let project = json!({"name": "From it", "project_type": design});
    let (_, project) = a.post("/api/v1/pentestprojects/", project).await;
    let base = format!("/api/v1/pentestprojects/{}", text(&project["id"]));
    let (_, notes) = a.get(&format!("{base}/notes/")).await;
    let written = text(&notes[0]["text"]);
    let pictures = files::referenced_names(&written);
    assert_eq!(pictures.len(), 2, "{written}");
    assert!(written.ends_with(" /assets/name/a.png.bak"), "{written}");
    for (_, name) in pictures {
        let path = format!("{base}/images/name/{}", urlencoding::encode(&name));
        let (s, _, _) = a.raw(Method::GET, &path, None).await;
        assert_eq!(s, StatusCode::OK, "{name}");
    }
}
