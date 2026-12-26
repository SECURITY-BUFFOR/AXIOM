//! Notes, personal notes, share links and drawings end-to-end (real server, PostgreSQL).
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test notes -- --include-ignored`.

#![allow(clippy::result_large_err)]

mod common;

use http::{Method, StatusCode};
use serde_json::{Value, json};

use common::*;

fn tomorrow() -> String {
    (chrono::Utc::now().date_naive() + chrono::Days::new(1)).to_string()
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn notes_sharing_and_drawings() {
    let Some(ctx) = context().await else { return };
    let addr = spawn_server(ctx.clone()).await;
    let origin = format!("http://{addr}");

    let (admin_name, admin_pw) = create_user(&ctx, true).await;
    let (other_name, other_pw) = create_user(&ctx, false).await;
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
    let mut other = login(&ctx, &other_name, &other_pw).await;

    let (_, design) = a
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "Notes Design", "scope": "global"}),
        )
        .await;
    let (s, project) = a
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "Notes Project", "project_type": design["id"]}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{project}");
    let pid = project["id"].as_str().unwrap().to_string();
    let notes = format!("/api/v1/pentestprojects/{pid}/notes");

    // ---- tree CRUD ----
    let (s, recon) = a
        .post(
            &format!("{notes}/"),
            json!({"title": "Recon", "text": "Scope notes"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{recon}");
    let recon_id = recon["id"].as_str().unwrap().to_string();
    assert_eq!(recon["parent"], Value::Null);
    let (_, ports) = a
        .post(
            &format!("{notes}/"),
            json!({"title": "Ports", "parent": recon_id, "checked": false}),
        )
        .await;
    let ports_id = ports["id"].as_str().unwrap().to_string();
    assert_eq!(ports["parent"], recon_id.as_str());
    let (_, hosts) = a
        .post(
            &format!("{notes}/"),
            json!({"title": "Hosts", "parent": recon_id, "order": 1}),
        )
        .await;
    let hosts_id = hosts["id"].as_str().unwrap().to_string();
    let (_, secret) = a
        .post(
            &format!("{notes}/"),
            json!({"title": "Internal", "text": "not shared"}),
        )
        .await;
    let secret_id = secret["id"].as_str().unwrap().to_string();
    let (_, list) = a.get(&format!("{notes}/")).await;
    let order_of = |list: &Value, id: &str| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == id)
            .unwrap()["order"]
            .as_i64()
            .unwrap()
    };
    assert!(
        order_of(&list, &hosts_id) < order_of(&list, &ports_id),
        "inserting at order 1 shifts siblings"
    );
    let (s, _) = a
        .post(
            &format!("{notes}/"),
            json!({"title": "x", "parent": "00000000-0000-0000-0000-000000000000"}),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // Sorting: cycles are rejected, moves are applied.
    let (s, _) = a
        .post(
            &format!("{notes}/sort/"),
            json!([{"id": recon_id, "parent": ports_id, "order": 1}]),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, sorted) = a
        .post(
            &format!("{notes}/sort/"),
            json!([{"id": hosts_id, "parent": null, "order": 5}]),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{sorted}");
    assert!(
        sorted
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["id"] == hosts_id.as_str() && n["parent"].is_null())
    );
    let (s, _) = a
        .post(
            &format!("{notes}/sort/"),
            json!([{"id": hosts_id, "parent": recon_id, "order": 1}]),
        )
        .await;
    assert_eq!(s, StatusCode::OK);

    // Copy duplicates the subtree; delete removes it again.
    let (s, copy) = a
        .post(&format!("{notes}/{recon_id}/copy/"), json!({}))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{copy}");
    let (_, list) = a.get(&format!("{notes}/")).await;
    let copies = list
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["parent"] == copy["id"])
        .count();
    assert_eq!(copies, 2);
    assert_eq!(
        a.delete(&format!("{notes}/{}/", copy["id"].as_str().unwrap()))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let (_, list) = a.get(&format!("{notes}/")).await;
    assert_eq!(
        list.as_array().unwrap().len(),
        4 + project_default_notes(&list)
    );

    // Non-members see nothing.
    assert_eq!(
        other.get(&format!("{notes}/")).await.0,
        StatusCode::NOT_FOUND
    );

    // ---- personal notes ----
    let (s, mine) = other
        .post(
            "/api/v1/pentestusers/self/notes/",
            json!({"title": "Todo", "text": "- [ ] report"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{mine}");
    assert!(mine.get("assignee").is_none());
    let (s, mine2) = other
        .patch(
            &format!(
                "/api/v1/pentestusers/self/notes/{}/",
                mine["id"].as_str().unwrap()
            ),
            json!({"checked": true, "icon_emoji": "📝"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{mine2}");
    assert_eq!(mine2["checked"], true);
    let (_, theirs) = a.get("/api/v1/pentestusers/self/notes/").await;
    assert!(
        !theirs
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["id"] == mine["id"])
    );

    // ---- share link with password and file allowlist ----
    let (s, img) = a
        .post_multipart(
            &format!("/api/v1/pentestprojects/{pid}/upload/"),
            &[],
            Some(("file", "shot.png", &tiny_png())),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{img}");
    let img_name = img["name"].as_str().unwrap().to_string();
    a.patch(
        &format!("{notes}/{recon_id}/"),
        json!({"text": format!("Scope notes\n\n![shot](/images/name/{img_name})")}),
    )
    .await;
    let (s, share) = a
        .post(&format!("{notes}/{recon_id}/shareinfos/"), json!({"expire_date": tomorrow(), "password": "open-sesame", "permissions_write": true}))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{share}");
    let sid = share["id"].as_str().unwrap().to_string();
    assert!(share["pending_file_ids"].as_array().unwrap().is_empty());
    let (_, list) = a.get(&format!("{notes}/")).await;
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .any(|n| n["id"] == recon_id.as_str() && n["is_shared"] == true)
    );

    let public = format!("/api/public/shareinfos/{sid}");
    let mut anon = Client::new(ctx.clone());
    let (s, info) = anon.get(&format!("{public}/")).await;
    assert_eq!(s, StatusCode::OK, "{info}");
    assert_eq!(info["password_required"], true);
    assert_eq!(info["password_verified"], false);
    assert_eq!(info["note_id"], recon_id.as_str());
    assert_eq!(
        anon.get(&format!("{public}/notes/")).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        anon.post(&format!("{public}/auth/"), json!({"password": "wrong"}))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let (s, info) = anon
        .post(
            &format!("{public}/auth/"),
            json!({"password": "open-sesame"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{info}");
    assert_eq!(info["password_verified"], true);
    assert_eq!(info["permissions_write"], true);

    // Only the shared subtree is visible; the root looks like a top-level note.
    let (s, shared) = anon.get(&format!("{public}/notes/")).await;
    assert_eq!(s, StatusCode::OK, "{shared}");
    let ids: Vec<&str> = shared
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), 3, "{shared}");
    assert!(
        ids.contains(&recon_id.as_str())
            && ids.contains(&ports_id.as_str())
            && ids.contains(&hosts_id.as_str())
    );
    assert!(!ids.contains(&secret_id.as_str()));
    assert!(
        shared
            .as_array()
            .unwrap()
            .iter()
            .all(|n| n.get("assignee").is_none())
    );
    assert_eq!(
        anon.get(&format!("{public}/notes/{secret_id}/")).await.0,
        StatusCode::NOT_FOUND
    );

    // Referenced files at share time are allowed; others are not.
    let (s, _, _) = anon
        .raw(
            Method::GET,
            &format!("{public}/notes/images/name/{img_name}"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK);

    // Shared root keeps title and cannot be deleted; children can be edited.
    assert_eq!(
        anon.patch(
            &format!("{public}/notes/{recon_id}/"),
            json!({"title": "Hacked"})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        anon.delete(&format!("{public}/notes/{recon_id}/")).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        anon.post(
            &format!("{public}/notes/"),
            json!({"title": "Outside", "parent": secret_id})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let (s, child) = anon
        .post(
            &format!("{public}/notes/"),
            json!({"title": "From client", "parent": ports_id}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{child}");

    // A newly referenced project image waits for approval.
    let (_, img2) = a
        .post_multipart(
            &format!("/api/v1/pentestprojects/{pid}/upload/"),
            &[],
            Some(("file", "other.png", &tiny_png())),
        )
        .await;
    let img2_name = img2["name"].as_str().unwrap().to_string();
    let (s, _) = anon
        .patch(
            &format!("{public}/notes/{ports_id}/"),
            json!({"text": format!("![x](/images/name/{img2_name})")}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = anon
        .raw(
            Method::GET,
            &format!("{public}/notes/images/name/{img2_name}"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND, "pending files are not served");
    let (_, share) = a
        .get(&format!("{notes}/{recon_id}/shareinfos/{sid}/"))
        .await;
    assert_eq!(share["pending_file_ids"], json!([img2["id"]]));
    assert_eq!(share["pending_files"][0]["name"], img2_name.as_str());
    let (_, list) = a.get(&format!("{notes}/")).await;
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .any(|n| n["id"] == recon_id.as_str() && n["has_pending_share_files"] == true)
    );
    let (s, share) = a
        .post(
            &format!("{notes}/{recon_id}/shareinfos/{sid}/approve-pending-files/"),
            json!({"file_ids": [img2["id"]]}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{share}");
    assert!(share["pending_file_ids"].as_array().unwrap().is_empty());
    let (s, _, _) = anon
        .raw(
            Method::GET,
            &format!("{public}/notes/images/name/{img2_name}"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK);

    // Uploads through a writable link are allowed at once.
    let (s, up) = anon
        .post_multipart(
            &format!("{public}/notes/upload/"),
            &[],
            Some(("file", "client.png", &tiny_png())),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{up}");
    let (s, _, _) = anon
        .raw(
            Method::GET,
            &format!("{public}/notes{}", up["resource"].as_str().unwrap()),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK);

    // ---- live updates through the share link ----
    let mut ws = ws_connect_path(
        addr,
        &format!("/api/public/ws/shareinfos/{sid}/notes/"),
        &anon.cookies,
        &origin,
    )
    .await;
    let init = recv_until(&mut ws, "init", |v| is_type(v, "collab.init")).await;
    assert_eq!(init["permissions"]["write"], true);
    assert_eq!(init["data"]["notes"].as_object().unwrap().len(), 4);
    assert!(init["data"]["notes"].get(&secret_id).is_none());
    assert!(
        init["client_id"]
            .as_str()
            .unwrap()
            .starts_with("anonymous/")
    );
    // An edit outside the subtree is not delivered; the next edit inside is.
    a.patch(
        &format!("{notes}/{secret_id}/"),
        json!({"text": "still not shared"}),
    )
    .await;
    a.patch(&format!("{notes}/{hosts_id}/"), json!({"text": "10.0.0.1"}))
        .await;
    let ev = recv_until(&mut ws, "subtree update", |v| {
        is_type(v, "collab.update_text")
    })
    .await;
    assert_eq!(ev["path"], format!("notes.{hosts_id}.text"));
    // Writing through the socket.
    let version = ev["version"].as_f64().unwrap();
    send(&mut ws, json!({"type": "collab.update_text", "path": format!("notes.{hosts_id}.text"), "version": version, "updates": [{"changes": [8, [0, "\n10.0.0.2"]]}]})).await;
    recv_until(&mut ws, "own update", |v| {
        is_type(v, "collab.update_text") && v["client_id"] == init["client_id"]
    })
    .await;
    let (_, h) = a.get(&format!("{notes}/{hosts_id}/")).await;
    assert_eq!(h["text"], "10.0.0.1\n10.0.0.2");
    // The root title is locked over the socket too.
    send(&mut ws, json!({"type": "collab.update_key", "path": format!("notes.{recon_id}.title"), "value": "x", "version": version})).await;
    recv_until(&mut ws, "locked root error", |v| is_type(v, "error")).await;

    // Revoking the link ends public access.
    let (s, _) = a
        .patch(
            &format!("{notes}/{recon_id}/shareinfos/{sid}/"),
            json!({"is_revoked": true}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        anon.get(&format!("{public}/")).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        anon.get(&format!("{public}/notes/")).await.0,
        StatusCode::NOT_FOUND
    );

    // Share links are audited: creation, revocation, and the lock after too many wrong
    // passwords (no actor, the link is revoked).
    let (s, locked) = a
        .post(
            &format!("{notes}/{recon_id}/shareinfos/"),
            json!({"expire_date": tomorrow(), "password": "pw-to-guess"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{locked}");
    let locked_id = locked["id"].as_str().unwrap().to_string();
    let mut guesser = Client::new(ctx.clone());
    for _ in 0..axiom_core::shares::MAX_PASSWORD_FAILURES {
        guesser
            .post(
                &format!("/api/public/shareinfos/{locked_id}/auth/"),
                json!({"password": "nope"}),
            )
            .await;
    }
    assert_eq!(
        guesser
            .get(&format!("/api/public/shareinfos/{locked_id}/"))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let (s, audit) = a.get("/api/v1/utils/auditlog/?type=share").await;
    assert_eq!(s, StatusCode::OK, "{audit}");
    let entries = audit["results"].as_array().unwrap();
    let has = |code: &str, id: &str| {
        entries
            .iter()
            .any(|e| e["type"] == code && e["subject"]["id"] == id)
    };
    assert!(has("share.link.created", &sid), "{audit}");
    assert!(has("share.link.revoked", &sid), "{audit}");
    assert!(has("share.link.created", &locked_id), "{audit}");
    let lock = entries
        .iter()
        .find(|e| e["type"] == "share.link.locked" && e["subject"]["id"] == locked_id.as_str())
        .unwrap_or_else(|| panic!("{audit}"));
    assert!(lock["actor"].is_null());
    assert_eq!(lock["data"]["password_protected"], true);
    assert!(
        !audit.to_string().contains("pw-to-guess"),
        "no secrets in the log"
    );

    // ---- project notes socket and drawings ----
    let mut wn = ws_connect_path(
        addr,
        &format!("/api/ws/pentestprojects/{pid}/notes/"),
        &a.cookies,
        &origin,
    )
    .await;
    let init = recv_until(&mut wn, "notes init", |v| is_type(v, "collab.init")).await;
    assert!(init["data"]["notes"].get(&secret_id).is_some());
    let (s, drawing) = a
        .post(
            &format!("{notes}/"),
            json!({"title": "Network", "type": "excalidraw", "excalidraw_data": {"elements": []}}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{drawing}");
    let did = drawing["id"].as_str().unwrap().to_string();
    let created = recv_until(&mut wn, "create", |v| is_type(v, "collab.create")).await;
    assert_eq!(created["path"], format!("notes.{did}"));
    recv_until(&mut wn, "sort", |v| is_type(v, "collab.sort")).await;

    let draw_path = format!("/api/ws/pentestprojects/{pid}/notes/{did}/excalidraw/");
    let mut d1 = ws_connect_path(addr, &draw_path, &a.cookies, &origin).await;
    let mut d2 = ws_connect_path(addr, &draw_path, &a.cookies, &origin).await;
    recv_until(&mut d1, "d1 init", |v| is_type(v, "collab.init")).await;
    let i2 = recv_until(&mut d2, "d2 init", |v| is_type(v, "collab.init")).await;
    assert_eq!(i2["elements"], json!([]));
    let rect = |version: i64, x: i64| json!({"id": "r1", "type": "rectangle", "x": x, "y": 0, "version": version, "versionNonce": 7});
    send(
        &mut d1,
        json!({"type": "collab.update_excalidraw", "elements": [rect(2, 10)]}),
    )
    .await;
    let ev = recv_until(&mut d2, "drawing update", |v| {
        is_type(v, "collab.update_excalidraw")
    })
    .await;
    assert_eq!(ev["elements"][0]["x"], 10);
    // An older version of the element loses.
    send(
        &mut d2,
        json!({"type": "collab.update_excalidraw", "elements": [rect(1, 99)]}),
    )
    .await;
    send(
        &mut d2,
        json!({"type": "collab.update_excalidraw", "elements": [rect(3, 30)]}),
    )
    .await;
    let ev = recv_until(&mut d1, "newer drawing update", |v| {
        is_type(v, "collab.update_excalidraw") && v["elements"][0]["version"] == 3
    })
    .await;
    assert_eq!(ev["elements"][0]["x"], 30);
    let (_, stored) = a.get(&format!("{notes}/{did}/excalidraw/")).await;
    assert_eq!(stored["elements"], json!([rect(3, 30)]));

    // ---- PDF export (only when the renderer is available) ----
    let bundle = ctx.settings.pdf_render_script_path.exists();
    let chromium = std::path::Path::new(&ctx.settings.chromium_executable).exists();
    if bundle && chromium {
        let (s, body, headers) = a
            .raw(
                Method::POST,
                &format!("{notes}/{recon_id}/export-pdf/"),
                Some(json!({})),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        assert_eq!(headers["content-type"], "application/pdf");
        assert!(body.starts_with(b"%PDF"));
        assert!(
            headers["content-disposition"]
                .to_str()
                .unwrap()
                .contains("Recon.pdf")
        );
    }
}

/// Notes the design created with the project (default notes).
fn project_default_notes(list: &Value) -> usize {
    list.as_array()
        .unwrap()
        .iter()
        .filter(|n| {
            !["Recon", "Ports", "Hosts", "Internal"].contains(&n["title"].as_str().unwrap_or(""))
        })
        .count()
}
