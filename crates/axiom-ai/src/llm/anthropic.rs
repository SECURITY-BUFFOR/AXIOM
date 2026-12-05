//! Anthropic Messages API (streamed), with tool use and adaptive thinking. Thinking blocks are
//! kept and sent back unchanged on later turns; history is only ever appended to.

use serde_json::{Map, Value, json};
use tokio::sync::mpsc::UnboundedSender;

use super::sse::SseParser;
use super::{
    Delta, LlmError, LlmRequest, LlmResponse, Stop, extra_headers, merge_extra, next_chunk,
};
use crate::config::ModelConfig;
use crate::message::{Msg, Role, ToolCall};
use crate::paired_results;

pub const API_VERSION: &str = "2026-10-21";
const DEFAULT_MAX_TOKENS: u64 = 32_000;

/// Models that take `thinking: {type: "adaptive"}`.
fn adaptive_thinking(model: &str) -> bool {
    [
        "claude-opus-4-6",
        "claude-opus-4-7",
        "claude-opus-4-8",
        "claude-opus-5",
        "claude-sonnet-4-6",
        "claude-sonnet-5",
        "claude-haiku-5",
        "claude-fable-5",
        "claude-mythos-5",
    ]
    .iter()
    .any(|p| model.starts_with(p))
}

/// Models whose safeguards can decline benign security work; on the Anthropic API they get
/// server-side fallbacks (`fallbacks: "default"`) unless the config sets `fallbacks`.
fn default_fallbacks(model: &str) -> bool {
    [
        "claude-opus-5-5",
        "claude-opus-5",
        "claude-fable-5-1",
        "claude-sonnet-5-5",
    ]
    .contains(&model)
}

/// Tool ids must match `^[a-zA-Z0-9_-]+$` (ids from other providers may not).
fn tool_id(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub fn messages(messages: &[Msg], images: &[super::Image]) -> Vec<Value> {
    let mut turns: Vec<(&str, Vec<Value>)> = Vec::new();
    let mut push = |role: &'static str, blocks: Vec<Value>| {
        if blocks.is_empty() {
            return;
        }
        match turns.last_mut() {
            Some((r, b)) if *r == role => b.extend(blocks),
            _ => turns.push((role, blocks)),
        }
    };
    let last_user = messages
        .iter()
        .rposition(|m| m.role == Role::User || m.role == Role::Context);
    for (i, m) in messages.iter().enumerate() {
        match m.role {
            Role::User | Role::Context => {
                let mut blocks = Vec::new();
                if !images.is_empty() && Some(i) == last_user {
                    blocks.extend(images.iter().map(|img| {
                        json!({"type": "image", "source": {"type": "base64", "media_type": img.media_type, "data": img.base64}})
                    }));
                }
                if !m.text.trim().is_empty() {
                    blocks.push(json!({"type": "text", "text": m.text}));
                }
                push("user", blocks);
            }
            Role::Assistant => {
                let blocks = match (&m.raw, m.raw_provider.as_deref()) {
                    (Some(Value::Array(raw)), Some("anthropic")) => raw.clone(),
                    _ => {
                        let mut b = Vec::new();
                        if !m.text.trim().is_empty() {
                            b.push(json!({"type": "text", "text": m.text}));
                        }
                        b.extend(m.tool_calls.iter().map(|c| {
                            json!({"type": "tool_use", "id": tool_id(&c.id), "name": c.name,
                                   "input": if c.args.is_object() { c.args.clone() } else { json!({}) }})
                        }));
                        b
                    }
                };
                if blocks.is_empty() {
                    continue;
                }
                push("assistant", blocks);
                let results: Vec<Value> = paired_results(&messages[i + 1..], &m.tool_calls)
                    .into_iter()
                    .map(|(call, content, is_error)| {
                        json!({"type": "tool_result", "tool_use_id": tool_id(&call.id), "content": content, "is_error": is_error})
                    })
                    .collect();
                push("user", results);
            }
            Role::Tool => {}
        }
    }
    turns
        .into_iter()
        .map(|(role, content)| json!({"role": role, "content": content}))
        .collect()
}

