//! History, notifications, search, periodic tasks and audit log end-to-end.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test lifecycle -- --include-ignored`.

#![allow(clippy::result_large_err)]

mod common;

use http::{Method, StatusCode};
use serde_json::{Value, json};

use common::*;

fn results(v: &Value) -> Vec<Value> {
    v["results"].as_array().cloned().unwrap_or_default()
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn history_notifications_search_tasks() {
    let Some(ctx) = context().await else { return };
    let addr = spawn_server(ctx.clone()).await;
    let origin = format!("http://{addr}");
    let (admin_name, admin_pw) = create_user(&ctx, true).await;
    let (b_name, b_pw) = create_user(&ctx, false).await;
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
    let mut b = login(&ctx, &b_name, &b_pw).await;
    let (_, a_self) = a.get("/api/v1/pentestusers/self/").await;
    let (_, b_self) = b.get("/api/v1/pentestusers/self/").await;
    let b_id = b_self["id"].as_str().unwrap().to_string();

    let (_, design) = a
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "Lifecycle Design", "scope": "global"}),
        )
        .await;
    let marker = format!("zq{}marker", axiom_crypto::hash::random_hex(4));
    let pname = format!("Lifecycle {}", axiom_crypto::hash::random_hex(3));
    let (s, project) = a
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": pname, "project_type": design["id"],
                   "members": [{"id": a_self["id"], "roles": ["lead"]}, {"id": b_id, "roles": ["pentester"]}]}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{project}");
    let pid = project["id"].as_str().unwrap().to_string();
    let findings = format!("/api/v1/pentestprojects/{pid}/findings");

    // B was added as a member.
    let (_, notes) = b.get("/api/v1/pentestusers/self/notifications/").await;
    assert!(
        notes
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["type"] == "member" && n["project"] == pid.as_str()),
        "{notes}"
    );

    // ---- history ----
    let (_, f) = a.post(&format!("{findings}/"), json!({"data": {"title": "Original title", "description": format!("Contains {marker} here")}})).await;
    let fid = f["id"].as_str().unwrap().to_string();
    a.patch(
        &format!("{findings}/{fid}/"),
        json!({"data": {"title": "Edit one"}}),
    )
    .await;
    a.patch(
        &format!("{findings}/{fid}/"),
        json!({"data": {"title": "Edit two"}}),
    )
    .await;
    let (s, tl) = a.get(&format!("{findings}/{fid}/history-timeline/")).await;
    assert_eq!(s, StatusCode::OK, "{tl}");
    let entries = results(&tl);
    assert_eq!(entries.len(), 2, "quick edits by one user merge: {tl}");
    assert_eq!(entries[0]["history_type"], "~");
    assert_eq!(entries[0]["history_title"], "Edit two");
    assert_eq!(entries[1]["history_type"], "+");
    assert_eq!(entries[0]["history_user"]["id"], a_self["id"]);

    // A live edit by another user is a separate entry.
    let mut ws = ws_connect(addr, &pid, &b.cookies, &origin)
        .await
        .expect("B connects");
    let init = recv_until(&mut ws, "init", |v| is_type(v, "collab.init")).await;
    send(&mut ws, json!({"type": "collab.update_key", "path": format!("findings.{fid}.data.title"), "value": "Edited live", "version": init["version"]})).await;
    recv_until(&mut ws, "key update", |v| is_type(v, "collab.update_key")).await;
    let (_, tl) = a.get(&format!("{findings}/{fid}/history-timeline/")).await;
    let entries = results(&tl);
    assert_eq!(entries.len(), 3, "{tl}");
    assert_eq!(entries[0]["history_user"]["id"], b_id.as_str());

    // Point-in-time views.
    let created_at = entries[2]["history_date"].as_str().unwrap().to_string();
    let enc = urlencoding::encode(&created_at).into_owned();
    let (s, old) = a
        .get(&format!(
            "/api/v1/pentestprojects/{pid}/history/{enc}/findings/{fid}/"
        ))
        .await;
    assert_eq!(s, StatusCode::OK, "{old}");
    assert_eq!(old["data"]["title"], "Original title");
    let (s, snap) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/history/{enc}/"))
        .await;
    assert_eq!(s, StatusCode::OK, "{snap}");
    assert_eq!(snap["name"], pname.as_str());
    assert!(
        snap["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["id"] == fid.as_str())
    );
    let (s, _) = a
        .get(&format!(
            "/api/v1/pentestprojects/{pid}/history/2000-01-01/findings/{fid}/"
        ))
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (_, ptl) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/history-timeline/"))
        .await;
    assert!(
        results(&ptl)
            .iter()
            .any(|e| e["history_model"] == "project")
    );

    // ---- notifications ----
    a.patch(&format!("{findings}/{fid}/"), json!({"assignee": b_id}))
        .await;
    a.post(
        &format!("/api/v1/pentestprojects/{pid}/comments/"),
        json!({"path": format!("findings.{fid}.data.description"), "text": format!("@{b_name} please verify")}),
    )
    .await;
    let (_, notes) = b.get("/api/v1/pentestusers/self/notifications/").await;
    let notes = notes.as_array().unwrap().clone();
    let assigned = notes
        .iter()
        .find(|n| n["type"] == "assigned")
        .expect("assigned notification");
    assert!(
        assigned["content"]["link_url"]
            .as_str()
            .unwrap()
            .ends_with(&format!("reporting/findings/{fid}"))
    );
    assert!(notes.iter().any(|n| n["type"] == "mentioned"));
    let (s, n) = b
        .patch(
            &format!(
                "/api/v1/pentestusers/self/notifications/{}/",
                assigned["id"].as_str().unwrap()
            ),
            json!({"read": true}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(n["read"], true);
    b.post(
        "/api/v1/pentestusers/self/notifications/readall/",
        json!({}),
    )
    .await;
    let (_, unread) = b
        .get("/api/v1/pentestusers/self/notifications/?read=false")
        .await;
    assert!(unread.as_array().unwrap().is_empty());
    // Others cannot touch B's notifications.
    assert_eq!(
        a.patch(
            &format!(
                "/api/v1/pentestusers/self/notifications/{}/",
                assigned["id"].as_str().unwrap()
            ),
            json!({"read": false})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );

    // Instance notice for non-superusers only.
    assert_eq!(
        b.get("/api/v1/utils/notifications/custom/").await.0,
        StatusCode::FORBIDDEN
    );
    let title = format!("Maintenance {}", axiom_crypto::hash::random_hex(3));
    let (s, spec) = a.post("/api/v1/utils/notifications/custom/", json!({"title": title, "text": "Tonight", "visible_for_days": 3, "user_conditions": {"is_superuser": false}})).await;
    assert_eq!(s, StatusCode::CREATED, "{spec}");
    let (_, bn) = b.get("/api/v1/pentestusers/self/notifications/").await;
    assert!(
        bn.as_array()
            .unwrap()
            .iter()
            .any(|n| n["content"]["title"] == title.as_str() && !n["visible_until"].is_null())
    );
    let (_, an) = a.get("/api/v1/pentestusers/self/notifications/").await;
    assert!(
        !an.as_array()
            .unwrap()
            .iter()
            .any(|n| n["content"]["title"] == title.as_str())
    );

    // ---- blind search over encrypted content ----
    axiom_core::tasks::run_task(&ctx, "search_index")
        .await
        .unwrap();
    let (_, found) = a
        .get(&format!("/api/v1/pentestprojects/?search={marker}"))
        .await;
    let ids: Vec<&str> = found["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![pid.as_str()], "{found}");
    let (_, found) = a
        .get(&format!(
            "/api/v1/pentestprojects/?search={}",
            marker.to_uppercase()
        ))
        .await;
    assert_eq!(
        found["results"].as_array().unwrap().len(),
        1,
        "search is case-insensitive"
    );
    let (_, none) = a
        .get("/api/v1/pentestprojects/?search=zz-no-such-content-zz")
        .await;
    assert!(none["results"].as_array().unwrap().is_empty());
    let (_, by_name) = a
        .get(&format!(
            "/api/v1/pentestprojects/?search={}",
            urlencoding::encode(&pname)
        ))
        .await;
    assert_eq!(by_name["results"].as_array().unwrap().len(), 1);
    // Members only: B finds it, an outsider would not see it at all (list is permission-filtered).
    let (_, bf) = b
        .get(&format!("/api/v1/pentestprojects/?search={marker}"))
        .await;
    assert_eq!(bf["results"].as_array().unwrap().len(), 1);
    // The index stores no plaintext.
    let tokens: Vec<Vec<u8>> =
        axiom_db::sqlx::query_scalar("SELECT token FROM search_tokens WHERE project_id = $1::uuid")
            .bind(&pid)
            .fetch_all(&ctx.db.pool)
            .await
            .unwrap();
    assert!(!tokens.is_empty() && tokens.iter().all(|t| t.len() == 16));
    // Editing marks the project for re-indexing.
    a.patch(
        &format!("{findings}/{fid}/"),
        json!({"data": {"description": "replaced"}}),
    )
    .await;
    axiom_core::tasks::run_task(&ctx, "search_index")
        .await
        .unwrap();
    let (_, gone) = a
        .get(&format!("/api/v1/pentestprojects/?search={marker}"))
        .await;
    assert!(gone["results"].as_array().unwrap().is_empty());

    // ---- periodic tasks ----
    axiom_db::sqlx::query("DELETE FROM periodic_tasks")
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    let ran = axiom_core::tasks::run_due(&ctx).await;
    assert_eq!(
        ran.len(),
        axiom_core::tasks::PERIODIC_TASKS.len(),
        "{ran:?}"
    );
    assert!(ran.iter().all(|(_, r)| r.is_ok()), "{ran:?}");
    assert!(
        axiom_core::tasks::run_due(&ctx).await.is_empty(),
        "nothing is due right after a run"
    );
    let (s, status) = a.get("/api/v1/utils/periodictasks/").await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        status
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["status"] == "success" && !t["last_success"].is_null()),
        "{status}"
    );
    assert_eq!(
        b.get("/api/v1/utils/periodictasks/").await.0,
        StatusCode::FORBIDDEN
    );
    let (s, _) = a
        .post("/api/v1/utils/periodictasks/clear_sessions/run/", json!({}))
        .await;
    assert_eq!(s, StatusCode::ACCEPTED);
    // No `axiom worker` runs in the tests (even with REDIS_URL set): the run happens in this
    // process instead of staying "running" in a queue nobody reads.
    let mut finished = false;
    for _ in 0..100 {
        let (_, status) = a.get("/api/v1/utils/periodictasks/").await;
        let task = status
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == "clear_sessions")
            .cloned()
            .unwrap();
        if task["status"] == "success" {
            finished = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(finished, "run now must complete without a worker");
    let (s, _) = a
        .post("/api/v1/utils/periodictasks/clear_sessions/run/", json!({}))
        .await;
    assert_eq!(s, StatusCode::ACCEPTED, "a finished task can run again");

    // History thinning keeps one entry per hour for old history.
    let base = "2001-02-03T04:00:00Z";
    for minute in [5, 10, 15] {
        axiom_db::sqlx::query(
            "INSERT INTO history_entries (model, object_id, project_id, history_date, history_type, data)
             SELECT 'finding', $1, $2::uuid, $3::timestamptz + make_interval(mins => $4), '~', data FROM history_entries WHERE object_id = $1 LIMIT 1",
        )
        .bind(&fid)
        .bind(&pid)
        .bind(base)
        .bind(minute)
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    }
    axiom_core::tasks::run_task(&ctx, "cleanup_history")
        .await
        .unwrap();
    let old: i64 = axiom_db::sqlx::query_scalar(
        "SELECT count(*) FROM history_entries WHERE object_id = $1 AND history_date < '2002-01-01'",
    )
    .bind(&fid)
    .fetch_one(&ctx.db.pool)
    .await
    .unwrap();
    assert_eq!(old, 1);

    // Collaboration events past retention are removed; edits based on them must resync.
    axiom_db::sqlx::query(
        "INSERT INTO collab_events (related_id, path, type, version, data, created) VALUES ($1::uuid, 'findings.x', 'collab.update_key', 1000.0, $2, now() - interval '3 days')",
    )
    .bind(&pid)
    .bind(ctx.cipher.enc_json(&json!({})).unwrap())
    .execute(&ctx.db.pool)
    .await
    .unwrap();
    axiom_core::tasks::run_task(&ctx, "cleanup_collab_events")
        .await
        .unwrap();
    send(&mut ws, json!({"type": "collab.update_text", "path": format!("findings.{fid}.data.description"), "version": 1.0, "updates": [{"changes": [[0, "x"], 8]}]})).await;
    let err = recv_until(&mut ws, "resync", |v| is_type(v, "error")).await;
    assert_eq!(err["code"], "resync", "{err}");

    // Unreferenced uploads older than two days are cleaned up; referenced ones stay.
    let (_, keep) = a
        .post_multipart(
            &format!("/api/v1/pentestprojects/{pid}/upload/"),
            &[],
            Some(("file", "keep.png", &tiny_png())),
        )
        .await;
    let (_, drop) = a
        .post_multipart(
            &format!("/api/v1/pentestprojects/{pid}/upload/"),
            &[],
            Some(("file", "drop.png", &tiny_png())),
        )
        .await;
    a.patch(&format!("{findings}/{fid}/"), json!({"data": {"description": format!("![k](/images/name/{})", keep["name"].as_str().unwrap())}})).await;
    axiom_db::sqlx::query(
        "UPDATE stored_files SET created = now() - interval '3 days' WHERE owner_id = $1::uuid",
    )
    .bind(&pid)
    .execute(&ctx.db.pool)
    .await
    .unwrap();
    axiom_core::tasks::run_task(&ctx, "cleanup_unreferenced_files")
        .await
        .unwrap();
    let (s, _, _) = a
        .raw(
            Method::GET,
            &format!(
                "/api/v1/pentestprojects/{pid}/images/name/{}",
                keep["name"].as_str().unwrap()
            ),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = a
        .raw(
            Method::GET,
            &format!(
                "/api/v1/pentestprojects/{pid}/images/name/{}",
                drop["name"].as_str().unwrap()
            ),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // ---- audit log ----
    let (s, audit) = a
        .get("/api/v1/utils/auditlog/?type=project.member.added")
        .await;
    assert_eq!(s, StatusCode::OK, "{audit}");
    assert!(
        results(&audit)
            .iter()
            .any(|e| e["data"]["project"]["id"] == pid.as_str())
    );
    assert_eq!(
        b.get("/api/v1/utils/auditlog/").await.0,
        StatusCode::FORBIDDEN
    );
    // Entries name the actor and the subject; an area filters every event of that area.
    let (_, area) = a.get("/api/v1/utils/auditlog/?type=project").await;
    let area = results(&area);
    assert!(!area.is_empty());
    assert!(
        area.iter()
            .all(|e| e["type"].as_str().unwrap().starts_with("project."))
    );
    let added = area
        .iter()
        .find(|e| e["type"] == "project.member.added" && e["subject"]["id"] == pid.as_str())
        .expect("member added entry");
    assert_eq!(added["subject"]["type"], "project");
    assert!(added["actor"]["id"].is_string(), "{added}");
    assert_eq!(
        a.get("/api/v1/utils/auditlog/?type=no.such.event").await.0,
        StatusCode::BAD_REQUEST
    );
    // Failed sign-ins are recorded without an actor.
    let mut stranger = Client::new(ctx.clone());
    let (s, _) = stranger
        .post(
            "/api/v1/auth/login/",
            json!({"username": "no-such-user-t17", "password": "wrong"}),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (_, failed) = a
        .get("/api/v1/utils/auditlog/?type=auth.sign_in.failed")
        .await;
    assert!(
        results(&failed)
            .iter()
            .any(|e| e["data"]["username"] == "no-such-user-t17" && e["actor"].is_null()),
        "{failed}"
    );

    // Finished projects notify their members; deletion too.
    a.patch(
        &format!("/api/v1/pentestprojects/{pid}/readonly/"),
        json!({"readonly": true}),
    )
    .await;
    a.delete(&format!("/api/v1/pentestprojects/{pid}/")).await;
    let (_, bn) = b.get("/api/v1/pentestusers/self/notifications/").await;
    let kinds: Vec<&str> = bn
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["project"] == pid.as_str())
        .map(|n| n["type"].as_str().unwrap())
        .collect();
    assert!(
        kinds.contains(&"finished") && kinds.contains(&"deleted"),
        "{kinds:?}"
    );
}
