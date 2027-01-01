//! What the worker does, for example the automatic deletion of projects, is told to the plugins,
//! which run in the server.
//!
//! Needs DATABASE_URL and REDIS_URL:
//! `DATABASE_URL=… REDIS_URL=… cargo test -p axiom-plugins --test worker_events -- --include-ignored`

#![allow(clippy::result_large_err)]

#[path = "../../axiom-http/tests/common/mod.rs"]
mod common;
mod support;

use axiom_core::events;
use axiom_plugins::builtin::hooks;
use common::*;
use serde_json::json;
use support::Receiver;

#[tokio::test]
#[ignore = "needs DATABASE_URL and REDIS_URL"]
async fn events_of_the_worker_reach_the_plugins_of_the_server() {
    let (Some(server), Some(worker)) = (own_context(|_| {}).await, context().await) else {
        return;
    };
    if server.redis.is_none() {
        return;
    }
    let deleted = |id: &str| {
        events::emit(
            &worker,
            "project.deleted",
            None,
            Some(id.into()),
            None,
            json!({}),
        );
    };
    // The server does not run yet.
    deleted("early");
    let receiver = Receiver::default();
    let list = json!([{"url": receiver.start().await}]).to_string();
    let _ = support::app(&server, &["hooks"], &[(hooks::ENDPOINTS, json!(list))]).await;
    receiver.wait(1).await;
    deleted("late");
    let got = receiver.wait(2).await;
    assert_eq!(got[0]["data"]["object_id"], "early");
    assert_eq!(got[1]["data"]["object_id"], "late");
    assert_eq!(got[1]["event"], "project.deleted");
}
