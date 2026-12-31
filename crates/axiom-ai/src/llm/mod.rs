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
    /// The conversation fills all that the model can take.
    ContextFull,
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
}

#[derive(Debug)]
pub struct LlmError {
    /// For the user: what kind of problem it is.
    pub message: String,
    /// For the log: what the server or the connection said. It can name addresses and accounts.
    pub detail: String,
    /// Rate limits, overload, server errors and connection failures before any output.
    pub retryable: bool,
    pub retry_after: Option<Duration>,
}

impl std::fmt::Display for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Said when a chat does not fit into the model any more.
pub const TOO_LONG: &str = "This chat has become too long for the model. Start a new one.";

impl LlmError {
    pub fn fatal(message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            detail: detail.into(),
            retryable: false,
            retry_after: None,
        }
    }

    /// The answer ended without the sign that it is complete.
    fn broken_off() -> Self {
        Self::fatal("The answer of the model broke off.", "no end of the answer")
    }

    /// An error of the connection. A server that was reached and stays silent is not asked again:
    /// it would only take as long once more.
    fn connection(e: reqwest::Error) -> Self {
        let silent = e.is_timeout() && !e.is_connect();
        Self {
            message: if silent {
                "The model server did not answer in time.".into()
            } else {
                "The model server cannot be reached.".into()
            },
            detail: format!("{:?}", e.without_url()),
            retryable: !silent,
            retry_after: None,
        }
    }

    /// An error that the server reports with an HTTP status or in its stream.
    fn reported(code: u16, detail: String) -> Self {
        let lower = detail.to_lowercase();
        let too_long = code == 413
            || lower.contains("prompt is too long")
            || lower.contains("maximum context length")
            || lower.contains("context_length_exceeded");
        let message = match code {
            _ if too_long => TOO_LONG.into(),
            401 | 403 => {
                "The model server refused the key or the access. An administrator has to check the settings of the model.".into()
            }
            402 | 429 => {
                "The model server allows no more requests for now (limit or quota). Try again later."
                    .into()
            }
            500.. => format!(
                "The model server is overloaded or has a fault (error {code}). Try again later."
            ),
            _ => format!(
                "The model server refused the request (error {code}). The reason is in the log of AXIOM."
            ),
        };
        Self {
            message,
            detail: format!("error {code}: {detail}"),
            retryable: code == 408 || code == 409 || code == 429 || code >= 500,
            retry_after: None,
        }
    }

    /// The error of an answer that is not a success.
    async fn of_answer(res: reqwest::Response) -> Self {
        let code = res.status().as_u16();
        let retry_after = res
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok())
            .map(Duration::from_secs);
        let body: String = res
            .text()
            .await
            .unwrap_or_default()
            .chars()
            .take(2000)
            .collect();
        Self {
            retry_after,
            ..Self::reported(code, body)
        }
    }
}

/// How long a model server may be silent, before its answer and within it.
pub const READ_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_RETRIES: u32 = 2;

/// Redirects are not followed: the key and the text of the project are for the server that was
/// entered and for nobody else.
pub fn http_client(read_timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(read_timeout)
        .redirect(reqwest::redirect::Policy::none())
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
                tracing::warn!(model = %cfg.id, "{}; retrying in {}s", e.detail, wait.as_secs());
                tokio::time::sleep(wait).await;
            }
            Err(e) => {
                tracing::warn!(model = %cfg.id, "the model call failed: {}", e.detail);
                return Err(e);
            }
            done => return done,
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

/// The next piece of a streamed response body.
async fn next_chunk(
    stream: &mut (impl futures_util::Stream<Item = reqwest::Result<bytes::Bytes>> + Unpin),
) -> Result<Option<bytes::Bytes>, LlmError> {
    use futures_util::StreamExt;
    match stream.next().await {
        None => Ok(None),
        Some(Ok(b)) => Ok(Some(b)),
        Some(Err(e)) if e.is_timeout() => Err(LlmError {
            retryable: false,
            ..LlmError::connection(e)
        }),
        Some(Err(e)) => Err(LlmError {
            detail: format!("{:?}", e.without_url()),
            ..LlmError::broken_off()
        }),
    }
}
