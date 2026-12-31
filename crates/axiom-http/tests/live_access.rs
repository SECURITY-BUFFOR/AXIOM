//! A live connection ends with the access it was opened with: sessions, admin mode, API tokens
//! and shared links. And one message cannot stop the server.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test live_access -- --include-ignored`.

#![allow(clippy::result_large_err)]

mod common;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::Duration;

use axiom_core::AppContext;
use axiom_core::collab::session::CLOSE_FORBIDDEN;
use axiom_db::sqlx;
use http::StatusCode;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use common::*;

const SELF: &str = "/api/v1/pentestusers/self";

struct World {
    ctx: AppContext,
    addr: SocketAddr,
    owner: Client,
}

impl World {
    async fn new() -> Option<Self> {
        let ctx = own_context(|_| {}).await?;
        let addr = spawn_server(ctx.clone()).await;
        let (name, password) = create_user(&ctx, false).await;
        let owner = confirmed(&ctx, &name, &password).await;
        Some(Self { ctx, addr, owner })
    }

    async fn connect(&self, path: &str, cookies: &HashMap<String, String>) -> Ws {
        let origin = format!("http://{}", self.addr);
        let mut ws = ws_connect_path(self.addr, path, cookies, &origin).await;
        recv_until(&mut ws, "init", |v| is_type(v, "collab.init")).await;
        ws
    }

    /// A personal note with a link to it: the note, the address of the link and its id.
    async fn shared(&mut self, settings: Value) -> (String, String, String) {
        let notes = format!("{SELF}/notes/");
        let note = json!({"title": "Shared", "text": "hello"});
        let (status, note) = self.owner.post(&notes, note).await;
        assert_eq!(status, StatusCode::CREATED, "{note}");
        let note = note["id"].as_str().unwrap().to_string();
        let links = format!("{notes}{note}/shareinfos/");
        let mut link = json!({"expire_date": "2199-01-01"});
        link.as_object_mut()
            .unwrap()
            .extend(settings.as_object().unwrap().clone());
        let (status, link) = self.owner.post(&links, link).await;
        assert_eq!(status, StatusCode::CREATED, "{link}");
        let id = link["id"].as_str().unwrap().to_string();
        (note, format!("{links}{id}/"), id)
    }
}

