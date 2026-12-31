//! A small Chrome DevTools Protocol client over Chromium's `--remote-debugging-pipe`
//! transport: JSON messages separated by NUL bytes, commands written to the browser's fd 3,
//! replies and events read from its fd 4. Sessions use the "flat" mode (`sessionId` on each
//! message).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::unix::pipe;
use tokio::sync::{mpsc, oneshot};

/// Largest message taken from the browser. The result of a render arrives as one message, and a
/// script in a report can make it as large as it likes.
const MAX_MESSAGE: usize = 256 << 20;

#[derive(Debug, Clone, thiserror::Error)]
pub enum CdpError {
    #[error("connection to the browser closed")]
    Closed,
    #[error("the report is too large (more than {} MB)", MAX_MESSAGE >> 20)]
    TooLarge,
    #[error("{method}: {message}")]
    Protocol { method: String, message: String },
}

/// An event of a session (or of the browser, for `Target.*` events about a session).
#[derive(Debug, Clone)]
pub struct Event {
    pub method: String,
    pub params: Value,
}

type Pending = HashMap<u64, (String, oneshot::Sender<Result<Value, CdpError>>)>;

/// The connection to one browser process.
pub struct Connection {
    out: mpsc::UnboundedSender<Vec<u8>>,
    pending: Arc<Mutex<Pending>>,
    sessions: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<Event>>>>,
    next_id: AtomicU64,
    closed: Arc<AtomicBool>,
}

impl Connection {
    /// Starts the reader and writer tasks on the current runtime.
    pub fn start(mut reader: pipe::Receiver, mut writer: pipe::Sender) -> Arc<Connection> {
        let (out, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let pending: Arc<Mutex<Pending>> = Arc::default();
        let sessions: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<Event>>>> = Arc::default();
        let closed = Arc::new(AtomicBool::new(false));

        tokio::spawn(async move {
            while let Some(mut msg) = out_rx.recv().await {
                msg.push(0);
                if writer.write_all(&msg).await.is_err() {
                    break;
                }
            }
        });

        let (p, s, c) = (pending.clone(), sessions.clone(), closed.clone());
        tokio::spawn(async move {
            let mut buf: Vec<u8> = Vec::with_capacity(1 << 16);
            let mut chunk = vec![0u8; 1 << 18];
            let mut reason = CdpError::Closed;
            loop {
                let n = match reader.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                let start = buf.len();
                buf.extend_from_slice(&chunk[..n]);
                // Only the new bytes can hold a separator not seen before.
                let mut from = 0;
                let mut search = start;
                while let Some(pos) = buf[search..].iter().position(|b| *b == 0) {
                    let end = search + pos;
                    dispatch(&buf[from..end], &p, &s);
                    from = end + 1;
                    search = from;
                }
                if from > 0 {
                    buf.drain(..from);
                }
                if buf.len() > MAX_MESSAGE {
                    reason = CdpError::TooLarge;
                    break;
                }
            }
            c.store(true, Ordering::SeqCst);
            for (_, (_, tx)) in p.lock().expect("pending lock").drain() {
                let _ = tx.send(Err(reason.clone()));
            }
            s.lock().expect("sessions lock").clear();
        });

        Arc::new(Connection {
            out,
            pending,
            sessions,
            next_id: AtomicU64::new(1),
            closed,
        })
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    fn send(
        &self,
        session: Option<&str>,
        method: &str,
        params: Value,
    ) -> oneshot::Receiver<Result<Value, CdpError>> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        if self.is_closed() {
            let _ = tx.send(Err(CdpError::Closed));
            return rx;
        }
        self.pending
            .lock()
            .expect("pending lock")
            .insert(id, (method.to_string(), tx));
        let mut msg = json!({"id": id, "method": method, "params": params});
        if let Some(s) = session {
            msg["sessionId"] = Value::String(s.to_string());
        }
        let bytes = serde_json::to_vec(&msg).expect("serialisable command");
        if self.out.send(bytes).is_err()
            && let Some((_, tx)) = self.pending.lock().expect("pending lock").remove(&id)
        {
            let _ = tx.send(Err(CdpError::Closed));
        }
        rx
    }

    /// Sends a command and waits for its result.
    pub async fn call(
        &self,
        session: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value, CdpError> {
        self.send(session, method, params)
            .await
            .unwrap_or(Err(CdpError::Closed))
    }

    /// Sends a command without waiting for the result.
    pub fn notify(&self, session: Option<&str>, method: &str, params: Value) {
        drop(self.send(session, method, params));
    }

    /// Events of a session from now on (ends when the connection closes or on
    /// [`Connection::unsubscribe`]).
    pub fn subscribe(&self, session: &str) -> mpsc::UnboundedReceiver<Event> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.sessions
            .lock()
            .expect("sessions lock")
            .insert(session.to_string(), tx);
        rx
    }

    pub fn unsubscribe(&self, session: &str) {
        self.sessions.lock().expect("sessions lock").remove(session);
    }
}

fn dispatch(
    raw: &[u8],
    pending: &Mutex<Pending>,
    sessions: &Mutex<HashMap<String, mpsc::UnboundedSender<Event>>>,
) {
    let Ok(mut msg) = serde_json::from_slice::<Value>(raw) else {
        tracing::debug!("unreadable message from the browser");
        return;
    };
    if let Some(id) = msg.get("id").and_then(Value::as_u64) {
        let Some((method, tx)) = pending.lock().expect("pending lock").remove(&id) else {
            return;
        };
        let res = match msg.get_mut("error") {
            Some(err) => Err(CdpError::Protocol {
                method,
                message: err
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown error")
                    .to_string(),
            }),
            None => Ok(msg
                .get_mut("result")
                .map(Value::take)
                .unwrap_or(Value::Null)),
        };
        let _ = tx.send(res);
        return;
    }
    let Some(method) = msg
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return;
    };
    let params = msg
        .get_mut("params")
        .map(Value::take)
        .unwrap_or(Value::Null);
    // Session events carry `sessionId`; browser-level events about a session (detach) carry
    // it in their parameters.
    let session = msg
        .get("sessionId")
        .and_then(Value::as_str)
        .or_else(|| params.get("sessionId").and_then(Value::as_str))
        .map(str::to_string);
    if let Some(s) = session
        && let Some(tx) = sessions.lock().expect("sessions lock").get(&s)
    {
        let _ = tx.send(Event { method, params });
    }
}
