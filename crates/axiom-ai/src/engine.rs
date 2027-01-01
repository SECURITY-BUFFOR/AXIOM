//! One run of the assistant: the model is called, its tool calls are carried out and their
//! results stored, and the model is called again, until it answers without tools, asks the
//! user a question, fails, is cancelled or reaches the step limit.
//!
//! While a run executes, a watcher refreshes its heartbeat and listens for cancel requests
//! (from any server process, over the collaboration bus). A run whose heartbeat stops is
//! treated as failed by readers (see `store`).

use std::sync::OnceLock;
use std::time::Duration;

use axiom_core::access::Caller;
use axiom_core::users::UserService;
use axiom_core::{ApiError, AppContext};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::assistant;
use crate::briefing::{self, Setup};
use crate::config::{self, ModelConfig};
use crate::live;
use crate::llm::{self, Delta, LlmRequest, Stop};
use crate::message::{self, Msg, Role, ToolResult};
use crate::store::{self, Mode};
use crate::toolbox::{self, Budget, Env, Offer, QUESTION_TOOL, WRITE_TOOLS};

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
    CLIENT.get_or_init(|| llm::http_client(llm::READ_TIMEOUT))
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

impl From<ApiError> for End {
    fn from(e: ApiError) -> End {
        End::Failed(format!(
            "The assistant stopped on an error: {}",
            e.message()
        ))
    }
}

impl RunPlan {
    /// Stores a message of this run. A later run ends this one.
    async fn keep(&self, m: &Msg) -> Result<(), End> {
        if store::append(&self.ctx, self.thread_id, self.run_id, m).await? {
            Ok(())
        } else {
            Err(End::Stopped)
        }
    }

    async fn emit(&self, kind: &str, content: Value) {
        live::emit(&self.ctx, self.thread_id, self.run_id, kind, content).await;
    }

    /// What a tool call of this run works with, for the user as he is now.
    fn env<'a>(
        &'a self,
        caller: &'a Caller,
        budget: &'a Budget,
        cancel: &'a CancellationToken,
    ) -> Env<'a> {
        Env {
            ctx: &self.ctx,
            caller,
            thread_id: self.thread_id,
            run_id: self.run_id,
            project_id: self.project_id,
            mode: self.mode,
            model: &self.model,
            budget,
            cancel,
            helper: false,
        }
    }
}

/// Aborts its task when it is dropped, also when the run panics: without a heartbeat the run
/// then counts as failed after a minute.
struct Watcher(tokio::task::JoinHandle<()>);

impl Drop for Watcher {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Starts a run in the background (the run has been claimed in the database).
pub fn spawn(plan: RunPlan) {
    tokio::spawn(async move {
        let cancel = CancellationToken::new();
        let watcher = Watcher(tokio::spawn(watch(
            plan.ctx.clone(),
            plan.thread_id,
            plan.run_id,
            cancel.clone(),
        )));
        let (Ok(end) | Err(end)) = steps(&plan, &cancel).await;
        drop(watcher);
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
                    continue;
                }
                // The request to stop can be among the missed messages: ask the database.
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return,
            },
            _ = tick.tick() => {}
            _ = cancel.cancelled() => return,
        }
        match axiom_db::chat::heartbeat(&ctx.db.pool, thread, run_id).await {
            Ok(false) => {
                cancel.cancel();
                return;
            }
            Ok(true) => {}
            Err(e) => tracing::warn!("assistant heartbeat failed: {e}"),
        }
    }
}

/// Looks again, before a model call and before a tool, whether the run may go on: nobody stopped
/// it, the assistant and the model are still there, and so is the account. Returns the user with
/// the rights he has now.
async fn caller_now(env: &Env<'_>) -> Result<Caller, End> {
    let ctx = env.ctx;
    if env.cancel.is_cancelled()
        || !axiom_db::chat::heartbeat(&ctx.db.pool, env.thread_id, env.run_id)
            .await
            .map_err(ApiError::from)?
    {
        return Err(End::Stopped);
    }
    assistant::ensure_enabled(ctx).map_err(|e| End::Failed(e.message()))?;
    if config::find(ctx, &env.model.id).is_none() {
        return Err(End::Failed(
            "The model of this chat is no longer configured; choose another one.".into(),
        ));
    }
    match UserService::get(ctx, env.caller.id()).await? {
        Some(user) if user.is_active => Ok(Caller::new(user, env.caller.admin_enabled)),
        _ => Err(End::Failed("This account is not active any more.".into())),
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

/// Streams model output as `text` events (deltas that arrive together are merged) and returns
/// the text.
async fn forward(
    ctx: AppContext,
    thread: Uuid,
    run_id: Uuid,
    msg_id: String,
    timestamp: String,
    mut rx: mpsc::UnboundedReceiver<Delta>,
) -> String {
    let mut all = String::new();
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
            all.push_str(&text);
            content["text"] = json!(text);
        }
        if !reasoning.is_empty() {
            content["reasoning"] = json!(reasoning);
        }
        live::emit(&ctx, thread, run_id, "text", content).await;
    }
    all
}

