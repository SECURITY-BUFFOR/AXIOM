//! The chat API: threads of the signed-in user, starting a run (first message, next message or
//! answers to the assistant's questions), cancelling, deleting and the event stream.

use std::collections::HashMap;

use axiom_core::access::Caller;
use axiom_core::projects::ProjectService;
use axiom_core::{ApiError, AppContext};
use bytes::Bytes;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::briefing::{self, Setup};
use crate::config::{self, ModelConfig};
use crate::engine::{self, RunPlan};
use crate::live;
use crate::message::{self, Msg, Role, ToolResult};
use crate::store::{self, Mode, Thread};
use crate::workspace::{ProjectView, shorten};

/// Longest message a user can send.
const MAX_MESSAGE_CHARS: usize = 100_000;
const TITLE_CHARS: usize = 80;

/// The assistant is switched on and has a model.
pub fn ensure_enabled(ctx: &AppContext) -> Result<(), ApiError> {
    if !ctx.config.get_bool("AI_AGENT_ENABLED") {
        return Err(ApiError::permission_denied_code(
            "The AI assistant is switched off on this instance.",
            "ai_disabled",
        ));
    }
    if config::models(ctx, false).is_empty() {
        return Err(ApiError::permission_denied_code(
            "The AI assistant has no language model configured.",
            "ai_disabled",
        ));
    }
    Ok(())
}

/// The caller's threads (of one project), most recently active first. What the assistant wrote
/// is made of the project's content, so chats of projects he may not see any more are left out.
pub async fn list(
    ctx: &AppContext,
    caller: &Caller,
    project: Option<Uuid>,
) -> Result<Vec<Value>, ApiError> {
    ensure_enabled(ctx)?;
    let mut visible: HashMap<Uuid, bool> = HashMap::new();
    let mut out = Vec::new();
    for t in store::list_own(ctx, caller, project).await? {
        if let Some(p) = t.row.project_id {
            let known = visible.get(&p).copied();
            let sees = match known {
                Some(sees) => sees,
                None => match ProjectService::get_visible(ctx, caller, p).await {
                    Ok(_) => true,
                    Err(e) if e.status == 404 => false,
                    Err(e) => return Err(e),
                },
            };
            visible.insert(p, sees);
            if !sees {
                continue;
            }
        }
        out.push(t.summary_json());
    }
    Ok(out)
}

pub async fn get(ctx: &AppContext, caller: &Caller, id: Uuid) -> Result<Thread, ApiError> {
    store::load_own(ctx, caller, id).await
}

/// A thread to read: its project must still be visible to the caller.
async fn get_readable(ctx: &AppContext, caller: &Caller, id: Uuid) -> Result<Thread, ApiError> {
    ensure_enabled(ctx)?;
    let t = get(ctx, caller, id).await?;
    if let Some(p) = t.row.project_id {
        ProjectService::get_visible(ctx, caller, p).await?;
    }
    Ok(t)
}

/// The thread with its history and open questions.
pub async fn detail(ctx: &AppContext, caller: &Caller, id: Uuid) -> Result<Value, ApiError> {
    let t = get_readable(ctx, caller, id).await?;
    store::detail_json(ctx, &t).await
}

/// Deletes a thread (a running run is cancelled first).
pub async fn delete(ctx: &AppContext, caller: &Caller, id: Uuid) -> Result<(), ApiError> {
    let t = get(ctx, caller, id).await?;
    stop_run(ctx, &t).await?;
    axiom_db::chat::delete_thread(&ctx.db.pool, t.id()).await?;
    Ok(())
}

/// Cancels the running run; `None` when nothing runs.
pub async fn cancel(ctx: &AppContext, caller: &Caller, id: Uuid) -> Result<Option<Uuid>, ApiError> {
    let t = get(ctx, caller, id).await?;
    stop_run(ctx, &t).await
}

async fn stop_run(ctx: &AppContext, t: &Thread) -> Result<Option<Uuid>, ApiError> {
    let Some(run_id) = t.row.run_id.filter(|_| t.is_running()) else {
        return Ok(None);
    };
    if !store::finish_run(ctx, t.id(), run_id, store::CANCELLED, None).await? {
        return Ok(None);
    }
    live::request_cancel(ctx, t.id(), run_id).await;
    live::emit_status(ctx, t.id(), run_id, store::CANCELLED, None, Vec::new()).await;
    Ok(Some(run_id))
}

/// The event stream of one of the caller's threads.
pub async fn stream(
    ctx: &AppContext,
    caller: &Caller,
    id: Uuid,
) -> Result<mpsc::Receiver<Bytes>, ApiError> {
    let t = get_readable(ctx, caller, id).await?;
    Ok(live::follow(ctx.clone(), t.id()))
}

/// A parsed start request.
struct StartRequest {
    thread: Option<Uuid>,
    mode: Option<Mode>,
    /// `Some(None)`: the default model was asked for explicitly.
    model: Option<Option<String>>,
    project: Option<Uuid>,
    messages: Vec<String>,
    answers: Vec<(String, String)>,
    context: Option<Map<String, Value>>,
}

