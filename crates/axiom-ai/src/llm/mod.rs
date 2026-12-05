//! Provider-independent chat completion with tool calls, streamed.
//!
//! `anthropic` uses the Anthropic Messages API; every other provider (openai, deepseek, mistral,
//! ollama, vllm, …) the OpenAI-compatible chat completions API.

pub mod anthropic;
pub mod openai;
pub mod sse;

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::sync::mpsc::UnboundedSender;

use crate::config::ModelConfig;
use crate::message::{Msg, ToolCall};

/// A tool offered to the model.
#[derive(Clone, Debug, Serialize)]
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub parameters: Value,
}

pub struct LlmRequest<'a> {
    pub system: &'a str,
    pub messages: &'a [Msg],
    pub tools: &'a [ToolSpec],
    /// Images for the last user message (vision calls).
    pub images: &'a [Image],
}

#[derive(Clone, Debug)]
pub struct Image {
    pub media_type: String,
    pub base64: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Delta {
    Text(String),
    Reasoning(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Stop {
    EndTurn,
    ToolUse,
    MaxTokens,
    /// The model or its safeguards declined.
    Refusal,
    Other(String),
}

#[derive(Clone, Debug)]
pub struct LlmResponse {
    pub text: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCall>,
    pub stop: Stop,
    /// Provider data to send back unchanged on later requests (Anthropic content blocks).
    pub raw: Option<Value>,
    pub model: String,
}

#[derive(Debug)]
pub struct LlmError {
    pub message: String,
    /// Rate limits, overload, server errors and connection failures before any output.
    pub retryable: bool,
    pub retry_after: Option<Duration>,
}

impl std::fmt::Display for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl LlmError {
    pub fn fatal(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: false,
            retry_after: None,
        }
    }

    fn from_status(
        status: reqwest::StatusCode,
        headers: &reqwest::header::HeaderMap,
        body: &str,
    ) -> Self {
        let detail = serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|v| {
                v.pointer("/error/message")
                    .or_else(|| v.get("message"))
                    .or_else(|| v.get("detail"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| body.chars().take(300).collect());
        let code = status.as_u16();
        Self {
            message: format!("model API error {code}: {detail}"),
            retryable: code == 408 || code == 409 || code == 429 || code >= 500,
            retry_after: headers
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
                .map(Duration::from_secs),
        }
    }
}

const READ_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_RETRIES: u32 = 2;

pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::limited(3))
        .build()
        .expect("http client")
}

/// Run one model call, streaming text and reasoning to `deltas`. Retries rate limits and
/// transient failures that happen before any output.
pub async fn complete(
    client: &reqwest::Client,
    cfg: &ModelConfig,
    req: &LlmRequest<'_>,
    deltas: &UnboundedSender<Delta>,
) -> Result<LlmResponse, LlmError> {
    let mut attempt = 0;
    loop {
        let res = if cfg.is_anthropic() {
            anthropic::complete(client, cfg, req, deltas).await
        } else {
            openai::complete(client, cfg, req, deltas).await
        };
        match res {
            Err(e) if e.retryable && attempt < MAX_RETRIES => {
                attempt += 1;
                let wait = e
                    .retry_after
                    .unwrap_or(Duration::from_secs(2u64.pow(attempt)))
                    .min(Duration::from_secs(60));
                tracing::warn!(model = %cfg.id, "{e}; retrying in {}s", wait.as_secs());
                tokio::time::sleep(wait).await;
            }
            other => return other,
        }
    }
}

/// Merge the model config's `extra_body` into a request body.
fn merge_extra(body: &mut Map<String, Value>, cfg: &ModelConfig) {
    if let Some(Value::Object(extra)) = cfg.extra.get("extra_body") {
        for (k, v) in extra {
            body.insert(k.clone(), v.clone());
        }
    }
}

fn extra_headers(cfg: &ModelConfig) -> Vec<(String, String)> {
    cfg.extra
        .get("extra_headers")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

/// Read a streamed response body as SSE events.
async fn next_chunk(
    stream: &mut (impl futures_util::Stream<Item = reqwest::Result<bytes::Bytes>> + Unpin),
) -> Result<Option<bytes::Bytes>, LlmError> {
    use futures_util::StreamExt;
    match tokio::time::timeout(READ_TIMEOUT, stream.next()).await {
        Err(_) => Err(LlmError::fatal("model API stopped responding")),
        Ok(None) => Ok(None),
        Ok(Some(Err(e))) => Err(LlmError::fatal(format!("model API stream failed: {e}"))),
        Ok(Some(Ok(b))) => Ok(Some(b)),
    }
}
