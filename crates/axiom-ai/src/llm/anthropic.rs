//! Anthropic Messages API (streamed), with tool use and adaptive thinking. Thinking blocks are
//! kept and sent back unchanged on later turns. The API refuses them when the system prompt, the
//! tools or an earlier message changed since, so history is only ever appended to, and thoughts
//! from before a [`Role::Setup`] are left out.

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
/// Header of server-side fallbacks (with `"default"` or a list of models).
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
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
        "claude-opus-5",
        "claude-opus-5-5",
        "claude-opus-5-6",
        "claude-sonnet-5-5",
        "claude-sonnet-5-6",
        "claude-fable-5",
        "claude-fable-5-1",
        "claude-fable-5-2",
        "claude-mythos-5-1",
        "claude-mythos-5-2",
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

fn is_thought(block: &Value) -> bool {
    block["type"] == "thinking" || block["type"] == "redacted_thinking"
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
    let setup = messages.iter().rposition(|m| m.role == Role::Setup);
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
                    (Some(Value::Array(raw)), Some("anthropic")) => raw
                        .iter()
                        .filter(|b| Some(i) > setup || !is_thought(b))
                        .cloned()
                        .collect(),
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
                // Thoughts alone (the answer was cut off behind them) are no message.
                if blocks.iter().all(is_thought) {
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
            Role::Tool | Role::Setup | Role::Declined => {}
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
                FALLBACK_BETA
            }
            .into(),
        );
        body.insert("fallbacks".into(), f);
    }
    if let Some(Value::Array(b)) = cfg.extra.get("betas") {
        betas.extend(b.iter().filter_map(Value::as_str).map(str::to_string));
    }
    // The marker of an earlier fallback is only accepted together with the header.
    if req.messages.iter().any(has_fallback_marker)
        && !betas.iter().any(|b| b.starts_with("server-side-fallback-"))
    {
        betas.push(FALLBACK_BETA.into());
    }
    merge_extra(&mut body, cfg);
    (body, betas)
}

fn has_fallback_marker(m: &Msg) -> bool {
    m.raw
        .as_ref()
        .and_then(Value::as_array)
        .is_some_and(|blocks| blocks.iter().any(|b| b["type"] == "fallback"))
}

/// After a fallback in the middle of the output, blocks the declined model produced before the
/// last `fallback` marker are not sent back (only its text). The marker stays in its place: the
/// API needs it to tell whose thinking blocks are whose.
fn clean_fallback(blocks: Vec<Value>) -> Vec<Value> {
    let last = blocks.iter().rposition(|b| b["type"] == "fallback");
    blocks
        .into_iter()
        .enumerate()
        .filter(|(i, b)| {
            let kept = b["type"] == "text" || b["type"] == "fallback";
            kept || last.is_none_or(|l| *i > l)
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
    let res = r.send().await.map_err(LlmError::connection)?;
    if !res.status().is_success() {
        return Err(LlmError::of_answer(res).await);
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
        for data in parser.push(&chunk) {
            let Ok(v) = serde_json::from_str::<Value>(&data) else {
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
                    let code = match kind {
                        "authentication_error" => 401,
                        "permission_error" => 403,
                        "rate_limit_error" => 429,
                        "api_error" => 500,
                        "overloaded_error" => 529,
                        _ => 400,
                    };
                    let e = LlmError::reported(code, data);
                    return Err(LlmError {
                        retryable: !streamed && e.retryable,
                        ..e
                    });
                }
                _ => {}
            }
        }
    }

    // A proxy can end the answer in good order when its own connection breaks.
    if stop_reason.is_none() {
        return Err(LlmError::broken_off());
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
        // A thought that was cut off has no signature, and the API would refuse it for ever.
        .filter(|b| {
            b["type"] != "thinking" || b["signature"].as_str().is_some_and(|s| !s.is_empty())
        })
        .collect();
    let stop = match stop_reason.as_deref() {
        Some("tool_use") => Stop::ToolUse,
        Some("max_tokens") => Stop::MaxTokens,
        Some("model_context_window_exceeded") => Stop::ContextFull,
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
    fn an_answer_of_thoughts_alone_is_not_sent() {
        let mut a = Msg::new(Role::Assistant, "");
        a.reasoning = "Hm".into();
        a.raw = Some(json!([{"type": "thinking", "thinking": "Hm", "signature": "s"}]));
        a.raw_provider = Some("anthropic".into());
        let msgs = [Msg::new(Role::User, "one"), a, Msg::new(Role::User, "two")];
        let sent = serde_json::to_string(&messages(&msgs, &[])).unwrap();
        assert!(!sent.contains("assistant"), "{sent}");
        assert!(sent.contains("one") && sent.contains("two"), "{sent}");
    }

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
    fn mid_output_fallback_drops_declined_blocks_and_keeps_the_marker() {
        let marker = json!({"type": "fallback", "from": {"model": "a"}, "to": {"model": "b"}});
        let b = clean_fallback(vec![
            json!({"type": "thinking", "thinking": "a"}),
            json!({"type": "text", "text": "partial"}),
            json!({"type": "tool_use", "id": "t", "name": "outline", "input": {}}),
            marker.clone(),
            json!({"type": "thinking", "thinking": "b"}),
            json!({"type": "text", "text": "rest"}),
        ]);
        let types: Vec<&str> = b.iter().map(|b| b["type"].as_str().unwrap()).collect();
        assert_eq!(types, ["text", "fallback", "thinking", "text"]);
        assert_eq!(b[1], marker);
    }

    /// The API takes the marker only with the header of the feature, also from a model that
    /// has no fallbacks of its own.
    #[test]
    fn a_marker_in_the_history_needs_the_header() {
        let mut a = Msg::new(Role::Assistant, "rest");
        a.raw = Some(json!([{"type": "fallback"}, {"type": "text", "text": "rest"}]));
        a.raw_provider = Some("anthropic".into());
        let history = [Msg::new(Role::User, "q"), a, Msg::new(Role::User, "more")];
        let betas = |cfg: Value, messages: &[Msg]| {
            let req = LlmRequest {
                system: "s",
                messages,
                tools: &[],
                images: &[],
            };
            request_body(&ModelConfig::parse(&cfg).unwrap(), &req).1
        };
        let plain = json!({"model": "claude-haiku-5-5"});
        assert_eq!(betas(plain.clone(), &history), [FALLBACK_BETA]);
        assert!(betas(plain, &history[..1]).is_empty());
        let named = json!({"model": "claude-opus-5-6", "betas": ["server-side-fallback-2026-06-01"],
                           "fallbacks": false});
        assert_eq!(betas(named, &history), ["server-side-fallback-2026-06-01"]);
        assert_eq!(
            betas(json!({"model": "claude-opus-5-6"}), &history),
            [FALLBACK_BETA]
        );
    }

    #[test]
    fn models_that_can_decline_have_fallbacks() {
        for model in [
            "claude-opus-5",
            "claude-opus-5-5",
            "claude-opus-5-6",
            "claude-sonnet-5-5",
            "claude-sonnet-5-6",
            "claude-fable-5",
            "claude-fable-5-1",
            "claude-fable-5-2",
            "claude-mythos-5-1",
            "claude-mythos-5-2",
        ] {
            let cfg = ModelConfig::parse(&json!({"model": model})).unwrap();
            let req = LlmRequest {
                system: "s",
                messages: &[Msg::new(Role::User, "q")],
                tools: &[],
                images: &[],
            };
            let (body, betas) = request_body(&cfg, &req);
            assert_eq!(body["fallbacks"], "default", "{model}");
            assert_eq!(betas, [FALLBACK_BETA], "{model}");
        }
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
