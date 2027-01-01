//! Conversation messages as stored (encrypted) per thread. Provider independent; Anthropic
//! content blocks are kept in `raw` so thinking blocks can be sent back unchanged.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::store;
use crate::toolbox::QUESTION_TOOL;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
    Tool,
    /// Situation block before a user message; sent as user text, hidden in the UI.
    Context,
    /// From here on the model works with another system prompt or other tools (the text says
    /// which). Thoughts from before belong to the earlier ones and are not sent any more.
    Setup,
    /// The model declined to answer the last user message (see [`without_declined`]).
    Declined,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub args: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolResult {
    pub tool_call_id: String,
    pub name: String,
    /// `success` or `error`.
    pub status: String,
    /// What the model reads.
    pub content: String,
    /// Structured result for the UI.
    #[serde(default)]
    pub output: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Msg {
    pub id: String,
    pub role: Role,
    #[serde(default)]
    pub timestamp: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_result: Option<ToolResult>,
    /// Provider content to replay unchanged (`raw_provider` names the provider).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_provider: Option<String>,
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

impl Msg {
    pub fn new(role: Role, text: impl Into<String>) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            role,
            timestamp: now(),
            text: text.into(),
            reasoning: String::new(),
            tool_calls: vec![],
            tool_result: None,
            raw: None,
            raw_provider: None,
        }
    }

    pub fn tool(result: ToolResult) -> Self {
        let mut m = Self::new(Role::Tool, "");
        m.id = format!("{}:result", result.tool_call_id);
        m.tool_result = Some(result);
        m
    }
}

/// What the model gets of a chat. A message that it declined is left out, with its situation
/// block and all that followed: while it stays, the model declines every later message too.
pub fn without_declined(messages: Vec<Msg>) -> Vec<Msg> {
    let mut out: Vec<Msg> = Vec::new();
    for m in messages {
        if m.role != Role::Declined {
            out.push(m);
            continue;
        }
        let mut asked = false;
        while let Some(last) = out.pop() {
            asked |= last.role == Role::User;
            if asked && last.role == Role::Context {
                break;
            }
        }
    }
    out
}

/// The result of a tool call among the messages after it (`None` while open). It stands before
/// the next answer of the model; behind that, another call can have the same id, because some
/// servers count from zero in every answer.
pub fn tool_result<'a>(after: &'a [Msg], call: &ToolCall) -> Option<&'a ToolResult> {
    after
        .iter()
        .take_while(|m| m.role != Role::Assistant)
        .filter_map(|m| m.tool_result.as_ref())
        .find(|r| r.tool_call_id == call.id)
}

/// The calls of the last answer that have no result.
pub fn open_calls(messages: &[Msg]) -> Vec<&ToolCall> {
    let Some(last) = messages.iter().rposition(|m| m.role == Role::Assistant) else {
        return vec![];
    };
    messages[last]
        .tool_calls
        .iter()
        .filter(|c| tool_result(&messages[last + 1..], c).is_none())
        .collect()
}

/// Questions the model asked in its last message that have no answer yet (the run waits for
/// them). The API calls them interrupts, with `interrupt_type` set to `question`.
pub fn interrupts(messages: &[Msg]) -> Vec<Value> {
    open_calls(messages)
        .into_iter()
        .filter(|c| c.name == QUESTION_TOOL)
        .map(|c| {
            let choices: Vec<Value> = c.args["choices"]
                .as_array()
                .map(|a| a.iter().filter(|v| v.is_string()).cloned().collect())
                .unwrap_or_default();
            json!({"id": c.id, "value": {
                "interrupt_type": "question",
                "question": c.args["question"].as_str().unwrap_or(""),
                "options": choices,
            }})
        })
        .collect()
}

/// How a call is shown whose run ended before its result was known.
pub fn stopped_call(id: &str) -> Value {
    json!({"id": id, "status": "error", "output": {"error": "Stopped before the result was known."}})
}

/// Chat history as shown in the UI: user and assistant text, and one entry per tool call.
pub fn history(messages: &[Msg], run_state: &str) -> Vec<Value> {
    // Somebody works on the open calls of the last answer, or they wait for the user.
    let alive = run_state == store::RUNNING || run_state == store::INTERRUPTED;
    let last = messages.iter().rposition(|m| m.role == Role::Assistant);
    let mut out = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        match m.role {
            Role::User | Role::Assistant => {
                if !m.text.is_empty() || !m.reasoning.is_empty() {
                    out.push(text_entry(m));
                }
                for c in &m.tool_calls {
                    let result = tool_result(&messages[i + 1..], c);
                    let mut call = tool_call_json(m, c, result);
                    if result.is_none() && !(alive && Some(i) == last) {
                        let stopped = stopped_call(&c.id);
                        call["status"] = stopped["status"].clone();
                        call["output"] = stopped["output"].clone();
                    }
                    out.push(json!({
                        "id": c.id,
                        "role": "tool",
                        "timestamp": m.timestamp,
                        "tool_call": call,
                    }));
                }
            }
            Role::Tool | Role::Context | Role::Setup | Role::Declined => {}
        }
    }
    out
}

pub fn text_entry(m: &Msg) -> Value {
    let mut v = json!({
        "id": m.id,
        "role": if m.role == Role::User { "user" } else { "assistant" },
        "timestamp": m.timestamp,
    });
    if !m.text.is_empty() {
        v["text"] = json!(m.text);
    }
    if !m.reasoning.is_empty() {
        v["reasoning"] = json!(m.reasoning);
    }
    v
}

pub fn tool_call_json(m: &Msg, c: &ToolCall, result: Option<&ToolResult>) -> Value {
    json!({
        "id": c.id,
        "name": c.name,
        "args": c.args,
        "status": result.map(|r| r.status.as_str()).unwrap_or("pending"),
        "timestamp": m.timestamp,
        "output": result.map(|r| r.output.clone()).unwrap_or(Value::Null),
    })
}
