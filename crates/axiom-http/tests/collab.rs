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

/// A comment belongs to a passage of a text, and to the entry of a list the text is in.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn comments_stay_with_their_text() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let addr = spawn_server(ctx.clone()).await;
    let mut a = admin_mode(&ctx).await;
    let design = json!({"name": "Design", "scope": "global"});
    let (_, design) = a.post("/api/v1/projecttypes/", design).await;
    let project = json!({"name": "Project", "project_type": design["id"], "members": []});
    let (s, project) = a.post("/api/v1/pentestprojects/", project).await;
    assert_eq!(s, StatusCode::CREATED, "{project}");
    let pid = project["id"].as_str().unwrap().to_string();
    let base = format!("/api/v1/pentestprojects/{pid}");
    let list = json!(["first entry", "the second entry", "third"]);
    let finding = json!({"data": {"title": "Finding", "references": list}});
    let (s, finding) = a.post(&format!("{base}/findings/"), finding).await;
    assert_eq!(s, StatusCode::CREATED, "{finding}");
    let finding = finding["id"].as_str().unwrap().to_string();
    let field = format!("findings.{finding}.data.references");

    // A passage that is not there (any more) when the comment arrives.
    let mut ids = Vec::new();
    for (entry, range) in [(0, [0, 5]), (1, [4, 10]), (2, [0, 5]), (2, [0, 50])] {
        let range = json!({"from": range[0], "to": range[1]});
        let c = json!({"path": format!("{field}.[{entry}]"), "text": "?", "text_range": range});
        let (s, c) = a.post(&format!("{base}/comments/"), c).await;
        assert_eq!(s, StatusCode::CREATED, "{c}");
        ids.push(c["id"].as_str().unwrap().to_string());
    }
    let places = async |a: &mut Client| {
        let mut out = Vec::new();
        for id in &ids {
            let (_, c) = a.get(&format!("{base}/comments/{id}/")).await;
            let place = c["path"].as_str().unwrap().strip_prefix(&field).unwrap();
            let end = c["text_range"]["to"].as_u64();
            out.push((place.to_string(), end));
        }
        out
    };
    let at = |place: &str, end: Option<u64>| (place.to_string(), end);
    assert_eq!(
        places(&mut a).await,
        [
            at(".[0]", Some(5)),
            at(".[1]", Some(10)),
            at(".[2]", Some(5)),
            at(".[2]", None)
        ]
    );

    // The first entry is removed, as in the web app.
    let path = format!("/api/ws/pentestprojects/{pid}/reporting/");
    let origin = format!("http://{addr}");
    let mut ws = ws_connect_path(addr, &path, &a.cookies, &origin).await;
    recv_until(&mut ws, "init", |v| is_type(v, "collab.init")).await;
    let sort = json!([{"id": 0, "order": null}, {"id": 1, "order": 0}, {"id": 2, "order": 1}]);
    let rest = json!(["the second entry", "third"]);
    let remove = json!({"type": "collab.update_key", "path": field, "value": rest, "sort": sort});
    send(&mut ws, remove).await;
    recv_until(&mut ws, "removed", |v| is_type(v, "collab.update_key")).await;
    assert_eq!(
        places(&mut a).await,
        [
            at("", None),
            at(".[0]", Some(10)),
            at(".[1]", Some(5)),
            at(".[1]", None)
        ]
    );

    // Another program writes shorter texts.
    let shorter = json!({"data": {"references": ["the", "third"]}});
    let (s, v) = a
        .patch(&format!("{base}/findings/{finding}/"), shorter)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        places(&mut a).await,
        [
            at("", None),
            at(".[0]", None),
            at(".[1]", Some(5)),
            at(".[1]", None)
        ]
    );
}