pub fn request_body(cfg: &ModelConfig, req: &LlmRequest<'_>) -> (Map<String, Value>, Vec<String>) {
    let mut body = Map::new();
    let mut betas: Vec<String> = Vec::new();
    body.insert("model".into(), json!(cfg.model));
    body.insert(
        "max_tokens".into(),
        cfg.extra
            .get("max_tokens")
            .cloned()
            .unwrap_or(json!(DEFAULT_MAX_TOKENS)),
    );
    body.insert("system".into(), json!(req.system));
    body.insert(
        "messages".into(),
        Value::Array(messages(req.messages, req.images)),
    );
    body.insert("stream".into(), json!(true));
    if !req.tools.is_empty() {
        body.insert(
            "tools".into(),
            req.tools
                .iter()
                .map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.parameters, "eager_input_streaming": true}))
                .collect(),
        );
    }
    match cfg.extra.get("thinking") {
        Some(Value::Bool(false)) | Some(Value::Null) => {}
        Some(t) => {
            body.insert("thinking".into(), t.clone());
        }
        None if adaptive_thinking(&cfg.model) => {
            body.insert(
                "thinking".into(),
                json!({"type": "adaptive", "display": "summarized"}),
            );
        }
        None => {}
    }
    // Cache the stable prefix (tools, system prompt, history) between the steps of a run.
    if cfg.extra.get("cache_control") != Some(&Value::Bool(false)) {
        body.insert("cache_control".into(), json!({"type": "ephemeral"}));
    }
    if let Some(effort) = cfg.extra.get("effort").and_then(Value::as_str) {
        body.insert("output_config".into(), json!({"effort": effort}));
    }
    let fallbacks = match cfg.extra.get("fallbacks") {
        Some(Value::Bool(false)) | Some(Value::Null) => None,
        Some(v) => Some(v.clone()),
        None if cfg.base_url.is_none() && default_fallbacks(&cfg.model) => Some(json!("default")),
        None => None,
    };
    if let Some(f) = fallbacks {
        betas.push(
            if f.is_array() {
                "server-side-fallback-2026-06-01"
            } else {
                "server-side-fallback-2026-07-01"
            }
            .into(),
        );
        body.insert("fallbacks".into(), f);
    }
    if let Some(Value::Array(b)) = cfg.extra.get("betas") {
        betas.extend(b.iter().filter_map(Value::as_str).map(str::to_string));
    }
    merge_extra(&mut body, cfg);
    (body, betas)
}

/// After a fallback in the middle of the output, blocks the declined model produced before the
/// last `fallback` marker are not sent back (only its text); the marker itself is dropped.
fn clean_fallback(blocks: Vec<Value>) -> Vec<Value> {
    let last = blocks.iter().rposition(|b| b["type"] == "fallback");
    blocks
        .into_iter()
        .enumerate()
        .filter(|(i, b)| {
            let t = b["type"].as_str().unwrap_or("");
            if t == "fallback" {
                return false;
            }
            match last {
                Some(l) if *i < l => t == "text",
                _ => true,
            }
        })
        .map(|(_, b)| b)
        .collect()
}

