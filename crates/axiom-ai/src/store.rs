//! Threads and their messages in the database. Titles, run errors and messages are sealed with
//! the application's key ring; a thread is only ever visible to the user who started it.

use axiom_core::access::Caller;
use axiom_core::{ApiError, AppContext};
use axiom_db::chat::{self, ThreadRow};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::message::{self, Msg, Role};

/// Run states as stored and as the API reports them (`run_status`).
pub const RUNNING: &str = "running";
pub const COMPLETED: &str = "completed";
pub const INTERRUPTED: &str = "interrupted";
pub const FAILED: &str = "error";
pub const CANCELLED: &str = "cancelled";
/// Before the first run.
pub const IDLE: &str = "idle";

/// Text of a run that was given up because its server stopped sending heartbeats.
pub const STALE_RUN_ERROR: &str =
    "The server working on this chat stopped before it finished. Send the message again.";

/// The two modes of a thread (API values `project_ask` and `project_agent`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Reads the project, changes nothing.
    Ask,
    /// Reads and writes, as the user.
    Agent,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "project_ask" => Some(Mode::Ask),
            "project_agent" => Some(Mode::Agent),
            _ => None,
        }
    }

    pub fn api_name(self) -> &'static str {
        match self {
            Mode::Ask => "project_ask",
            Mode::Agent => "project_agent",
        }
    }

    pub fn writes(self) -> bool {
        self == Mode::Agent
    }
}

/// A thread with its sealed columns opened.
#[derive(Clone, Debug)]
pub struct Thread {
    pub row: ThreadRow,
    pub title: String,
    pub run_error: Option<String>,
}

impl Thread {
    pub fn id(&self) -> Uuid {
        self.row.id
    }

    pub fn mode(&self) -> Mode {
        Mode::parse(&self.row.agent).unwrap_or(Mode::Ask)
    }

    /// `run_status` of the API (`null` before the first run).
    pub fn run_status(&self) -> Value {
        if self.row.run_state == IDLE {
            Value::Null
        } else {
            json!(self.row.run_state)
        }
    }

    pub fn is_running(&self) -> bool {
        self.row.run_state == RUNNING
    }

    /// The list entry of the API.
    pub fn summary_json(&self) -> Value {
        json!({
            "id": self.row.id,
            "project": self.row.project_id,
            "title": self.title,
            "agent": self.row.agent,
            "model": self.row.model_id,
            "run_status": self.run_status(),
            "created": self.row.created,
            "updated": self.row.updated,
        })
    }
}

pub fn open_thread(ctx: &AppContext, row: ThreadRow) -> Result<Thread, ApiError> {
    let title = ctx.cipher.dec_str(&row.title)?;
    let run_error = match &row.run_error {
        Some(b) => Some(ctx.cipher.dec_str(b)?),
        None => None,
    };
    Ok(Thread {
        row,
        title,
        run_error,
    })
}

/// A running run whose heartbeat stopped is marked failed (its server is gone).
async fn settle_stale(ctx: &AppContext, mut t: Thread) -> Result<Thread, ApiError> {
    let stale = t.is_running()
        && t.row
            .run_heartbeat
            .is_none_or(|h| (chrono::Utc::now() - h).num_seconds() > chat::STALE_AFTER_SECONDS);
    if let (true, Some(run_id)) = (stale, t.row.run_id) {
        let sealed = ctx.cipher.enc_str(STALE_RUN_ERROR)?;
        if chat::finish_run(&ctx.db.pool, t.id(), run_id, FAILED, Some(&sealed)).await? {
            t.row.run_state = FAILED.into();
            t.run_error = Some(STALE_RUN_ERROR.into());
        } else if let Some(row) = chat::get_thread(&ctx.db.pool, t.id()).await? {
            t = open_thread(ctx, row)?;
        }
    }
    Ok(t)
}

/// A thread by id without an owner check (run internals).
pub async fn load(ctx: &AppContext, id: Uuid) -> Result<Thread, ApiError> {
    let row = chat::get_thread(&ctx.db.pool, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    settle_stale(ctx, open_thread(ctx, row)?).await
}

/// A thread of the caller (404 for everybody else, administrators included).
pub async fn load_own(ctx: &AppContext, caller: &Caller, id: Uuid) -> Result<Thread, ApiError> {
    let t = load(ctx, id).await?;
    if t.row.user_id != caller.id() {
        return Err(ApiError::not_found());
    }
    Ok(t)
}

pub async fn list_own(
    ctx: &AppContext,
    caller: &Caller,
    project: Option<Uuid>,
) -> Result<Vec<Thread>, ApiError> {
    let mut out = Vec::new();
    for row in chat::list_threads(&ctx.db.pool, caller.id(), project).await? {
        out.push(settle_stale(ctx, open_thread(ctx, row)?).await?);
    }
    Ok(out)
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
        Role::Context => "context",
        Role::Setup => "setup",
        Role::Declined => "declined",
    }
}

/// Appends a message to a thread.
pub async fn append(ctx: &AppContext, thread: Uuid, m: &Msg) -> Result<(), ApiError> {
    let sealed = ctx
        .cipher
        .enc_json(&serde_json::to_value(m).map_err(ApiError::internal)?)?;
    chat::add_message(&ctx.db.pool, thread, role_name(m.role), &sealed).await?;
    Ok(())
}

/// Every message of a thread, oldest first.
pub async fn messages(ctx: &AppContext, thread: Uuid) -> Result<Vec<Msg>, ApiError> {
    let mut out = Vec::new();
    for row in chat::messages(&ctx.db.pool, thread).await? {
        let v: Value = ctx.cipher.dec_json(&row.content)?;
        match serde_json::from_value::<Msg>(v) {
            Ok(m) => out.push(m),
            Err(e) => tracing::warn!(thread = %thread, "unreadable chat message skipped: {e}"),
        }
    }
    Ok(out)
}

/// Open questions of a thread, only while it waits for answers.
pub fn open_questions(t: &Thread, msgs: &[Msg]) -> Vec<Value> {
    if t.row.run_state == INTERRUPTED {
        message::interrupts(msgs)
    } else {
        Vec::new()
    }
}

/// The thread as the API shows it (with its history).
pub async fn detail_json(ctx: &AppContext, t: &Thread) -> Result<Value, ApiError> {
    let msgs = messages(ctx, t.id()).await?;
    let mut v = t.summary_json();
    v["run_error"] = json!(t.run_error);
    v["messages"] = json!(message::history(&msgs));
    v["interrupts"] = json!(open_questions(t, &msgs));
    Ok(v)
}

/// The `snapshot` event of the stream.
pub async fn snapshot_json(ctx: &AppContext, t: &Thread) -> Result<Value, ApiError> {
    let msgs = messages(ctx, t.id()).await?;
    Ok(json!({
        "thread_id": t.id(),
        "messages": message::history(&msgs),
        "interrupts": open_questions(t, &msgs),
        "run_status": t.run_status(),
        "run_error": t.run_error,
    }))
}

/// Ends a running run. False when it was not running any more (cancelled, replaced).
pub async fn finish_run(
    ctx: &AppContext,
    thread: Uuid,
    run_id: Uuid,
    state: &str,
    error: Option<&str>,
) -> Result<bool, ApiError> {
    let sealed = match error {
        Some(e) => Some(ctx.cipher.enc_str(e)?),
        None => None,
    };
    Ok(chat::finish_run(&ctx.db.pool, thread, run_id, state, sealed.as_deref()).await?)
}