fn parse_uuid_field(v: Option<&Value>, field: &str) -> Result<Option<Uuid>, ApiError> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(Value::String(s)) => Uuid::parse_str(s)
            .map(Some)
            .map_err(|_| ApiError::field(field, "Not a valid id.")),
        Some(_) => Err(ApiError::field(field, "Not a valid id.")),
    }
}

fn parse_request(input: &Map<String, Value>) -> Result<StartRequest, ApiError> {
    let mode = match input.get("agent") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(Mode::parse(s).ok_or_else(|| {
            ApiError::field("agent", "Use project_ask (read only) or project_agent.")
        })?),
        Some(_) => {
            return Err(ApiError::field(
                "agent",
                "Use project_ask (read only) or project_agent.",
            ));
        }
    };
    let model = match input.get("model") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) if s.is_empty() => Some(None),
        Some(Value::String(s)) => Some(Some(s.clone())),
        Some(_) => return Err(ApiError::field("model", "Expected a model id.")),
    };
    let messages = match input.get("messages") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => {
            let mut out = Vec::new();
            for m in a {
                let text = m
                    .as_str()
                    .or_else(|| m.get("text").and_then(Value::as_str))
                    .ok_or_else(|| ApiError::field("messages", "Messages are texts."))?;
                if text.chars().count() > MAX_MESSAGE_CHARS {
                    return Err(ApiError::field("messages", "The message is too long."));
                }
                if !text.trim().is_empty() {
                    out.push(text.to_string());
                }
            }
            out
        }
        Some(_) => return Err(ApiError::field("messages", "Expected a list of texts.")),
    };
    let answers = match input.get("resume") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Object(m)) => m
            .iter()
            .map(|(k, v)| {
                let answer = match v {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                };
                (k.clone(), answer)
            })
            .collect(),
        Some(_) => {
            return Err(ApiError::field(
                "resume",
                "Expected an object: question id → answer.",
            ));
        }
    };
    let context = match input.get("context") {
        Some(Value::Object(m)) => Some(m.clone()),
        _ => None,
    };
    Ok(StartRequest {
        thread: parse_uuid_field(input.get("id"), "id")?,
        mode,
        model,
        project: parse_uuid_field(input.get("project"), "project")?,
        messages,
        answers,
        context,
    })
}

/// A model a user may choose (hidden models are not).
fn chosen_model(ctx: &AppContext, id: &str) -> Result<ModelConfig, ApiError> {
    config::models(ctx, false)
        .into_iter()
        .find(|m| m.id == id)
        .ok_or_else(|| ApiError::field("model", "Unknown model."))
}

fn effective_model(ctx: &AppContext, id: Option<&str>) -> Result<ModelConfig, ApiError> {
    match id {
        Some(id) => config::find(ctx, id).ok_or_else(|| {
            ApiError::field(
                "model",
                "The model of this chat is no longer configured; choose another one.",
            )
        }),
        None => config::default_model(ctx).ok_or_else(|| {
            ApiError::bad_request("The AI assistant has no language model configured.")
        }),
    }
}