/// Whoever connects later hears where everybody's cursors are. Old places would be behind the end
/// of a text that others made shorter.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn cursors_move_with_the_text() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let addr = spawn_server(ctx.clone()).await;
    let origin = format!("http://{addr}");
    let (name, password) = create_user(&ctx, false).await;
    let mut a = login(&ctx, &name, &password).await;
    let notes = "/api/v1/pentestusers/self/notes/";
    let note = json!({"title": "Note", "text": "hello world"});
    let (s, note) = a.post(notes, note).await;
    assert_eq!(s, StatusCode::CREATED, "{note}");
    let text = format!("notes.{}.text", note["id"].as_str().unwrap());
    let path = "/api/ws/pentestusers/self/notes/";
    let connect = async || {
        let mut ws = ws_connect_path(addr, path, &a.cookies, &origin).await;
        let init = recv_until(&mut ws, "init", |v| is_type(v, "collab.init")).await;
        (ws, init)
    };
    let at = |pos: u32| json!({"ranges": [{"anchor": pos, "head": pos}], "main": 0});
    let awareness = |v: &serde_json::Value| is_type(v, "collab.awareness");
    let (mut reader, _) = connect().await;
    let (mut writer, init) = connect().await;
    let mut version = init["version"].clone();
    let here = json!({"type": "collab.awareness", "path": text, "selection": at(11)});
    send(&mut reader, here).await;
    recv_until(&mut writer, "cursor", awareness).await;

    for (changes, place) in [(json!([[6], 5]), Some(5)), (json!([[0, "ab"], 5]), Some(7))] {
        let update = json!({"type": "collab.update_text", "path": text, "version": version, "updates": [{"changes": changes}]});
        send(&mut writer, update).await;
        let changed = |v: &serde_json::Value| is_type(v, "collab.update_text");
        version = recv_until(&mut writer, "text", changed).await["version"].clone();
        recv_until(&mut reader, "text", changed).await;
        let (mut later, _) = connect().await;
        let heard = recv_until(&mut later, "cursor", awareness).await;
        assert_eq!(heard["selection"], place.map_or(json!(null), at));
    }
    // It is no place in a text.
    let wrong = json!({"type": "collab.awareness", "path": text, "selection": {"a": 1}});
    send(&mut reader, wrong).await;
    recv_until(&mut reader, "refused", |v| is_type(v, "error")).await;
}

/// Who writes holds a connection to the database, and needs another one for what is read then.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs DATABASE_URL"]
async fn many_can_write_and_connect_with_few_connections_to_the_database() {
    let Some(ctx) = own_context(|s| s.database_pool_max = 2).await else {
        return;
    };
    let addr = spawn_server(ctx.clone()).await;
    let origin = format!("http://{addr}");
    let mut all = Vec::new();
    for n in 0..6 {
        let mut c = admin_mode(&ctx).await;
        let project = new_project(&mut c, &format!("Busy {n}")).await;
        all.push((c, project));
    }
    let origin = origin.as_str();
    let work = all.iter_mut().map(|(c, project)| async move {
        let notes = format!("/api/v1/pentestprojects/{project}/notes/");
        for n in 0..5 {
            let (s, note) = c.post(&notes, json!({"title": n.to_string()})).await;
            assert_eq!(s, StatusCode::CREATED, "{note}");
            let ws = ws_connect(addr, project, &c.cookies, origin).await;
            let first = recv(&mut ws.unwrap()).await.unwrap();
            assert_eq!(first["type"], "collab.init");
        }
    });
    let work = futures_util::future::join_all(work);
    let done = tokio::time::timeout(std::time::Duration::from_secs(20), work).await;
    assert!(done.is_ok(), "they wait for each other");
}

/// The editor counts a line break as one character. With two, positions would not fit.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn texts_from_any_client_get_the_line_breaks_of_the_editor() {
    let Some(ctx) = context().await else { return };
    let addr = spawn_server(ctx.clone()).await;
    let mut a = admin_mode(&ctx).await;
    let project = new_project(&mut a, "Breaks").await;
    let findings = format!("/api/v1/pentestprojects/{project}/findings/");
    let (_, finding) = a.post(&findings, json!({"data": {"title": "F"}})).await;
    let path = format!("findings.{}.data.title", finding["id"].as_str().unwrap());
    let origin = format!("http://{addr}");
    let mut ws = ws_connect(addr, &project, &a.cookies, &origin)
        .await
        .unwrap();
    recv_until(&mut ws, "init", |v| is_type(v, "collab.init")).await;
    let update = json!({"type": "collab.update_key", "path": path, "value": "a\r\nb"});
    send(&mut ws, update).await;
    let change = recv_until(&mut ws, "change", |v| is_type(v, "collab.update_key")).await;
    assert_eq!(change["value"], "a\nb");
    let new = json!({"type": "collab.create", "path": "findings", "value": {"data": {"title": "c\r\nd"}}});
    send(&mut ws, new).await;
    let change = recv_until(&mut ws, "finding", |v| is_type(v, "collab.create")).await;
    assert_eq!(change["value"]["data"]["title"], "c\nd");
}
