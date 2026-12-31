//! One run of the assistant: the model is called, its tool calls are carried out and their
//! results stored, and the model is called again, until it answers without tools, asks the
//! user a question, fails, is cancelled or reaches the step limit.
//!
//! While a run executes, a watcher refreshes its heartbeat and listens for cancel requests
//! (from any server process, over the collaboration bus). A run whose heartbeat stops is
//! treated as failed by readers (see `store`).

use std::sync::OnceLock;
use std::time::Duration;

use axiom_core::AppContext;
use axiom_core::access::Caller;
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::briefing::{self, Setup};
use crate::config::{self, ModelConfig};
use crate::live;
use crate::llm::{self, Delta, LlmRequest, Stop};
use crate::message::{self, Msg, Role};
use crate::store::{self, Mode};
use crate::toolbox::{self, Budget, Env, Offer, QUESTION_TOOL, WRITE_TOOLS};
use crate::workspace::ProjectView;

/// Model calls per run (helpers and image descriptions included).
pub const MAX_STEPS: usize = 60;
/// Model calls of one helper.
const HELPER_STEPS: usize = 20;
const HEARTBEAT_EVERY: Duration = Duration::from_secs(15);
const DECLINED: &str = "The model declined to answer this message. The message is left out of \
    what the model gets, so you can go on with another one.";

/// The HTTP client for model APIs (one per process).
pub fn http() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(llm::http_client)
}

/// Everything a run needs.
pub struct RunPlan {
    pub ctx: AppContext,
    pub caller: Caller,
    pub thread_id: Uuid,
    pub project_id: Uuid,
    pub run_id: Uuid,
    pub mode: Mode,
    pub model: ModelConfig,
    pub setup: Setup,
}

enum End {
    Completed,
    Interrupted(Vec<Value>),
    Failed(String),
    /// Cancelled or replaced: whoever stopped it has ended it already.
    Stopped,
}

/// Starts a run in the background (the run has been claimed in the database).
pub fn spawn(plan: RunPlan) {
    tokio::spawn(async move {
        let cancel = CancellationToken::new();
        let watcher = tokio::spawn(watch(
            plan.ctx.clone(),
            plan.thread_id,
            plan.run_id,
            cancel.clone(),
        ));
        let end = match steps(&plan, &cancel).await {
            Ok(end) => end,
            Err(e) => End::Failed(format!(
                "The assistant stopped on an error: {}",
                e.message()
            )),
        };
        watcher.abort();
        finish(&plan, end).await;
    });
}