/// Starts a run: `{thread_id, run_id}`.
pub async fn start(
    ctx: &AppContext,
    caller: &Caller,
    input: &Map<String, Value>,
) -> Result<Value, ApiError> {
    ensure_enabled(ctx)?;
    let req = parse_request(input)?;
    if req.messages.is_empty() && req.answers.is_empty() {
        return Err(ApiError::field(
            "messages",
            "Write a message or answer the assistant's question.",
        ));
    }
    if !req.answers.is_empty() && req.thread.is_none() {
        return Err(ApiError::field(
            "id",
            "Answers need the id of the chat that asked.",
        ));
    }
    if let Some(Some(m)) = &req.model {
        chosen_model(ctx, m)?;
    }

    let existing = match req.thread {
        Some(id) => Some(get(ctx, caller, id).await?),
        None => None,
    };
    let project_id = match &existing {
        Some(t) => t.row.project_id.ok_or_else(ApiError::not_found)?,
        None => req
            .project
            .ok_or_else(|| ApiError::field("project", "This field is required."))?,
    };
    let mode = req
        .mode
        .or(existing.as_ref().map(Thread::mode))
        .unwrap_or(Mode::Ask);
    let model_id: Option<String> = match &req.model {
        Some(m) => m.clone(),
        None => existing.as_ref().and_then(|t| t.row.model_id.clone()),
    };
    let model = effective_model(ctx, model_id.as_deref())?;

    // Access: the project must be visible; Agent mode needs write access.
    let project = ProjectService::get_visible(ctx, caller, project_id).await?;
    if mode.writes() && ProjectService::require_content_write(ctx, caller, &project).is_err() {
        return Err(ApiError::permission_denied_code(
            "You cannot change this project, so only Ask mode (read only) is available.",
            "agent_not_allowed",
        ));
    }

    // Answers must match the open questions.
    let history = match &existing {
        Some(t) => message::without_declined(store::messages(ctx, t.id()).await?),
        None => Vec::new(),
    };
    let open: Vec<String> = match &existing {
        Some(t) => store::open_questions(t, &history)
            .iter()
            .filter_map(|q| q["id"].as_str().map(str::to_string))
            .collect(),
        None => Vec::new(),
    };
    for (qid, _) in &req.answers {
        if !open.contains(qid) {
            return Err(ApiError::field(
                "resume",
                "There is no open question with this id.",
            ));
        }
    }

    let is_new = existing.is_none();
    let thread = match existing {
        Some(t) => t,
        None => {
            let title = shorten(req.messages[0].trim(), TITLE_CHARS);
            let sealed = ctx.cipher.enc_str(&title)?;
            let row = axiom_db::chat::insert_thread(
                &ctx.db.pool,
                &axiom_db::chat::NewThread {
                    user_id: caller.id(),
                    project_id: Some(project_id),
                    title: &sealed,
                    agent: mode.api_name(),
                    model_id: model_id.as_deref(),
                },
            )
            .await?;
            store::open_thread(ctx, row)?
        }
    };

    let run_id = Uuid::new_v4();
    if !axiom_db::chat::claim_run(&ctx.db.pool, thread.id(), run_id).await? {
        return Err(ApiError::new(
            409,
            "The assistant is still working in this chat. Wait for it or stop it first.",
            "thread_busy",
        ));
    }

    let setup = Setup::current(ctx, &model);
    let view = ProjectView::new(ctx, caller, project_id);
    let prepared = async {
        if !is_new && (req.mode.is_some() || req.model.is_some()) {
            let model = model_id.as_deref();
            axiom_db::chat::set_agent_model(&ctx.db.pool, thread.id(), mode.api_name(), model)
                .await?;
        }
        record_input(&view, &thread, run_id, &history, &req, mode, &setup).await
    };
    if let Err(e) = prepared.await {
        let _ =
            store::finish_run(ctx, thread.id(), run_id, store::FAILED, Some(&e.message())).await;
        return Err(e);
    }

    engine::spawn(RunPlan {
        ctx: ctx.clone(),
        caller: caller.clone(),
        thread_id: thread.id(),
        project_id,
        run_id,
        mode,
        model,
        setup,
    });
    Ok(json!({"thread_id": thread.id(), "run_id": run_id}))
}

/// Stores the answers (as results of the question calls) and the new messages after a situation
/// block. Questions left open by a new message are closed as unanswered.
async fn record_input(
    view: &ProjectView<'_>,
    thread: &Thread,
    run_id: Uuid,
    history: &[Msg],
    req: &StartRequest,
    mode: Mode,
    setup: &Setup,
) -> Result<(), ApiError> {
    let ctx = view.ctx;
    let open = if thread.row.run_state == store::INTERRUPTED {
        message::interrupts(history)
    } else {
        Vec::new()
    };
    for q in &open {
        let qid = q["id"].as_str().unwrap_or_default();
        let answer = req
            .answers
            .iter()
            .find(|(id, _)| id == qid)
            .map(|(_, a)| a.trim().to_string());
        let (status, content, output) = match answer {
            Some(a) if !a.is_empty() => (
                "success",
                format!("Answer from the user: {a}"),
                json!({"answer": a}),
            ),
            _ => (
                "error",
                "The user did not answer this question.".to_string(),
                json!({"error": "Not answered."}),
            ),
        };
        store::append(
            ctx,
            thread.id(),
            run_id,
            &Msg::tool(ToolResult {
                tool_call_id: qid.to_string(),
                name: crate::toolbox::QUESTION_TOOL.into(),
                status: status.into(),
                content,
                output,
            }),
        )
        .await?;
    }
    // The settings or AXIOM itself changed since the last run (or this chat is new).
    let known = history.iter().rev().find(|m| m.role == Role::Setup);
    if known.is_none_or(|m| m.text != setup.text()) {
        store::append(
            ctx,
            thread.id(),
            run_id,
            &Msg::new(Role::Setup, setup.text()),
        )
        .await?;
    }
    if !req.messages.is_empty() || mode != thread.mode() {
        let situation = briefing::situation(view, mode, req.context.as_ref(), history).await?;
        store::append(
            ctx,
            thread.id(),
            run_id,
            &Msg::new(Role::Context, situation),
        )
        .await?;
    }
    for m in &req.messages {
        store::append(ctx, thread.id(), run_id, &Msg::new(Role::User, m.clone())).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_parsing() {
        let r = parse_request(
            json!({"agent": "project_agent", "messages": ["hi", "  "], "model": null,
                   "resume": {"q1": "Yes"}, "context": {"finding_id": null}})
            .as_object()
            .unwrap(),
        )
        .unwrap();
        assert_eq!(r.mode, Some(Mode::Agent));
        assert_eq!(r.messages, ["hi"]);
        assert_eq!(r.model, Some(None));
        assert_eq!(r.answers, [("q1".to_string(), "Yes".to_string())]);
        assert!(parse_request(json!({"agent": "nope"}).as_object().unwrap()).is_err());
        assert!(parse_request(json!({"messages": "x"}).as_object().unwrap()).is_err());
        assert!(parse_request(json!({"id": "x"}).as_object().unwrap()).is_err());
    }
}
