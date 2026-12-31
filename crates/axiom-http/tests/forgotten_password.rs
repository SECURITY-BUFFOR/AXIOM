//! The link for a new password goes to nobody but the owner of the account.

use std::sync::{Arc, Mutex};

use axiom_db::sqlx;
use http::StatusCode;
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

mod common;
use common::*;

/// A mail server that notes who gets something.
async fn mail_server() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let noted = Arc::new(Mutex::new(Vec::new()));
    let to = noted.clone();
    tokio::spawn(async move {
        loop {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let to = to.clone();
            tokio::spawn(async move {
                let (read, mut write) = tcp.split();
                let mut lines = BufReader::new(read).lines();
                write.write_all(b"220 here\r\n").await.unwrap();
                let mut data = false;
                while let Ok(Some(line)) = lines.next_line().await {
                    let says: &[u8] = match line.get(..4).unwrap_or(&line) {
                        "." if data => {
                            data = false;
                            b"250 taken\r\n"
                        }
                        _ if data => continue,
                        "EHLO" => b"250-here\r\n250 SMTPUTF8\r\n",
                        "RCPT" => {
                            to.lock().unwrap().push(line);
                            b"250 fine\r\n"
                        }
                        "DATA" => {
                            data = true;
                            b"354 go on\r\n"
                        }
                        _ => b"250 fine\r\n",
                    };
                    write.write_all(says).await.unwrap();
                }
            });
        }
    });
    (port, noted)
}

/// PostgreSQL makes an ordinary `k` out of the sign for Kelvin, and that is another domain.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn an_address_that_only_looks_the_same_gets_no_link() {
    let (port, noted) = mail_server().await;
    let Some(ctx) = own_context(|s| {
        s.allowed_hosts = vec!["axiom.example.com".into()];
        s.email.host = Some("127.0.0.1".into());
        s.email.port = port;
        s.email.from = "axiom@axiom.example.com".into();
        (s.email.use_tls, s.email.use_ssl) = (false, false);
    })
    .await
    else {
        return;
    };
    ctx.config
        .set_db_values([("FORGOT_PASSWORD_ENABLED", json!(true))]);
    create_user(&ctx, false).await;
    sqlx::query("UPDATE users SET email = 'anna@bank.example'")
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    for typed in ["anna@ban\u{212a}.example", "Anna@BANK.example"] {
        let body = json!({"email": typed});
        let mut client = Client::new(ctx.clone());
        let (status, _) = client.post("/api/v1/auth/forgot-password/", body).await;
        assert_eq!(status, StatusCode::OK);
    }
    eventually("there is an email", async || {
        !noted.lock().unwrap().is_empty()
    })
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let noted = noted.lock().unwrap();
    let own = |line: &String| line.contains("<anna@bank.example>");
    assert!(noted.iter().all(own), "{noted:?}");
}