/// Heartbeat and cancel requests of a run.
async fn watch(ctx: AppContext, thread: Uuid, run_id: Uuid, cancel: CancellationToken) {
    let mut bus = ctx.collab.subscribe();
    let control = live::control_topic(thread);
    let mut tick = tokio::time::interval(HEARTBEAT_EVERY);
    tick.tick().await;
    loop {
        tokio::select! {
            got = bus.recv() => match got {
                Ok(env) => {
                    if env.topic == control && env.message["run_id"] == json!(run_id) {
                        cancel.cancel();
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return,
            },
            _ = tick.tick() => {
                match axiom_db::chat::heartbeat(&ctx.db.pool, thread, run_id).await {
                    Ok(false) => {
                        cancel.cancel();
                        return;
                    }
                    Ok(true) => {}
                    Err(e) => tracing::warn!("assistant heartbeat failed: {e}"),
                }
            }
            _ = cancel.cancelled() => return,
        }
    }
}

async fn finish(plan: &RunPlan, end: End) {
    let ctx = &plan.ctx;
    let (state, error, interrupts) = match end {
        End::Stopped => return,
        End::Completed => (store::COMPLETED, None, Vec::new()),
        End::Interrupted(q) => (store::INTERRUPTED, None, q),
        End::Failed(e) => (store::FAILED, Some(e), Vec::new()),
    };
    match store::finish_run(ctx, plan.thread_id, plan.run_id, state, error.as_deref()).await {
        Ok(true) => {
            if !interrupts.is_empty() {
                live::emit(
                    ctx,
                    plan.thread_id,
                    plan.run_id,
                    "interrupt",
                    json!(interrupts),
                )
                .await;
            }
            live::emit_status(
                ctx,
                plan.thread_id,
                plan.run_id,
                state,
                error.as_deref(),
                interrupts,
            )
            .await;
        }
        Ok(false) => {}
        Err(e) => tracing::warn!("could not end assistant run: {}", e.message()),
    }
}

/// Streams model output as `text` events (deltas that arrive together are merged). True when
/// there was any.
async fn forward(
    ctx: AppContext,
    thread: Uuid,
    run_id: Uuid,
    msg_id: String,
    timestamp: String,
    mut rx: mpsc::UnboundedReceiver<Delta>,
) -> bool {
    let mut any = false;
    while let Some(first) = rx.recv().await {
        let (mut text, mut reasoning) = (String::new(), String::new());
        let mut add = |d: Delta| match d {
            Delta::Text(t) => text.push_str(&t),
            Delta::Reasoning(r) => reasoning.push_str(&r),
        };
        add(first);
        while let Ok(more) = rx.try_recv() {
            add(more);
        }
        let mut content = json!({"id": msg_id, "role": "assistant", "timestamp": timestamp});
        if !text.is_empty() {
            content["text"] = json!(text);
        }
        if !reasoning.is_empty() {
            content["reasoning"] = json!(reasoning);
        }
        live::emit(&ctx, thread, run_id, "text", content).await;
        any = true;
    }
    any
}

fn stop_problem(stop: &Stop, has_text: bool) -> Option<String> {
    match stop {
        Stop::MaxTokens => {
            Some("The answer was cut off because it reached the model's output limit.".into())
        }
        Stop::Other(s) if !has_text => Some(format!("The model stopped without an answer ({s}).")),
        _ if !has_text => Some("The model returned an empty answer.".into()),
        _ => None,
    }
}

async fn steps(plan: &RunPlan, cancel: &CancellationToken) -> Result<End, axiom_core::ApiError> {
    let ctx = &plan.ctx;
    let budget = Budget::new(MAX_STEPS);
    let view = ProjectView::new(ctx, &plan.caller, plan.project_id);
    loop {
        if cancel.is_cancelled() {
            return Ok(End::Stopped);
        }
        // Looked up again each step: the user can lose the project meanwhile.
        if let Err(e) = view.project().await {
            return Ok(End::Failed(format!(
                "The project cannot be read any more: {}",
                e.message()
            )));
        }
        if !budget.take() {
            return Ok(End::Failed(format!(
                "The assistant stopped after {} steps. Send a message to let it continue.",
                budget.max()
            )));
        }
        let history = message::without_declined(store::messages(ctx, plan.thread_id).await?);
        let mut reply = Msg::new(Role::Assistant, "");
        let (tx, rx) = mpsc::unbounded_channel();
        let fwd = tokio::spawn(forward(
            ctx.clone(),
            plan.thread_id,
            plan.run_id,
            reply.id.clone(),
            reply.timestamp.clone(),
            rx,
        ));
        let req = LlmRequest {
            system: &plan.setup.system,
            messages: &history,
            tools: &plan.setup.tools,
            images: &[],
        };
        let res = tokio::select! {
            r = llm::complete(http(), &plan.model, &req, &tx) => Some(r),
            _ = cancel.cancelled() => None,
        };
        drop(tx);
        let streamed = fwd.await.unwrap_or_default();
        let r = match res {
            None => return Ok(End::Stopped),
            Some(Err(e)) => {
                return Ok(End::Failed(format!(
                    "The language model could not be used: {e}"
                )));
            }
            Some(Ok(r)) => r,
        };
        if r.stop == Stop::Refusal {
            // It can decline in the middle of an answer: no call of it is carried out.
            store::append(ctx, plan.thread_id, &Msg::new(Role::Declined, "")).await?;
            if streamed {
                live::emit(
                    ctx,
                    plan.thread_id,
                    plan.run_id,
                    "text",
                    json!({"id": reply.id, "role": "assistant", "timestamp": reply.timestamp,
                           "text": "", "reasoning": "", "replace": true}),
                )
                .await;
            }
            return Ok(End::Failed(DECLINED.into()));
        }
        reply.text = r.text;
        reply.reasoning = r.reasoning;
        reply.tool_calls = r.tool_calls;
        if plan.model.is_anthropic() {
            reply.raw = r.raw;
            reply.raw_provider = Some("anthropic".into());
        }
        let has_text = !reply.text.trim().is_empty();
        if has_text || !reply.reasoning.is_empty() || !reply.tool_calls.is_empty() {
            store::append(ctx, plan.thread_id, &reply).await?;
        }
        if has_text || !reply.reasoning.is_empty() {
            // The complete texts (fixes clients that joined while it streamed).
            live::emit(
                ctx,
                plan.thread_id,
                plan.run_id,
                "text",
                json!({"id": reply.id, "role": "assistant", "timestamp": reply.timestamp,
                       "text": reply.text, "reasoning": reply.reasoning, "replace": true}),
            )
            .await;
        }
        if reply.tool_calls.is_empty() {
            return Ok(match stop_problem(&r.stop, has_text) {
                Some(p) => End::Failed(p),
                None => End::Completed,
            });
        }
        for c in &reply.tool_calls {
            live::emit(
                ctx,
                plan.thread_id,
                plan.run_id,
                "tool_call",
                message::tool_call_json(&reply, c, None),
            )
            .await;
        }
        let mut asked = false;
        let env = Env {
            ctx,
            caller: &plan.caller,
            project_id: plan.project_id,
            mode: plan.mode,
            model: &plan.model,
            budget: &budget,
            cancel,
            helper: false,
        };
        for c in &reply.tool_calls {
            let result = if c.name == QUESTION_TOOL {
                if c.args["question"]
                    .as_str()
                    .is_some_and(|q| !q.trim().is_empty())
                {
                    asked = true;
                    continue;
                }
                crate::message::ToolResult {
                    tool_call_id: c.id.clone(),
                    name: c.name.clone(),
                    status: "error".into(),
                    content: "The argument \"question\" is required.".into(),
                    output: json!({"error": "No question given."}),
                }
            } else if WRITE_TOOLS.contains(&c.name.as_str()) {
                // Writes are not interrupted half-way; cancelling takes effect after them.
                if cancel.is_cancelled() {
                    return Ok(End::Stopped);
                }
                toolbox::execute(&env, c).await
            } else {
                tokio::select! {
                    r = toolbox::execute(&env, c) => r,
                    _ = cancel.cancelled() => return Ok(End::Stopped),
                }
            };
            store::append(ctx, plan.thread_id, &Msg::tool(result.clone())).await?;
            live::emit(
                ctx,
                plan.thread_id,
                plan.run_id,
                "tool_call_status",
                json!({"id": c.id, "status": result.status, "output": result.output}),
            )
            .await;
        }
        if asked {
            let msgs = store::messages(ctx, plan.thread_id).await?;
            return Ok(End::Interrupted(message::interrupts(&msgs)));
        }
    }
}

/// A helper run (the `delegate` tool): fresh context, reading tools only, nothing stored but
/// its final answer (which becomes the tool result).
pub async fn run_helper(env: &Env<'_>, task: &str) -> Result<String, String> {
    let vision = config::vision_for(env.ctx, env.model).is_some();
    let system = briefing::helper_prompt(vision);
    let tools = toolbox::specs(Offer {
        helper: true,
        vision,
    });
    let helper_env = Env {
        ctx: env.ctx,
        caller: env.caller,
        project_id: env.project_id,
        mode: env.mode,
        model: env.model,
        budget: env.budget,
        cancel: env.cancel,
        helper: true,
    };
    let mut msgs = vec![Msg::new(Role::User, task)];
    for _ in 0..HELPER_STEPS {
        if env.cancel.is_cancelled() {
            return Err("Cancelled.".into());
        }
        if !env.budget.take() {
            return Err("The step limit of this run is reached; the helper stopped.".into());
        }
        let req = LlmRequest {
            system: &system,
            messages: &msgs,
            tools: &tools,
            images: &[],
        };
        let (tx, _rx) = mpsc::unbounded_channel();
        let r = tokio::select! {
            r = llm::complete(http(), env.model, &req, &tx) => r.map_err(|e| format!("The helper's model call failed: {e}"))?,
            _ = env.cancel.cancelled() => return Err("Cancelled.".into()),
        };
        if r.stop == Stop::Refusal {
            return Err("The model declined this task.".into());
        }
        let mut a = Msg::new(Role::Assistant, r.text);
        a.reasoning = r.reasoning;
        a.tool_calls = r.tool_calls;
        if env.model.is_anthropic() {
            a.raw = r.raw;
            a.raw_provider = Some("anthropic".into());
        }
        let calls = a.tool_calls.clone();
        let text = a.text.clone();
        msgs.push(a);
        if calls.is_empty() {
            return if text.trim().is_empty() {
                Err("The helper gave no answer.".into())
            } else {
                Ok(text)
            };
        }
        for c in &calls {
            let res = toolbox::execute(&helper_env, c).await;
            msgs.push(Msg::tool(res));
        }
    }
    Err("The helper did not finish within its step limit.".into())
}
