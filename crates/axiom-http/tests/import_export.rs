//! Archive import and export rules (spec S09) beyond the corpus round trip: hostile archives,
//! limits, nothing left behind on failure, id remapping and references, members, unknown
//! keys, bulk export, permissions, fieldwork in "export all", the unreferenced-file clean-up,
//! and the utility endpoints that come with this task (backup status, spell checking
//! without a server).
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test import_export -- --include-ignored`.

mod common;

use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;

use common::*;
use http::{Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

async fn admin(ctx: &axiom_core::AppContext) -> (Client, String) {
    let (name, pw) = create_user(ctx, true).await;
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
    (c, name)
}

async fn plain_user(ctx: &axiom_core::AppContext, guest: bool) -> (Client, String) {
    let username = format!("io-{}", axiom_crypto::hash::random_hex(5));
    let password = format!("Pw-{}-xyz!", axiom_crypto::hash::random_hex(8));
    axiom_core::users::UserService::create(
        ctx,
        axiom_core::users::CreateUserInput {
            username: username.clone(),
            password: Some(password.clone()),
            is_active: true,
            is_guest: guest,
            can_login_local: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let mut c = Client::new(ctx.clone());
    c.post(
        "/api/v1/auth/login/",
        json!({"username": &username, "password": &password}),
    )
    .await;
    (c, username)
}

/// `(name, type, content, link target)` of a raw tar entry.
type RawEntry<'a> = (&'a [u8], tar::EntryType, &'a [u8], Option<&'a [u8]>);

/// A gzip-compressed tar from raw headers (the tar builder refuses some of these entries).
fn raw_tar(entries: &[RawEntry]) -> Vec<u8> {
    let enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut b = tar::Builder::new(enc);
    for (name, kind, data, link) in entries {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_entry_type(*kind);
        h.set_mode(0o644);
        let n = &mut h.as_old_mut().name;
        n[..name.len()].copy_from_slice(name);
        if let Some(l) = link {
            h.as_old_mut().linkname[..l.len()].copy_from_slice(l);
        }
        h.set_cksum();
        b.append(&h, *data).unwrap();
    }
    b.into_inner().unwrap().finish().unwrap()
}

fn unpack(data: &[u8]) -> (Vec<Value>, HashMap<String, Vec<u8>>) {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(data));
    let (mut objs, mut files) = (Vec::new(), HashMap::new());
    for e in archive.entries().unwrap() {
        let mut e = e.unwrap();
        let path = e.path().unwrap().to_string_lossy().to_string();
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

fn minimal_design(id: Uuid, name: &str) -> Value {
    let mut d = axiom_core::starter::design_json();
    d["id"] = json!(id);
    d["name"] = json!(name);
    d["report_template"] = json!("<h1>{{ report.title }}</h1>");
    d["report_styles"] = json!("");
    d
}

fn project_object(id: Uuid, name: &str, design: Value, finding_id: Uuid) -> Value {
    json!({
        "format": "projects/v2",
        "id": id,
        "name": name,
        "language": "en-US",
        "tags": ["io"],
        "project_type": design,
        "members": [],
        "report_data": {"title": name},
        "sections": [],
        "findings": [{"id": finding_id, "status": "in-progress", "order": 1, "template": null,
                      "data": {"title": "F", "description": "![x](/images/name/shot)"}}],
        "notes": [],
        "comments": [{"id": Uuid::new_v4(), "path": format!("findings.{finding_id}.data.description"),
                      "text": "Check", "text_range": {"from": 0, "to": 3}, "text_original": "![x",
                      "answers": [{"id": Uuid::new_v4(), "text": "Ok"}]}],
        "images": [{"id": Uuid::new_v4(), "name": "shot"}],
        "files": [],
        "unknown_top_level": {"anything": [1, 2]},
    })
}

async fn project_names(c: &mut Client, needle: &str) -> Vec<String> {
    let (_, list) = c
        .get(&format!("/api/v1/pentestprojects/?search={needle}"))
        .await;
    list["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn hostile_archives_and_limits() {
    let Some(mut ctx) = context().await else {
        return;
    };
    let mut settings = (*ctx.settings).clone();
    settings.import_limits = axiom_config::ImportLimits {
        max_entries: 5,
        max_unpacked_bytes: 64 * 1024,
        max_json_bytes: 16 * 1024,
    };
    ctx.settings = Arc::new(settings);
    let (mut c, _) = admin(&ctx).await;
    let id = Uuid::new_v4();
    let json_name = format!("{id}.json");
    let template =
        json!({"format": "templates/v1", "language": "en-US", "data": {"title": "T"}}).to_string();
    let link_name = format!("{id}-images/x.png");
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("not gzip", b"plain text".to_vec()),
        (
            "parent path",
            raw_tar(&[(
                b"../x.json",
                tar::EntryType::Regular,
                template.as_bytes(),
                None,
            )]),
        ),
        (
            "absolute path",
            raw_tar(&[(
                b"/tmp/x.json",
                tar::EntryType::Regular,
                template.as_bytes(),
                None,
            )]),
        ),
        (
            "symbolic link",
            raw_tar(&[
                (
                    json_name.as_bytes(),
                    tar::EntryType::Regular,
                    template.as_bytes(),
                    None,
                ),
                (
                    link_name.as_bytes(),
                    tar::EntryType::Symlink,
                    b"",
                    Some(b"/etc/passwd"),
                ),
            ]),
        ),
        (
            "hard link",
            raw_tar(&[
                (
                    json_name.as_bytes(),
                    tar::EntryType::Regular,
                    template.as_bytes(),
                    None,
                ),
                (
                    link_name.as_bytes(),
                    tar::EntryType::Link,
                    b"",
                    Some(json_name.as_bytes()),
                ),
            ]),
        ),
        (
            "device",
            raw_tar(&[
                (
                    json_name.as_bytes(),
                    tar::EntryType::Regular,
                    template.as_bytes(),
                    None,
                ),
                (link_name.as_bytes(), tar::EntryType::Char, b"", None),
            ]),
        ),
        (
            "nested path",
            raw_tar(&[
                (
                    json_name.as_bytes(),
                    tar::EntryType::Regular,
                    template.as_bytes(),
                    None,
                ),
                (b"a/b/c.png", tar::EntryType::Regular, b"x", None),
            ]),
        ),
        ("too many entries", {
            let mut w = axiom_core::import_export::ArchiveWriter::start();
            w.add_json(id, serde_json::from_str(&template).unwrap())
                .await;
            for i in 0..6 {
                w.add_file(&format!("{id}-images/{i}.png"), b"x").await;
            }
            w.finish().await.unwrap()
        }),
        ("unpacked too large (compression bomb)", {
            let mut w = axiom_core::import_export::ArchiveWriter::start();
            w.add_json(id, serde_json::from_str(&template).unwrap())
                .await;
            w.add_file(&format!("{id}-images/zeros.png"), vec![0u8; 1024 * 1024])
                .await;
            w.finish().await.unwrap()
        }),
        ("JSON too large", {
            let mut w = axiom_core::import_export::ArchiveWriter::start();
            w.add_json(
                id,
                json!({"format": "templates/v1", "data": {"title": "x".repeat(20_000)}}),
            )
            .await;
            w.finish().await.unwrap()
        }),
        ("no objects", {
            let mut w = axiom_core::import_export::ArchiveWriter::start();
            w.add_file("readme.txt", b"hello").await;
            w.finish().await.unwrap()
        }),
        ("invalid JSON", {
            let mut w = axiom_core::import_export::ArchiveWriter::start();
            w.add_file(&json_name, b"{not json").await;
            w.finish().await.unwrap()
        }),
        ("wrong format", {
            let mut w = axiom_core::import_export::ArchiveWriter::start();
            w.add_json(id, json!({"format": "projecttypes/v2", "name": "x"}))
                .await;
            w.finish().await.unwrap()
        }),
    ];
    let (_, before) = c.get("/api/v1/findingtemplates/?page_size=1000").await;
    for (what, archive) in &cases {
        let (s, body) = c
            .post_multipart(
                "/api/v1/findingtemplates/import/",
                &[],
                Some(("file", "t.tar.gz", archive)),
            )
            .await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{what}: {body}");
        assert!(body["file"].is_array(), "{what}: {body}");
    }
    let (_, after) = c.get("/api/v1/findingtemplates/?page_size=1000").await;
    assert_eq!(
        before["results"].as_array().unwrap().len(),
        after["results"].as_array().unwrap().len(),
        "nothing imported"
    );
    // The same archive minus the hostile part imports.
    let mut w = axiom_core::import_export::ArchiveWriter::start();
    w.add_json(id, serde_json::from_str(&template).unwrap())
        .await;
    let (s, body) = c
        .post_multipart(
            "/api/v1/findingtemplates/import/",
            &[],
            Some(("file", "t.tar.gz", &w.finish().await.unwrap())),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{body}");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn failed_imports_leave_nothing_behind() {
    let Some(ctx) = context().await else { return };
    let (mut c, _) = admin(&ctx).await;
    let tag = axiom_crypto::hash::random_hex(4);
    let good = format!("Good {tag}");
    let bad = format!("Bad {tag}");
    // The second project's image is not an image: found while writing, after the first
    // project was stored.
    let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
    let mut w = axiom_core::import_export::ArchiveWriter::start();
    w.add_json(
        a,
        project_object(
            a,
            &good,
            minimal_design(Uuid::new_v4(), "D1"),
            Uuid::new_v4(),
        ),
    )
    .await;
    w.add_file(&format!("{a}-images/shot"), tiny_png()).await;
    w.add_json(
        b,
        project_object(
            b,
            &bad,
            minimal_design(Uuid::new_v4(), "D2"),
            Uuid::new_v4(),
        ),
    )
    .await;
    w.add_file(&format!("{b}-images/shot"), b"<html>not an image</html>")
        .await;
    let (s, body) = c
        .post_multipart(
            "/api/v1/pentestprojects/import/",
            &[],
            Some(("file", "p.tar.gz", &w.finish().await.unwrap())),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["file"].is_array(), "{body}");
    assert!(project_names(&mut c, &tag).await.is_empty());
    let leftover: i64 = axiom_db::sqlx::query_scalar(
        "SELECT count(*) FROM designs WHERE source = 'imported_dependency' AND project_id IS NULL",
    )
    .fetch_one(&ctx.db.pool)
    .await
    .unwrap();
    assert_eq!(leftover, 0, "no orphaned design copies");

    // An invalid design definition is found before anything is written.
    let mut broken = minimal_design(Uuid::new_v4(), "Broken");
    broken["finding_fields"] = json!([{"id": "title", "type": "number", "label": "T"}]);
    let mut w = axiom_core::import_export::ArchiveWriter::start();
    w.add_json(a, project_object(a, &good, broken, Uuid::new_v4()))
        .await;
    let (s, body) = c
        .post_multipart(
            "/api/v1/pentestprojects/import/",
            &[],
            Some(("file", "p.tar.gz", &w.finish().await.unwrap())),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_string().contains("finding_fields"), "{body}");
    assert!(project_names(&mut c, &tag).await.is_empty());
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn ids_references_members_and_unknown_keys() {
    let Some(ctx) = context().await else { return };
    let (mut c, me) = admin(&ctx).await;
    let (_, other) = plain_user(&ctx, false).await;
    let tag = axiom_crypto::hash::random_hex(4);
    let name = format!("Remap {tag}");
    let pid = Uuid::new_v4();
    let fid = Uuid::new_v4();
    let mut obj = project_object(pid, &name, minimal_design(Uuid::new_v4(), "D"), fid);
    obj["members"] = json!([
        {"id": Uuid::new_v4(), "username": other, "roles": ["reviewer"]},
        {"id": Uuid::new_v4(), "username": "nobody-here", "name": "Gone", "roles": ["lead"]},
    ]);
    obj["findings"][0]["assignee"] = json!({"id": Uuid::new_v4(), "username": "nobody-here"});
    obj["findings"][0]["unknown_finding_key"] = json!(true);
    let note_root = Uuid::new_v4();
    obj["notes"] = json!([
        {"id": Uuid::new_v4(), "type": "text", "title": "Child", "text": "", "order": 1,
         "parent": note_root, "checked": false},
        {"id": note_root, "type": "text", "title": "Root", "text": "![](/images/name/shot)",
         "order": 1, "parent": null, "icon_emoji": "🧪"},
    ]);
    let mut w = axiom_core::import_export::ArchiveWriter::start();
    w.add_json(pid, obj).await;
    w.add_file(&format!("{pid}-images/shot"), tiny_png()).await;
    let archive = w.finish().await.unwrap();

    let mut imported = Vec::new();
    for _ in 0..2 {
        let (s, body) = c
            .post_multipart(
                "/api/v1/pentestprojects/import/",
                &[],
                Some(("file", "p.tar.gz", &archive)),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{body}");
        imported.push(body[0].clone());
    }
    for p in &imported {
        let id = p["id"].as_str().unwrap();
        assert_ne!(id, pid.to_string(), "new project ids unless asked");
        assert_eq!(p["source"], "imported");
        // Members: the importer, the user found by username; the unknown one is kept aside.
        let usernames: Vec<&str> = p["members"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["username"].as_str().unwrap())
            .collect();
        assert!(usernames.contains(&me.as_str()) && usernames.contains(&other.as_str()));
        assert_eq!(p["imported_members"][0]["username"], "nobody-here");
        let f = &p["findings"][0];
        assert!(f["assignee"].is_null(), "assignees must be members");
        // The image had no image extension: stored as .png, the reference follows.
        assert_eq!(f["data"]["description"], "![x](/images/name/shot.png)");
        let (s, _, _) = c
            .raw(
                Method::GET,
                &format!("/api/v1/pentestprojects/{id}/images/name/shot.png"),
                None,
            )
            .await;
        assert_eq!(s, StatusCode::OK);
        // Comment paths follow the finding id (kept the first time, replaced the second).
        let (_, comments) = c
            .get(&format!("/api/v1/pentestprojects/{id}/comments/"))
            .await;
        let comments = comments.as_array().unwrap();
        assert_eq!(comments.len(), 1, "{comments:?}");
        assert_eq!(
            comments[0]["path"],
            format!("findings.{}.data.description", f["id"].as_str().unwrap())
        );
        assert_eq!(comments[0]["answers"][0]["text"], "Ok");
        // Notes: tree kept, references rewritten.
        let (_, notes) = c.get(&format!("/api/v1/pentestprojects/{id}/notes/")).await;
        let notes = notes.as_array().unwrap();
        let root = notes.iter().find(|n| n["title"] == "Root").unwrap();
        let child = notes.iter().find(|n| n["title"] == "Child").unwrap();
        assert_eq!(child["parent"], root["id"]);
        assert_eq!(root["text"], "![](/images/name/shot.png)");
    }
    assert_ne!(
        imported[0]["findings"][0]["id"], imported[1]["findings"][0]["id"],
        "a taken finding id is replaced"
    );

    // Unknown members come back in the export.
    let id = imported[0]["id"].as_str().unwrap();
    let (s, body, headers) = c
        .raw(
            Method::POST,
            &format!("/api/v1/pentestprojects/{id}/export/"),
            Some(json!({})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        headers["content-disposition"]
            .to_str()
            .unwrap()
            .contains(&format!("Remap-{tag}.tar.gz"))
    );
    let (objs, files) = unpack(&body);
    let out = &objs[0];
    assert!(
        out["members"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["username"] == "nobody-here")
    );
    // Without "export all": no notes or comments, only the images the report uses.
    assert_eq!(out["notes"], json!([]));
    assert_eq!(out["comments"], json!([]));
    assert!(out.get("fieldwork").is_none());
    assert!(
        files.contains_key(&format!("{id}-images/shot.png")),
        "{:?}",
        files.keys()
    );
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn keep_ids_bulk_export_and_permissions() {
    let Some(ctx) = context().await else { return };
    let (mut c, _) = admin(&ctx).await;
    let did = Uuid::new_v4();
    let mut w = axiom_core::import_export::ArchiveWriter::start();
    w.add_json(did, minimal_design(did, "Kept id design")).await;
    let archive = w.finish().await.unwrap();
    let (s, first) = c
        .post_multipart(
            "/api/v1/projecttypes/import/",
            &[("keep_ids", "true"), ("scope", "global")],
            Some(("file", "d.tar.gz", &archive)),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{first}");
    assert_eq!(first[0]["id"], did.to_string());
    let (_, second) = c
        .post_multipart(
            "/api/v1/projecttypes/import/",
            &[("keep_ids", "true")],
            Some(("file", "d.tar.gz", &archive)),
        )
        .await;
    assert_ne!(second[0]["id"], did.to_string(), "a taken id is not reused");

    // Bulk export of two designs.
    let (s, body, _) = c
        .raw(
            Method::POST,
            "/api/v1/projecttypes/export/",
            Some(json!({"ids": [first[0]["id"], second[0]["id"]]})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (objs, _) = unpack(&body);
    assert_eq!(objs.len(), 2);
    assert!(objs.iter().all(|o| o["format"] == "projecttypes/v2"));
    assert_eq!(
        c.post("/api/v1/projecttypes/export/", json!({})).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.post(
            "/api/v1/projecttypes/export/",
            json!({"ids": [Uuid::new_v4()]})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );

    // Users without the roles cannot import designs globally or templates; guests cannot
    // import projects (GUEST_USERS_CAN_IMPORT_PROJECTS is off).
    let (mut u, _) = plain_user(&ctx, false).await;
    let (s, _) = u
        .post_multipart(
            "/api/v1/projecttypes/import/",
            &[("scope", "global")],
            Some(("file", "d.tar.gz", &archive)),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = u
        .post_multipart(
            "/api/v1/findingtemplates/import/",
            &[],
            Some(("file", "t.tar.gz", &archive)),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (mut g, _) = plain_user(&ctx, true).await;
    let (s, _) = g
        .post_multipart(
            "/api/v1/pentestprojects/import/",
            &[],
            Some(("file", "p.tar.gz", &archive)),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // Projects of others are invisible to exports.
    let (_, p) = c
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "Private", "project_type": first[0]["id"]}),
        )
        .await;
    let (s, _) = u
        .post(
            &format!(
                "/api/v1/pentestprojects/{}/export/",
                p["id"].as_str().unwrap()
            ),
            json!({}),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn fieldwork_round_trip_and_template_images() {
    let Some(ctx) = context().await else { return };
    let (mut c, _) = admin(&ctx).await;
    let pid = Uuid::new_v4();
    let (folder, file) = (Uuid::new_v4(), Uuid::new_v4());
    let mut obj = project_object(
        pid,
        "Fieldwork",
        minimal_design(Uuid::new_v4(), "D"),
        Uuid::new_v4(),
    );
    obj["fieldwork"] = json!([
        {"id": file, "parent": folder, "kind": "file", "name": "nmap.xml", "size": 5},
        {"id": folder, "parent": null, "kind": "folder", "name": "scans"},
    ]);
    let mut w = axiom_core::import_export::ArchiveWriter::start();
    w.add_json(pid, obj).await;
    w.add_file(&format!("{pid}-images/shot"), tiny_png()).await;
    w.add_file(&format!("{pid}-fieldwork/{file}"), b"<xml/>")
        .await;
    let (s, imported) = c
        .post_multipart(
            "/api/v1/pentestprojects/import/",
            &[],
            Some(("file", "p.tar.gz", &w.finish().await.unwrap())),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{imported}");
    let id = imported[0]["id"].as_str().unwrap();
    let (s, body, _) = c
        .raw(
            Method::POST,
            &format!("/api/v1/pentestprojects/{id}/export/"),
            Some(json!({"export_all": true})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (objs, files) = unpack(&body);
    let tree = objs[0]["fieldwork"].as_array().unwrap();
    let f = tree.iter().find(|i| i["name"] == "nmap.xml").unwrap();
    let parent = tree.iter().find(|i| i["id"] == f["parent"]).unwrap();
    assert_eq!(parent["name"], "scans");
    assert_eq!(
        files[&format!("{id}-fieldwork/{}", f["id"].as_str().unwrap())],
        b"<xml/>"
    );
    assert_eq!(objs[0]["comments"].as_array().unwrap().len(), 1);

    // Template images: names that are not image names get the image type's extension and
    // the references in the data follow.
    let tid = Uuid::new_v4();
    let mut w = axiom_core::import_export::ArchiveWriter::start();
    w.add_json(
        tid,
        json!({"format": "templates/v2", "id": tid, "tags": ["io"], "images": [{"name": "proof"}],
                "translations": [{"language": "en-US", "is_main": true, "status": "no-such-status",
                                  "data": {"title": "T", "description": "![](/images/name/proof)",
                                           "custom_unknown": {"kept": true}}}]}),
    )
    .await;
    w.add_file(&format!("{tid}-images/proof"), tiny_png()).await;
    let (s, t) = c
        .post_multipart(
            "/api/v1/findingtemplates/import/",
            &[],
            Some(("file", "t.tar.gz", &w.finish().await.unwrap())),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    let tr = &t[0]["translations"][0];
    assert_eq!(tr["data"]["description"], "![](/images/name/proof.png)");
    assert_eq!(
        tr["data"]["custom_unknown"]["kept"], true,
        "unknown fields kept"
    );
    assert_eq!(tr["status"], "in-progress", "unknown statuses fall back");
    assert_eq!(t[0]["source"], "imported");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn unreferenced_files_are_cleaned_up() {
    let Some(ctx) = context().await else { return };
    let (mut c, _) = admin(&ctx).await;
    let (_, design) = c
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "Cleanup", "scope": "global"}),
        )
        .await;
    let (_, p) = c
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "Cleanup", "project_type": design["id"]}),
        )
        .await;
    let pid = p["id"].as_str().unwrap().to_string();
    let mut names = Vec::new();
    for n in ["keep.png", "note.png", "drop.png", "fresh.png"] {
        let (_, img) = c
            .post_multipart(
                &format!("/api/v1/pentestprojects/{pid}/upload/"),
                &[],
                Some(("file", n, &tiny_png())),
            )
            .await;
        names.push(img["name"].as_str().unwrap().to_string());
    }
    let (_, f) = c
        .post(
            &format!("/api/v1/pentestprojects/{pid}/findings/"),
            json!({"data": {"title": "x", "description": format!("![](/images/name/{})", names[0])}}),
        )
        .await;
    assert!(f["id"].is_string(), "{f}");
    c.post(
        &format!("/api/v1/pentestprojects/{pid}/notes/"),
        json!({"title": "n", "text": format!("![](/images/name/{})", names[1])}),
    )
    .await;
    // Everything but "fresh" is older than the grace period.
    axiom_db::sqlx::query(
        "UPDATE stored_files SET created = now() - interval '3 days' WHERE owner_id = $1::uuid AND kind = 'image'",
    )
    .bind(&pid)
    .execute(&ctx.db.pool)
    .await
    .unwrap();
    let (_, images) = c
        .get(&format!("/api/v1/pentestprojects/{pid}/images/"))
        .await;
    let fresh_id = images
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["name"] == names[3].as_str())
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    axiom_db::sqlx::query("UPDATE stored_files SET created = now() WHERE id = $1::uuid")
        .bind(&fresh_id)
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    let summary = axiom_core::tasks::run_task(&ctx, "cleanup_unreferenced_files")
        .await
        .unwrap();
    assert!(summary.contains("removed"), "{summary}");
    for (i, expected) in [
        StatusCode::OK,
        StatusCode::OK,
        StatusCode::NOT_FOUND,
        StatusCode::OK,
    ]
    .into_iter()
    .enumerate()
    {
        let (s, _, _) = c
            .raw(
                Method::GET,
                &format!("/api/v1/pentestprojects/{pid}/images/name/{}", names[i]),
                None,
            )
            .await;
        assert_eq!(s, expected, "{}", names[i]);
    }
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn utilities_without_servers() {
    let Some(mut ctx) = context().await else {
        return;
    };
    let mut settings = (*ctx.settings).clone();
    settings.spellcheck_url = None;
    settings.backup_key = None;
    ctx.settings = Arc::new(settings);
    let (mut a, _) = admin(&ctx).await;
    let (mut u, _) = plain_user(&ctx, false).await;
    let (s, body) = u
        .post(
            "/api/v1/utils/spellcheck/",
            json!({"language": "en-US", "data": {"annotation": [{"text": "x"}]}}),
        )
        .await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "spellcheck_unavailable");
    let (_, cwes) = u.get("/api/v1/utils/cwes/").await;
    let first = &cwes[0];
    assert!(first["id"].is_u64() && first["name"].is_string() && first.get("parent").is_some());
    assert_eq!(
        u.get("/api/v1/utils/backup/").await.0,
        StatusCode::FORBIDDEN
    );
    let (s, status) = a.get("/api/v1/utils/backup/").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(status["configured"], false);
    let (s, _) = a
        .post(
            "/api/v1/utils/backup/",
            json!({"key": "a-key-that-is-long-enough-123"}),
        )
        .await;
    assert_eq!(
        s,
        StatusCode::BAD_REQUEST,
        "backups are off without BACKUP_KEY"
    );
    let (s, logs) = a.get("/api/v1/utils/backuplogs/").await;
    assert_eq!(s, StatusCode::OK);
    assert!(logs["results"].is_array());
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn imported_texts_get_the_line_breaks_of_the_editor() {
    let Some(ctx) = context().await else { return };
    let mut c = admin_mode(&ctx).await;
    let id = Uuid::new_v4();
    let design = minimal_design(Uuid::new_v4(), "D");
    let mut project = project_object(id, "Breaks", design, Uuid::new_v4());
    project["findings"][0]["data"]["description"] = json!("a\r\nb");
    project["notes"] = json!([{"id": Uuid::new_v4(), "title": "N", "text": "c\r\nd"}]);
    let mut w = axiom_core::import_export::ArchiveWriter::start();
    w.add_json(id, project).await;
    let archive = w.finish().await.unwrap();
    let file = Some(("file", "p.tar.gz", archive.as_slice()));
    let (s, body) = c
        .post_multipart("/api/v1/pentestprojects/import/", &[], file)
        .await;
    assert_eq!(s, StatusCode::CREATED, "{body}");
    let base = format!(
        "/api/v1/pentestprojects/{}",
        body[0]["id"].as_str().unwrap()
    );
    let (_, findings) = c.get(&format!("{base}/findings/")).await;
    assert_eq!(findings[0]["data"]["description"], "a\nb");
    let (_, notes) = c.get(&format!("{base}/notes/")).await;
    assert_eq!(notes[0]["text"], "c\nd");
}
