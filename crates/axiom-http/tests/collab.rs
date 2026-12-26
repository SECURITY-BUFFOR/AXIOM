//! Realtime collaboration end-to-end: a real server, two websocket clients, PostgreSQL (and Redis
//! when `REDIS_URL` is set).
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test collab -- --include-ignored`.

#![allow(clippy::result_large_err)]

mod common;

use axiom_ot::ChangeSet;
use http::StatusCode;
use serde_json::json;

use common::*;

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn two_clients_edit_concurrently() {
    let Some(ctx) = context().await else { return };
    let addr = spawn_server(ctx.clone()).await;
    let origin = format!("http://{addr}");

    let (admin_name, admin_pw) = create_user(&ctx, true).await;
    let (b_name, b_pw) = create_user(&ctx, false).await;
    let (c_name, c_pw) = create_user(&ctx, false).await;
    let mut a = Client::new(ctx.clone());
    for _ in 0..2 {
        let (s, _) = a
            .post(
                "/api/v1/auth/login/",
                json!({"username": &admin_name, "password": &admin_pw}),
            )
            .await;
        assert_eq!(s, StatusCode::OK);
    }
    assert_eq!(
        a.post("/api/v1/pentestusers/self/admin/enable/", json!({}))
            .await
            .0,
        StatusCode::OK
    );
    let mut b = login(&ctx, &b_name, &b_pw).await;
    let mut outsider = login(&ctx, &c_name, &c_pw).await;
    let (_, a_self) = a.get("/api/v1/pentestusers/self/").await;
    let (_, b_self) = b.get("/api/v1/pentestusers/self/").await;

    let (s, design) = a
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "Collab Design", "scope": "global"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{design}");
    let (s, project) = a
        .post(
            "/api/v1/pentestprojects/",
            json!({
                "name": "Collab Project",
                "project_type": design["id"],
                "members": [{"id": a_self["id"], "roles": ["lead"]}, {"id": b_self["id"], "roles": ["pentester"]}],
            }),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{project}");
    let pid = project["id"].as_str().unwrap().to_string();
    let (s, finding) = a
        .post(
            &format!("/api/v1/pentestprojects/{pid}/findings/"),
            json!({"data": {"title": "Finding", "description": "hello"}}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{finding}");
    let fid = finding["id"].as_str().unwrap().to_string();
    let path = format!("findings.{fid}.data.description");

    // Cross-origin handshakes and outsiders are rejected.
    assert!(
        ws_connect(addr, &pid, &a.cookies, "https://evil.example")
            .await
            .is_err()
    );
    assert!(
        ws_connect(addr, &pid, &outsider.cookies, &origin)
            .await
            .is_err()
    );
    let (s, _) = outsider
        .get(&format!(
            "/api/ws/pentestprojects/{pid}/reporting/fallback/"
        ))
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // Both connect and get a snapshot.
    let mut wa = ws_connect(addr, &pid, &a.cookies, &origin)
        .await
        .expect("A connects");
    let init_a = recv_until(&mut wa, "init A", |v| is_type(v, "collab.init")).await;
    assert_eq!(
        init_a["data"]["findings"][&fid]["data"]["description"],
        "hello"
    );
    assert_eq!(init_a["permissions"]["write"], true);
    let mut wb = ws_connect(addr, &pid, &b.cookies, &origin)
        .await
        .expect("B connects");
    let init_b = recv_until(&mut wb, "init B", |v| is_type(v, "collab.init")).await;
    let b_client = init_b["client_id"].as_str().unwrap().to_string();
    // Everyone (including the newcomer) hears about the connection.
    let connect = recv_until(&mut wa, "B connect", |v| {
        is_type(v, "collab.connect") && v["client_id"] == b_client.as_str()
    })
    .await;
    assert_eq!(connect["client"]["user"]["id"], b_self["id"]);
    let version = init_a["version"].as_f64().unwrap();

    // Ping keeps the connection alive.
    send(&mut wa, json!({"type": "ping"})).await;
    recv_until(&mut wa, "pong", |v| is_type(v, "ping")).await;

    // A comment anchored on "ello" (offsets 1..5).
    send(
        &mut wa,
        json!({"type": "collab.create", "path": "comments", "version": version,
               "value": {"path": &path, "text_range": {"from": 1, "to": 5}, "text": "Typo?"}}),
    )
    .await;
    let created = recv_until(&mut wb, "comment create", |v| is_type(v, "collab.create")).await;
    assert!(created["path"].as_str().unwrap().starts_with("comments."));
    assert_eq!(created["value"]["text_original"], "ello");
    let comment_id = created["value"]["id"].as_str().unwrap().to_string();

    // Concurrent edits against the same base version.
    send(
        &mut wa,
        json!({"type": "collab.update_text", "path": &path, "version": version,
               "updates": [{"changes": [5, [0, " world"]]}],
               "selection": {"ranges": [{"anchor": 11, "head": 11}], "main": 0}}),
    )
    .await;
    send(
        &mut wb,
        json!({"type": "collab.update_text", "path": &path, "version": version,
               "updates": [{"changes": [[0, ">> "], 5]}]}),
    )
    .await;

    // Each client sees both text events; applying them in order gives the stored text.
    let mut texts = Vec::new();
    for ws in [&mut wa, &mut wb] {
        let mut doc = "hello".to_string();
        let mut seen = 0;
        let mut last_version = 0.0;
        while seen < 2 {
            let ev = recv_until(ws, "text update", |v| is_type(v, "collab.update_text")).await;
            assert_eq!(ev["path"], path);
            let v = ev["version"].as_f64().unwrap();
            assert!(v > last_version, "versions must increase");
            last_version = v;
            for u in ev["updates"].as_array().unwrap() {
                doc = ChangeSet::from_json(&u["changes"])
                    .unwrap()
                    .apply_str(&doc)
                    .unwrap();
            }
            seen += 1;
        }
        texts.push(doc);
    }
    assert_eq!(texts[0], texts[1]);
    let (_, f) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/findings/{fid}/"))
        .await;
    let stored = f["data"]["description"].as_str().unwrap().to_string();
    assert_eq!(stored, texts[0]);
    assert!(
        stored.contains(">> ") && stored.contains(" world"),
        "{stored}"
    );

    // The comment range followed the text.
    let (_, comments) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/comments/"))
        .await;
    let c = comments
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == comment_id.as_str())
        .unwrap();
    let (from, to) = (
        c["text_range"]["from"].as_u64().unwrap() as usize,
        c["text_range"]["to"].as_u64().unwrap() as usize,
    );
    assert_eq!(&stored[from..to], "ello", "{c}");

    // Resending an update that was already applied is ignored.
    send(
        &mut wa,
        json!({"type": "collab.update_text", "path": &path, "version": version,
               "updates": [{"changes": [5, [0, " world"]]}]}),
    )
    .await;
    // Followed by a key update; nothing may arrive in between.
    send(&mut wb, json!({"type": "collab.update_key", "path": format!("findings.{fid}.status"), "value": "ready-for-review"})).await;
    let next = recv_until(&mut wa, "status", |v| !is_type(v, "collab.awareness")).await;
    assert!(is_type(&next, "collab.update_key"), "unexpected {next}");
    assert_eq!(next["value"], "ready-for-review");
    let (_, f) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/findings/{fid}/"))
        .await;
    assert_eq!(f["data"]["description"].as_str().unwrap(), stored);

    // Invalid paths produce an error message, not a disconnect.
    send(&mut wb, json!({"type": "collab.update_text", "path": format!("findings.{fid}.data.nope"), "version": version, "updates": [{"changes": [1]}]})).await;
    let err = recv_until(&mut wb, "error", |v| is_type(v, "error")).await;
    assert!(
        err["message"].as_str().unwrap().contains("Invalid path"),
        "{err}"
    );

    // A REST edit reaches live editors as a text update without a client id.
    let new_text = format!("{stored}\n\nMore.");
    let (s, _) = a
        .patch(
            &format!("/api/v1/pentestprojects/{pid}/findings/{fid}/"),
            json!({"data": {"description": &new_text}}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let ev = recv_until(&mut wb, "REST text", |v| {
        is_type(v, "collab.update_text") && v["client_id"].is_null()
    })
    .await;
    let doc = ChangeSet::from_json(&ev["updates"][0]["changes"])
        .unwrap()
        .apply_str(&stored)
        .unwrap();
    assert_eq!(doc, new_text);

    // HTTP fallback: client ids must belong to the caller; events since a version are returned.
    let (s, _) = b
        .post(
            &format!("/api/ws/pentestprojects/{pid}/reporting/fallback/"),
            json!({"version": version, "client_id": "someone-else/abc", "messages": []}),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, poll) = b
        .post(
            &format!("/api/ws/pentestprojects/{pid}/reporting/fallback/"),
            json!({"version": version, "client_id": b_client, "messages": [
                {"type": "collab.update_key", "path": format!("findings.{fid}.data.title"), "value": "Renamed", "version": version}
            ]}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{poll}");
    let msgs = poll["messages"].as_array().unwrap();
    assert!(
        msgs.iter()
            .filter(|m| is_type(m, "collab.update_text"))
            .count()
            >= 3
    );
    assert!(
        msgs.iter()
            .any(|m| m["path"] == format!("findings.{fid}.data.title") && m["value"] == "Renamed")
    );
    assert!(poll["version"].as_f64().unwrap() > version);
    assert!(poll["clients"].as_array().unwrap().len() >= 2);
    recv_until(&mut wa, "fallback title", |v| {
        v["path"] == format!("findings.{fid}.data.title")
    })
    .await;

    // Losing write access: the project goes read-only and B's next write closes the socket.
    let (s, _) = a
        .patch(
            &format!("/api/v1/pentestprojects/{pid}/readonly/"),
            json!({"readonly": true}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    recv_until(&mut wb, "readonly", |v| v["path"] == "project.readonly").await;
    send(&mut wb, json!({"type": "collab.update_text", "path": &path, "version": version, "updates": [{"changes": [[0, "x"], 1]}]})).await;
    loop {
        match recv(&mut wb).await {
            Ok(_) => continue,
            Err(code) => {
                assert_eq!(code, Some(4443));
                break;
            }
        }
    }
    // A sees B leave.
    let dc = recv_until(&mut wa, "B disconnect", |v| is_type(v, "collab.disconnect")).await;
    assert_eq!(dc["client_id"], b_client);
}
