//! Events reach plugins once, in order, and not for every letter that somebody types.
//!
//! Needs DATABASE_URL: `DATABASE_URL=… cargo test -p axiom-plugins --test events -- --include-ignored`

#![allow(clippy::result_large_err)]

#[path = "../../axiom-http/tests/common/mod.rs"]
mod common;
mod support;

use axiom_core::{AppContext, events};
use common::*;
use serde_json::{Value, json};
use support::Receiver;
use uuid::Uuid;

const ID: &str = "0c5b7a0e-55b2-4a35-9b0b-3d0c39c0a001";

/// Starts AXIOM with a sidecar that gets all events.
async fn sidecar(receiver: &Receiver) -> Option<(AppContext, axum::Router)> {
    let mut ctx = own_context(|_| {}).await?;
    let url = receiver.start().await;
    let manifest = format!(
        "id = \"{ID}\"\nname = \"listener\"\nversion = \"1.0.0\"\n[backend]\nkind = \"sidecar\"\nurl = \"{url}\"\n[hooks]\nevents = [\"*\"]\n"
    );
    support::external(&mut ctx, &[("plugin.toml", &manifest)]);
    let (router, _) = support::app(&ctx, &["listener"], &[]).await;
    Some((ctx, router))
}

fn emit(ctx: &AppContext, kind: &str, project: Uuid, object: &str, data: Value) {
    events::emit(ctx, kind, Some(project), Some(object.into()), None, data);
}

fn kinds(events: &[Value]) -> Vec<(&str, &str)> {
    let text = |v: &'_ Value| -> &'static str { v.as_str().unwrap().to_string().leak() };
    let events = events.iter().map(|e| &e["event"]);
    events
        .map(|e| (text(&e["type"]), text(&e["object_id"])))
        .collect()
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn events_arrive_in_their_order_also_after_a_restart_of_the_plugin() {
    let receiver = Receiver::default();
    receiver.answers.lock().unwrap().extend([503, 503]);
    let Some((ctx, _)) = sidecar(&receiver).await else {
        return;
    };
    let ids: Vec<String> = (0..60).map(|n| n.to_string()).collect();
    for id in &ids {
        emit(&ctx, "note.created", Uuid::nil(), id, json!({}));
    }
    let got = receiver.wait(ids.len()).await;
    let got: Vec<&str> = kinds(&got).into_iter().map(|(_, id)| id).collect();
    assert_eq!(got, ids);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn typing_is_announced_once_and_with_its_end() {
    let receiver = Receiver::default();
    let Some((ctx, _)) = sidecar(&receiver).await else {
        return;
    };
    let (one, other) = (Uuid::new_v4(), Uuid::new_v4());
    let live = json!({"live": true});
    for _ in 0..20 {
        emit(&ctx, "section.updated", one, "summary", live.clone());
        emit(&ctx, "section.updated", other, "summary", live.clone());
    }
    emit(&ctx, "note.created", other, "n", json!({}));
    emit(&ctx, "project.finished", one, "p", json!({}));
    let got = receiver.wait(6).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(receiver.all().len(), 6);
    assert_eq!(
        kinds(&got),
        [
            ("section.updated", "summary"),
            ("section.updated", "summary"),
            // The last state comes before what happens next in the project.
            ("section.updated", "summary"),
            ("note.created", "n"),
            ("section.updated", "summary"),
            ("project.finished", "p"),
        ]
    );
    assert_eq!(got[2]["event"]["project_id"], json!(other));
    assert_eq!(got[4]["event"]["project_id"], json!(one));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn changes_in_the_live_editor_are_marked() {
    let receiver = Receiver::default();
    let Some((ctx, router)) = sidecar(&receiver).await else {
        return;
    };
    let mut c = support::admin(&ctx, &router).await;
    let project = support::project(&mut c).await;
    let findings = format!("/api/v1/pentestprojects/{project}/findings/");
    let (_, finding) = c.post(&findings, json!({"data": {"title": "x"}})).await;
    let id = finding["id"].as_str().unwrap();
    let title = |t: &str| json!({"data": {"title": t}});
    c.patch(&format!("{findings}{id}/"), title("y")).await;
    let addr = spawn_server(ctx.clone()).await;
    let origin = format!("http://{addr}");
    let ws = ws_connect(addr, &project, &c.cookies, &origin).await;
    let mut ws = ws.ok().unwrap();
    let ready = recv_until(&mut ws, "the start", |v| is_type(v, "collab.init")).await;
    let change = json!({
        "type": "collab.update_key", "path": format!("findings.{id}.data.title"),
        "value": "z", "version": ready["version"],
    });
    send(&mut ws, change).await;
    let updates = async || {
        let all = receiver.all().into_iter().map(|e| e["event"].clone());
        let all = all.filter(|e| e["type"] == "finding.updated");
        all.map(|e| e["data"].clone()).collect::<Vec<Value>>()
    };
    eventually("two changes", async || updates().await.len() == 2).await;
    assert_eq!(updates().await, [json!({}), json!({"live": true})]);
}
