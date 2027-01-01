//! The queue that `axiom worker` reads.
//!
//! Run with `DATABASE_URL=… REDIS_URL=… cargo test -p axiom-http --test worker -- --include-ignored`.

mod common;

use std::time::Duration;

use axiom_core::tasks;
use common::*;

const STREAM: &str = "axiom:tasks";
const GROUP: &str = "workers";

async fn run(redis: &mut redis::aio::ConnectionManager, command: &str) {
    let mut parts = command.split(' ');
    let mut cmd = redis::cmd(parts.next().unwrap());
    for p in parts {
        cmd.arg(p);
    }
    cmd.query_async::<redis::Value>(redis).await.unwrap();
}

/// Who works on the only job, and how often it was given out.
async fn holder(redis: &mut redis::aio::ConnectionManager) -> Option<(String, i64)> {
    type Pending = Vec<(String, String, i64, i64)>;
    let pending: Pending = redis::cmd("XPENDING")
        .arg(STREAM)
        .arg(GROUP)
        .arg("-")
        .arg("+")
        .arg(1)
        .query_async(redis)
        .await
        .unwrap();
    pending.into_iter().next().map(|(_, who, _, n)| (who, n))
}

#[tokio::test]
#[ignore = "needs DATABASE_URL and REDIS_URL"]
async fn a_long_job_stays_with_its_worker() {
    let Ok(url) = std::env::var("REDIS_URL") else {
        return;
    };
    // A database of its own: the other tests count on nobody reading the queue.
    let (server, _) = url.split_at(url.rfind(':').unwrap());
    let port = url[server.len() + 1..].split('/').next().unwrap();
    let url = format!("{server}:{port}/9");
    let Some(ctx) = own_context(|s| s.redis_url = Some(url)).await else {
        return;
    };
    let mut redis = ctx.redis.clone().expect("redis");
    run(&mut redis, "FLUSHDB").await;
    run(
        &mut redis,
        &format!("XGROUP CREATE {STREAM} {GROUP} $ MKSTREAM"),
    )
    .await;
    let job = r#"{"type":"periodic","id":"cleanup_locks"}"#;
    run(&mut redis, &format!("XADD {STREAM} 1-1 job {job}")).await;
    let read = format!("XREADGROUP GROUP {GROUP} first COUNT 1 STREAMS {STREAM} >");
    run(&mut redis, &read).await;
    let idle_for = |seconds: i64| {
        format!(
            "XCLAIM {STREAM} {GROUP} first 0 1-1 IDLE {}",
            seconds * 1000
        )
    };

    // It has worked for ten minutes.
    run(&mut redis, &idle_for(600)).await;
    let second = tokio::spawn(tasks::run_worker(ctx.clone(), "second".into()));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(holder(&mut redis).await.unwrap().0, "first");
    second.abort();

    // After more than an hour it counts as crashed.
    run(&mut redis, &idle_for(3700)).await;
    let third = tokio::spawn(tasks::run_worker(ctx.clone(), "third".into()));
    eventually("the job is done", async || {
        holder(&mut redis).await.is_none()
    })
    .await;
    third.abort();
}