/// The close code. Whoever is connected says something now and then, like every browser.
async fn closed(ws: &mut Ws) -> Option<u16> {
    for _ in 0..4 {
        tokio::time::sleep(Duration::from_millis(1100)).await;
        // Fails when the other side has closed already.
        let ping = json!({"type": "ping"}).to_string();
        let _ = futures_util::SinkExt::send(ws, ping.into()).await;
        match recv(ws).await {
            Ok(_) => {}
            Err(code) => return code,
        }
    }
    panic!("still connected");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_removed_token_ends_its_connection() {
    let Some(mut w) = World::new().await else {
        return;
    };
    let tokens = format!("{SELF}/apitokens");
    let (status, token) = w.owner.post(&tokens, json!({"name": "script"})).await;
    assert_eq!(status, StatusCode::CREATED, "{token}");
    let url = format!("ws://{}/api/ws/pentestusers/self/notes/", w.addr);
    let mut req = url.into_client_request().unwrap();
    let bearer = format!("Bearer {}", token["token"].as_str().unwrap());
    req.headers_mut()
        .insert("authorization", bearer.parse().unwrap());
    let origin = format!("http://{}", w.addr);
    req.headers_mut().insert("origin", origin.parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    recv_until(&mut ws, "init", |v| is_type(v, "collab.init")).await;

    let path = format!("{tokens}/{}", token["id"].as_str().unwrap());
    let (status, v) = w.owner.delete(&path).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{v}");
    assert_eq!(closed(&mut ws).await, Some(CLOSE_FORBIDDEN));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn signing_out_ends_the_connection() {
    let Some(mut w) = World::new().await else {
        return;
    };
    let cookies = w.owner.cookies.clone();
    let mut ws = w
        .connect("/api/ws/pentestusers/self/notes/", &cookies)
        .await;
    let (status, v) = w.owner.post("/api/v1/auth/logout/", json!({})).await;
    assert!(status.is_success(), "{v}");
    assert_eq!(closed(&mut ws).await, Some(CLOSE_FORBIDDEN));
}

/// Somebody sees the project of others only while admin mode is on.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn admin_mode_that_is_off_ends_the_connection() {
    let Some(mut w) = World::new().await else {
        return;
    };
    let mut admin = admin_mode(&w.ctx).await;
    let design = json!({"name": "Design", "scope": "global"});
    let (status, design) = admin.post("/api/v1/projecttypes/", design).await;
    assert_eq!(status, StatusCode::CREATED, "{design}");
    let project = json!({"name": "Project", "project_type": design["id"], "members": []});
    let (status, project) = w.owner.post("/api/v1/pentestprojects/", project).await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let id = project["id"].as_str().unwrap();
    let path = format!("/api/ws/pentestprojects/{id}/reporting/");
    let cookies = admin.cookies.clone();
    let mut ws = w.connect(&path, &cookies).await;
    let off = format!("{SELF}/admin/disable/");
    let (status, v) = admin.post(&off, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(closed(&mut ws).await, Some(CLOSE_FORBIDDEN));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_revoked_link_ends_its_connections_at_once() {
    let Some(mut w) = World::new().await else {
        return;
    };
    for change in [json!({"is_revoked": true}), json!({"password": "secret"})] {
        let (_, link, id) = w.shared(json!({})).await;
        let path = format!("/api/public/ws/shareinfos/{id}/notes/");
        let mut ws = w.connect(&path, &HashMap::new()).await;
        let (status, v) = w.owner.patch(&link, change.clone()).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let waited = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Err(code) = recv(&mut ws).await {
                    return code;
                }
            }
        });
        assert_eq!(waited.await.expect("closed"), Some(CLOSE_FORBIDDEN));
    }
}

/// A link is locked after too many wrong passwords, maybe just while its owner changes the comment.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn changing_a_link_writes_only_what_was_sent() {
    let Some(mut w) = World::new().await else {
        return;
    };
    let (_, link, id) = w.shared(json!({"password": "secret"})).await;
    let id: uuid::Uuid = id.parse().unwrap();
    let mut other = w.ctx.db.pool.begin().await.unwrap();
    sqlx::query("UPDATE note_shares SET revoked = true WHERE id = $1")
        .bind(id)
        .execute(&mut *other)
        .await
        .unwrap();
    let commit = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        other.commit().await.unwrap();
    };
    let patch = w.owner.patch(&link, json!({"comment": "for the client"}));
    let ((status, v), ()) = tokio::join!(patch, commit);
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["comment"], "for the client");
    assert_eq!(v["is_revoked"], true);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn messages_that_are_too_much_are_refused() {
    let Some(mut w) = World::new().await else {
        return;
    };
    let (note, _, id) = w.shared(json!({"permissions_write": true})).await;
    let path = format!("/api/public/ws/shareinfos/{id}/notes/");
    let mut ws = w.connect(&path, &HashMap::new()).await;
    let version = axiom_db::collab::head(&w.ctx.db.pool, user_id(&w.ctx, &note).await)
        .await
        .unwrap();
    let updates = |updates: Value| json!({"type": "collab.update_text", "path": format!("notes.{note}.text"), "version": version, "updates": updates});
    let many = vec![json!({"changes": [5]}); 101];
    let sections = [vec![json!([0, "a"]); 20_001], vec![json!(5)]].concat();
    let selection = json!({"ranges": vec![json!({"anchor": 1, "head": 1}); 1000], "main": 0});
    for (what, message) in [
        (
            "lengths",
            updates(json!([{"changes": [2305843009213693952_u64, [16140901064495857669_u64]]}])),
        ),
        (
            "sum",
            updates(json!([{"changes": [9223372036854775808_u64, 9223372036854775808_u64, 5]}])),
        ),
        ("many updates", updates(json!(many))),
        ("many parts", updates(json!([{"changes": sections}]))),
        (
            "selection",
            updates(json!([{"changes": [5], "selection": selection}])),
        ),
    ] {
        send(&mut ws, message).await;
        let answer = recv_until(&mut ws, what, |v| !is_type(v, "collab.connect")).await;
        assert_eq!(answer["type"], "error", "{what}: {answer}");
    }
    // And it goes on.
    let last = json!([{"changes": [5, [0, " world"]]}]);
    send(&mut ws, updates(last)).await;
    recv_until(&mut ws, "text", |v| is_type(v, "collab.update_text")).await;
}

/// Whose note it is.
async fn user_id(ctx: &AppContext, note: &str) -> uuid::Uuid {
    sqlx::query_scalar("SELECT owner_id FROM notes WHERE id = $1::uuid")
        .bind(note)
        .fetch_one(&ctx.db.pool)
        .await
        .unwrap()
}
