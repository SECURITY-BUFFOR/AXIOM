//! Live run events. A run publishes its events on the collaboration bus (so a stream served by
//! another server process sees them too); the event stream of a thread sends a snapshot of the
//! stored history first and then forwards the events of the running run until it ends.
//!
//! Events sent to clients are `{"type": …, "content": …}`:
//! `snapshot`, `text` (`{id, role, timestamp, text?, reasoning?, replace?}`; without `replace`
//! the texts are appended), `tool_call` (a call, status `pending`), `tool_call_status`
//! (`{id, status, output}`), `interrupt` (open questions), `error` (text) and `run_status`
//! (`{status, error, interrupts}`, always the last event).

use std::time::Duration;

use axiom_core::AppContext;
use axiom_core::collab::publish_ephemeral;
use bytes::Bytes;
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};
use uuid::Uuid;

use crate::message;
use crate::store::{self, Thread};

/// How often an idle stream checks the stored run state (and sends a keep-alive comment).
const CHECK_EVERY: Duration = Duration::from_secs(15);

pub fn topic(thread: Uuid) -> String {
    format!("assistant:{thread}")
}

pub fn control_topic(thread: Uuid) -> String {
    format!("assistant-control:{thread}")
}

/// Publishes an event of a run.
pub async fn emit(ctx: &AppContext, thread: Uuid, run_id: Uuid, kind: &str, content: Value) {
    publish_ephemeral(
        ctx,
        topic(thread),
        json!({"type": kind, "content": content, "run_id": run_id}),
    )
    .await;
}

/// Publishes the final status of a run. Calls that it left open are shown as stopped.
pub async fn emit_status(
    ctx: &AppContext,
    thread: Uuid,
    run_id: Uuid,
    status: &str,
    error: Option<&str>,
    interrupts: Vec<Value>,
) {
    if status == store::CANCELLED || status == store::FAILED {
        let msgs = store::messages(ctx, thread).await.unwrap_or_default();
        for c in message::open_calls(&msgs) {
            let content = message::stopped_call(&c.id);
            emit(ctx, thread, run_id, "tool_call_status", content).await;
        }
    }
    if let Some(e) = error {
        emit(ctx, thread, run_id, "error", json!(e)).await;
    }
    emit(
        ctx,
        thread,
        run_id,
        "run_status",
        json!({"status": status, "error": error, "interrupts": interrupts}),
    )
    .await;
}

/// Tells the process executing `run_id` to stop.
pub async fn request_cancel(ctx: &AppContext, thread: Uuid, run_id: Uuid) {
    publish_ephemeral(
        ctx,
        control_topic(thread),
        json!({"type": "cancel", "run_id": run_id}),
    )
    .await;
}

fn frame(kind: &str, content: &Value) -> Bytes {
    let data = json!({"type": kind, "content": content});
    Bytes::from(format!("event: {kind}\ndata: {data}\n\n"))
}

fn status_frame(t: &Thread, msgs_interrupts: Vec<Value>) -> Bytes {
    frame(
        "run_status",
        &json!({"status": t.run_status(), "error": t.run_error, "interrupts": msgs_interrupts}),
    )
}

/// The event stream of a thread (the caller has checked that it may see it). The receiver ends
/// after the final `run_status`, or when the client goes away.
pub fn follow(ctx: AppContext, thread_id: Uuid) -> mpsc::Receiver<Bytes> {
    let (tx, rx) = mpsc::channel::<Bytes>(64);
    tokio::spawn(async move {
        if let Err(e) = pump(&ctx, thread_id, &tx).await {
            let _ = tx.send(frame("error", &json!(e.message()))).await;
        }
    });
    rx
}

/// Sends the snapshot and returns the run to follow; `None` when no run is left (then the final
/// status was sent too) or the client is gone.
async fn send_snapshot(
    ctx: &AppContext,
    thread_id: Uuid,
    tx: &mpsc::Sender<Bytes>,
) -> Result<Option<Uuid>, axiom_core::ApiError> {
    let t = store::load(ctx, thread_id).await?;
    let snap = store::snapshot_json(ctx, &t).await?;
    let interrupts = snap["interrupts"].as_array().cloned().unwrap_or_default();
    if tx.send(frame("snapshot", &snap)).await.is_err() {
        return Ok(None);
    }
    if !t.is_running() {
        let _ = tx.send(status_frame(&t, interrupts)).await;
        return Ok(None);
    }
    Ok(t.row.run_id)
}

async fn pump(
    ctx: &AppContext,
    thread_id: Uuid,
    tx: &mpsc::Sender<Bytes>,
) -> Result<(), axiom_core::ApiError> {
    // Listen before reading the snapshot so nothing falls between the two.
    let mut bus = ctx.collab.subscribe();
    let wanted = topic(thread_id);
    let Some(mut run_id) = send_snapshot(ctx, thread_id, tx).await? else {
        return Ok(());
    };
    let mut ticker = tokio::time::interval(CHECK_EVERY);
    ticker.tick().await;
    loop {
        tokio::select! {
            got = bus.recv() => match got {
                Ok(env) => {
                    if env.topic != wanted || env.message["run_id"] != json!(run_id) {
                        continue;
                    }
                    let kind = env.message["type"].as_str().unwrap_or("").to_string();
                    if tx.send(frame(&kind, &env.message["content"])).await.is_err() {
                        return Ok(());
                    }
                    if kind == "run_status" {
                        return Ok(());
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    // Missed events: start over from the stored state.
                    match send_snapshot(ctx, thread_id, tx).await? {
                        Some(r) => run_id = r,
                        None => return Ok(()),
                    }
                }
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            },
            _ = ticker.tick() => {
                if tx.send(Bytes::from_static(b": keep-alive\n\n")).await.is_err() {
                    return Ok(());
                }
                // The run may have ended without us hearing it (its server died, a lost
                // message): start over from the stored state.
                let t = store::load(ctx, thread_id).await?;
                if !t.is_running() || t.row.run_id != Some(run_id) {
                    match send_snapshot(ctx, thread_id, tx).await? {
                        Some(r) => run_id = r,
                        None => return Ok(()),
                    }
                }
            }
            _ = tx.closed() => return Ok(()),
        }
    }
}