fn stop_problem(stop: &Stop, has_text: bool) -> Option<String> {
    match stop {
        Stop::MaxTokens => {
            Some("The answer was cut off because it reached the model's output limit.".into())
        }
        Stop::ContextFull => Some(llm::TOO_LONG.into()),
        Stop::Other(s) if !has_text => Some(format!("The model stopped without an answer ({s}).")),
        _ if !has_text => Some("The model returned an empty answer.".into()),
        _ => None,
    }
}

async fn steps(plan: &RunPlan, cancel: &CancellationToken) -> Result<End, End> {
    let ctx = &plan.ctx;
    let budget = Budget::new(MAX_STEPS);
    loop {
        let caller = caller_now(&plan.env(&plan.caller, &budget, cancel)).await?;
        if let Err(e) = plan.env(&caller, &budget, cancel).view().project().await {
            return Err(End::Failed(format!(
                "The project cannot be read any more: {}",
                e.message()
            )));
        }
        if !budget.take() {
            return Err(End::Failed(format!(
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
            Some(Ok(r)) => r,
            broken => {
                // What the user has read already stays, and the model knows it too.
                if !streamed.trim().is_empty() {
                    reply.text = streamed;
                    plan.keep(&reply).await?;
                }
                return Err(match broken {
                    Some(Err(e)) => End::Failed(e.message),
                    _ => End::Stopped,
                });
            }
        };
        if r.stop == Stop::Refusal {
            // It can decline in the middle of an answer: no call of it is carried out.
            plan.keep(&Msg::new(Role::Declined, "")).await?;
            if !streamed.is_empty() {
                plan.emit(
                    "text",
                    json!({"id": reply.id, "role": "assistant", "timestamp": reply.timestamp,
                           "text": "", "reasoning": "", "replace": true}),
                )
                .await;
            }
            return Err(End::Failed(DECLINED.into()));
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
            plan.keep(&reply).await?;
        }
        if has_text || !reply.reasoning.is_empty() {
            // The complete texts (fixes clients that joined while it streamed).
            plan.emit(
                "text",
                json!({"id": reply.id, "role": "assistant", "timestamp": reply.timestamp,
                       "text": reply.text, "reasoning": reply.reasoning, "replace": true}),
            )
            .await;
        }
        if reply.tool_calls.is_empty() {
            return match stop_problem(&r.stop, has_text) {
                Some(p) => Err(End::Failed(p)),
                None => Ok(End::Completed),
            };
        }
        for c in &reply.tool_calls {
            plan.emit("tool_call", message::tool_call_json(&reply, c, None))
                .await;
        }
        let mut asked = false;
        for c in &reply.tool_calls {
            let result = if c.name == QUESTION_TOOL {
                let empty = c.args["question"]
                    .as_str()
                    .is_none_or(|q| q.trim().is_empty());
                if !empty && !asked {
                    asked = true;
                    continue;
                }
                // The user answers one question at a time; a second one would be closed with the
                // answer to the first.
                let error = if empty {
                    "The argument \"question\" is required."
                } else {
                    "Only one question can be open at a time. Ask this one after the answer."
                };
                ToolResult {
                    tool_call_id: c.id.clone(),
                    name: c.name.clone(),
                    status: "error".into(),
                    content: error.into(),
                    output: json!({"error": error}),
                }
            } else {
                let caller = caller_now(&plan.env(&caller, &budget, cancel)).await?;
                let env = plan.env(&caller, &budget, cancel);
                if WRITE_TOOLS.contains(&c.name.as_str()) {
                    // Writes are not interrupted half-way; cancelling takes effect after them.
                    toolbox::execute(&env, c).await
                } else {
                    tokio::select! {
                        r = toolbox::execute(&env, c) => r,
                        _ = cancel.cancelled() => return Err(End::Stopped),
                    }
                }
            };
            plan.keep(&Msg::tool(result.clone())).await?;
            plan.emit(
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

/// [`caller_now`] for a helper: its end is an error that the tool reports.
async fn helper_caller(env: &Env<'_>) -> Result<Caller, String> {
    caller_now(env).await.map_err(|end| match end {
        End::Failed(e) => e,
        _ => "Cancelled.".into(),
    })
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
    let mut msgs = vec![Msg::new(Role::User, task)];
    for _ in 0..HELPER_STEPS {
        helper_caller(env).await?;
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
            let caller = helper_caller(env).await?;
            let env = Env {
                caller: &caller,
                helper: true,
                ..*env
            };
            let res = toolbox::execute(&env, c).await;
            msgs.push(Msg::tool(res));
        }
    }
    Err("The helper did not finish within its step limit.".into())
}