pub async fn complete(
    client: &reqwest::Client,
    cfg: &ModelConfig,
    req: &LlmRequest<'_>,
    deltas: &UnboundedSender<Delta>,
) -> Result<LlmResponse, LlmError> {
    let (body, betas) = request_body(cfg, req);
    let version = cfg
        .extra
        .get("anthropic_version")
        .and_then(Value::as_str)
        .unwrap_or(API_VERSION);
    let mut r = client
        .post(format!("{}/v1/messages", cfg.base_url()))
        .header("x-api-key", &cfg.api_key)
        .header("anthropic-version", version)
        .json(&body);
    if !betas.is_empty() {
        r = r.header("anthropic-beta", betas.join(","));
    }
    for (k, v) in extra_headers(cfg) {
        r = r.header(k, v);
    }
    let res = r.send().await.map_err(|e| LlmError {
        message: format!("model API unreachable: {e}"),
        retryable: true,
        retry_after: None,
    })?;
    if !res.status().is_success() {
        let (status, headers) = (res.status(), res.headers().clone());
        let text = res.text().await.unwrap_or_default();
        return Err(LlmError::from_status(status, &headers, &text));
    }

    let mut stream = res.bytes_stream();
    let mut parser = SseParser::default();
    let mut blocks: Vec<Value> = Vec::new();
    let mut partial_json: Vec<String> = Vec::new();
    let mut stop_reason: Option<String> = None;
    let mut stop_category: Option<String> = None;
    let mut model = cfg.model.clone();
    let mut streamed = false;
    'outer: while let Some(chunk) = next_chunk(&mut stream).await? {
        for ev in parser.push(&chunk) {
            let Ok(v) = serde_json::from_str::<Value>(&ev.data) else {
                continue;
            };
            match v["type"].as_str().unwrap_or("") {
                "message_start" => {
                    if let Some(m) = v.pointer("/message/model").and_then(Value::as_str) {
                        model = m.to_string();
                    }
                }
                "content_block_start" => {
                    let idx = v["index"].as_u64().unwrap_or(blocks.len() as u64) as usize;
                    while blocks.len() <= idx {
                        blocks.push(Value::Null);
                        partial_json.push(String::new());
                    }
                    blocks[idx] = v["content_block"].clone();
                }
                "content_block_delta" => {
                    let idx = v["index"].as_u64().unwrap_or(0) as usize;
                    let Some(block) = blocks.get_mut(idx) else {
                        continue;
                    };
                    let d = &v["delta"];
                    match d["type"].as_str().unwrap_or("") {
                        "text_delta" => {
                            let t = d["text"].as_str().unwrap_or("");
                            append(block, "text", t);
                            streamed = true;
                            let _ = deltas.send(Delta::Text(t.to_string()));
                        }
                        "thinking_delta" => {
                            let t = d["thinking"].as_str().unwrap_or("");
                            append(block, "thinking", t);
                            streamed = true;
                            let _ = deltas.send(Delta::Reasoning(t.to_string()));
                        }
                        "signature_delta" => {
                            append(block, "signature", d["signature"].as_str().unwrap_or(""))
                        }
                        "input_json_delta" => {
                            partial_json[idx].push_str(d["partial_json"].as_str().unwrap_or(""))
                        }
                        _ => {}
                    }
                }
                "content_block_stop" => {
                    let idx = v["index"].as_u64().unwrap_or(0) as usize;
                    if let Some(block) = blocks.get_mut(idx)
                        && block["type"] == "tool_use"
                        && !partial_json[idx].is_empty()
                    {
                        // Inputs stream eagerly and are not validated by the API: parse strictly.
                        block["input"] = match serde_json::from_str::<Value>(&partial_json[idx]) {
                            Ok(input) if input.is_object() => input,
                            _ => json!({crate::toolbox::UNPARSED_ARGUMENTS: partial_json[idx]}),
                        };
                    }
                }
                "message_delta" => {
                    if let Some(s) = v.pointer("/delta/stop_reason").and_then(Value::as_str) {
                        stop_reason = Some(s.to_string());
                    }
                    if let Some(c) = v
                        .pointer("/delta/stop_details/category")
                        .and_then(Value::as_str)
                    {
                        stop_category = Some(c.to_string());
                    }
                }
                "message_stop" => break 'outer,
                "error" => {
                    let kind = v
                        .pointer("/error/type")
                        .and_then(Value::as_str)
                        .unwrap_or("error");
                    let msg = v
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    return Err(LlmError {
                        message: format!("model API error ({kind}): {msg}"),
                        retryable: !streamed && (kind == "overloaded_error" || kind == "api_error"),
                        retry_after: None,
                    });
                }
                _ => {}
            }
        }
    }

    let blocks = clean_fallback(blocks.into_iter().filter(|b| !b.is_null()).collect());
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut tool_calls = Vec::new();
    let raw: Vec<Value> = blocks
        .into_iter()
        .map(|mut b| {
            match b["type"].as_str().unwrap_or("") {
                "text" => text.push_str(b["text"].as_str().unwrap_or("")),
                "thinking" => reasoning.push_str(b["thinking"].as_str().unwrap_or("")),
                "tool_use" => {
                    if !b["input"].is_object() {
                        b["input"] = json!({});
                    }
                    tool_calls.push(ToolCall {
                        id: b["id"].as_str().unwrap_or_default().to_string(),
                        name: b["name"].as_str().unwrap_or_default().to_string(),
                        args: b["input"].clone(),
                    });
                    // Invalid input is reported to the model as a tool error; replay `{}`.
                    if b["input"].get(crate::toolbox::UNPARSED_ARGUMENTS).is_some() {
                        b["input"] = json!({});
                    }
                }
                _ => {}
            }
            b
        })
        .collect();
    let stop = match stop_reason.as_deref() {
        Some("tool_use") => Stop::ToolUse,
        Some("max_tokens") | Some("model_context_window_exceeded") => Stop::MaxTokens,
        Some("refusal") => Stop::Refusal,
        Some("end_turn") | Some("stop_sequence") | None => {
            if tool_calls.is_empty() {
                Stop::EndTurn
            } else {
                Stop::ToolUse
            }
        }
        Some(other) => Stop::Other(other.to_string()),
    };
    if stop == Stop::Refusal {
        tracing::info!(model = %model, category = ?stop_category, "model declined the request");
    }
    Ok(LlmResponse {
        text,
        reasoning,
        tool_calls,
        stop,
        raw: Some(Value::Array(raw)),
        model,
    })
}

