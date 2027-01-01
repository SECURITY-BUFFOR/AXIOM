//! What happens when Docker stops the programs: everything ends in order, and in time.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom --test stopping -- --include-ignored`.
#![cfg(unix)]

#[path = "../../axiom-http/tests/common/mod.rs"]
mod common;

use std::net::SocketAddr;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use axiom_core::AppContext;
use axiom_db::sqlx::{self, Postgres, Transaction};
use common::*;

/// Docker kills a program that is still there after ten seconds.
const PATIENCE_OF_DOCKER: Duration = Duration::from_secs(9);

/// A program that works with the database of this test.
struct Program(Child);

impl Program {
    fn start(ctx: &AppContext, command: &str, addr: SocketAddr) -> Self {
        let program = Command::new(env!("CARGO_BIN_EXE_axiom"))
            .arg(command)
            .env("DATABASE_URL", &ctx.settings.database_url)
            .env("SECRET_KEY", &ctx.settings.secret_key)
            .env("ENCRYPTION_PLAINTEXT_FALLBACK", "true")
            .env("BIND_ADDRESS", addr.to_string())
            .env("ALLOWED_HOSTS", "127.0.0.1")
            .env("UPDATE_CHECK", "false")
            .env("MEDIA_ROOT", std::env::temp_dir().join("axiom-stopping"))
            .env_remove("REDIS_URL")
            .spawn();
        Self(program.expect("the program"))
    }

    /// As `docker stop` does it. Returns how long it took.
    async fn stop(&mut self) -> Duration {
        let began = Instant::now();
        let id = self.0.id().to_string();
        let sent = Command::new("kill").args(["-TERM", &id]).status().unwrap();
        assert!(sent.success());
        loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                assert!(status.success(), "{status}");
                return began.elapsed();
            }
            assert!(began.elapsed() < PATIENCE_OF_DOCKER, "still running");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_address() -> SocketAddr {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap()
}

/// Makes the task that removes old sessions wait until the transaction ends.
async fn hold_up_a_task(ctx: &AppContext) -> Transaction<'static, Postgres> {
    let (name, password) = create_user(ctx, false).await;
    login(ctx, &name, &password).await;
    let mut tx = ctx.db.pool.begin().await.unwrap();
    sqlx::query("UPDATE sessions SET expires = now() - interval '1 day'")
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    sqlx::query("SELECT 1 FROM sessions FOR UPDATE")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx
}

/// Status of that task, and whether it was begun.
async fn task(ctx: &AppContext) -> Option<(String, bool)> {
    sqlx::query_as(
        "SELECT status, started IS NOT NULL FROM periodic_tasks WHERE id = 'clear_sessions'",
    )
    .fetch_optional(&ctx.db.pool)
    .await
    .unwrap()
}

async fn is_running(ctx: &AppContext) -> bool {
    task(ctx)
        .await
        .is_some_and(|(status, _)| status == "running")
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn the_server_says_goodbye() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let blocked = hold_up_a_task(&ctx).await;
    let addr = free_address();
    let mut server = Program::start(&ctx, "serve", addr);
    eventually("the task runs", async || is_running(&ctx).await).await;
    eventually("the server answers", async || {
        tokio::net::TcpStream::connect(addr).await.is_ok()
    })
    .await;

    // Somebody has their notes open, and somebody else never sends a request.
    let (name, password) = create_user(&ctx, false).await;
    let user = login(&ctx, &name, &password).await;
    let notes = "/api/ws/pentestusers/self/notes/";
    let origin = format!("http://{addr}");
    let mut open = ws_connect_path(addr, notes, &user.cookies, &origin).await;
    recv(&mut open).await.unwrap();
    let _silent = tokio::net::TcpStream::connect(addr).await.unwrap();
    let closed = tokio::spawn(async move {
        loop {
            if let Err(code) = recv(&mut open).await {
                return code;
            }
        }
    });

    server.stop().await;
    assert_eq!(closed.await.unwrap(), Some(1001), "says that it goes away");
    let present: i64 = sqlx::query_scalar("SELECT count(*) FROM collab_clients")
        .fetch_one(&ctx.db.pool)
        .await
        .unwrap();
    assert_eq!(present, 0, "nobody is shown as present");
    let cut = task(&ctx).await.unwrap();
    assert_ne!(cut.0, "running");
    assert!(!cut.1, "the next program does it: {cut:?}");
    drop(blocked);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_request_that_never_ends_does_not_hold_the_server() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let addr = free_address();
    let mut server = Program::start(&ctx, "serve", addr);
    let (name, password) = create_user(&ctx, false).await;
    let user = login(&ctx, &name, &password).await;
    eventually("the server answers", async || {
        tokio::net::TcpStream::connect(addr).await.is_ok()
    })
    .await;
    let mut tx = ctx.db.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE users IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await
        .unwrap();
    let mut caller = tokio::net::TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "GET /api/v1/pentestusers/self/ HTTP/1.1\r\nhost: 127.0.0.1\r\ncookie: {}\r\n\r\n",
        cookie_header(&user.cookies)
    );
    use tokio::io::AsyncWriteExt as _;
    caller.write_all(request.as_bytes()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    server.stop().await;
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn the_worker_finishes_what_it_began() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let blocked = hold_up_a_task(&ctx).await;
    let mut worker = Program::start(&ctx, "worker", free_address());
    eventually("the task runs", async || is_running(&ctx).await).await;
    let release = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        drop(blocked);
    };
    let (took, ()) = tokio::join!(worker.stop(), release);
    assert!(took >= Duration::from_secs(1), "{took:?}");
    assert_eq!(task(&ctx).await, Some(("success".into(), true)));
}