fn append(block: &mut Value, key: &str, s: &str) {
    let cur = block
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    block[key] = json!(cur + s);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::ToolResult;

    #[test]
    fn replays_raw_blocks_and_pairs_results() {
        let mut a = Msg::new(Role::Assistant, "Looking.");
        a.tool_calls = vec![ToolCall {
            id: "call.1".into(),
            name: "outline".into(),
            args: json!({"path": "/"}),
        }];
        a.raw = Some(
            json!([{"type": "thinking", "thinking": "t", "signature": "s"}, {"type": "text", "text": "Looking."},
                            {"type": "tool_use", "id": "call.1", "name": "outline", "input": {"path": "/"}}]),
        );
        a.raw_provider = Some("anthropic".into());
        let msgs = vec![
            Msg::new(Role::Context, "<context>…</context>"),
            Msg::new(Role::User, "hi"),
            a,
            Msg::tool(ToolResult {
                tool_call_id: "call.1".into(),
                name: "outline".into(),
                status: "success".into(),
                content: "a\nb".into(),
                output: Value::Null,
            }),
            Msg::new(Role::User, "next"),
        ];
        let out = messages(&msgs, &[]);
        assert_eq!(out.len(), 3, "{out:#?}");
        assert_eq!(
            out[0]["content"].as_array().unwrap().len(),
            2,
            "context and user merged"
        );
        assert_eq!(
            out[1]["content"][0]["signature"], "s",
            "thinking replayed unchanged"
        );
        assert_eq!(out[2]["content"][0]["type"], "tool_result");
        assert_eq!(out[2]["content"][0]["tool_use_id"], "call_1");
        assert_eq!(out[2]["content"][1]["text"], "next");
    }

    #[test]
    fn open_tool_calls_get_a_result() {
        let mut a = Msg::new(Role::Assistant, "");
        a.tool_calls = vec![ToolCall {
            id: "x".into(),
            name: "outline".into(),
            args: json!({}),
        }];
        let out = messages(
            &[Msg::new(Role::User, "q"), a, Msg::new(Role::User, "again")],
            &[],
        );
        assert_eq!(out[2]["content"][0]["is_error"], true);
    }

    #[test]
    fn mid_output_fallback_drops_declined_blocks() {
        let b = clean_fallback(vec![
            json!({"type": "thinking", "thinking": "a"}),
            json!({"type": "text", "text": "partial"}),
            json!({"type": "fallback"}),
            json!({"type": "thinking", "thinking": "b"}),
            json!({"type": "text", "text": "rest"}),
        ]);
        let types: Vec<&str> = b.iter().map(|b| b["type"].as_str().unwrap()).collect();
        assert_eq!(types, ["text", "thinking", "text"]);
    }

    #[test]
    fn defaults_for_current_models() {
        let cfg = ModelConfig::parse(&json!({"model": "claude-opus-5-5", "api_key": "k"})).unwrap();
        let req = LlmRequest {
            system: "s",
            messages: &[Msg::new(Role::User, "q")],
            tools: &[],
            images: &[],
        };
        let (body, betas) = request_body(&cfg, &req);
        assert_eq!(body["thinking"]["type"], "adaptive");
        assert_eq!(body["fallbacks"], "default");
        assert_eq!(betas, ["server-side-fallback-2026-07-01"]);
        assert!(body.get("temperature").is_none());
        let old = ModelConfig::parse(&json!({"model": "claude-haiku-4-5", "base_url": "https://proxy", "provider": "anthropic"})).unwrap();
        let (body, betas) = request_body(&old, &req);
        assert!(
            body.get("thinking").is_none() && body.get("fallbacks").is_none() && betas.is_empty()
        );
    }
}
