//! OpenAI-compatible chat completions (OpenAI, DeepSeek, Mistral, Ollama, vLLM, OpenRouter, …).

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use serde_json::{Map, Value, json};
use tokio::sync::mpsc::UnboundedSender;

use super::sse::SseParser;
use super::{
    Delta, LlmError, LlmRequest, LlmResponse, Stop, extra_headers, merge_extra, next_chunk,
};
use crate::config::ModelConfig;
use crate::message::{Role, ToolCall};
use crate::paired_results;

const PASSTHROUGH: &[&str] = &[
    "max_tokens",
    "max_completion_tokens",
    "temperature",
    "top_p",
    "reasoning_effort",
    "seed",
];

/// Text and thoughts of a content: a string, or a list of parts (Mistral's reasoning models).
fn parts(content: &Value) -> (String, String) {
    let (mut text, mut thought) = (String::new(), String::new());
    match content {
        Value::String(s) => text.push_str(s),
        Value::Array(list) => {
            for p in list {
                text.push_str(p["text"].as_str().unwrap_or(""));
                thought.push_str(&parts(&p["thinking"]).0);
            }
        }
        _ => {}
    }
    (text, thought)
}

/// Mistral takes only tool ids of nine letters or digits, and no message of the user directly
/// behind a tool result (as after a stopped run).
fn for_mistral(messages: Vec<Value>) -> Vec<Value> {
    let fix = |id: &mut Value| {
        let old = id.as_str().unwrap_or_default();
        if old.len() != 9 || !old.chars().all(|c| c.is_ascii_alphanumeric()) {
            let mut h = DefaultHasher::new();
            old.hash(&mut h);
            *id = json!(format!("{:09x}", h.finish() & 0xf_ffff_ffff));
        }
    };
    let mut out: Vec<Value> = Vec::new();
    for mut m in messages {
        for c in m["tool_calls"].as_array_mut().into_iter().flatten() {
            fix(&mut c["id"]);
        }
        if m["role"] == "tool" {
            fix(&mut m["tool_call_id"]);
        }
        if m["role"] == "user" && out.last().is_some_and(|l| l["role"] == "tool") {
            out.push(json!({"role": "assistant", "content": "(The run ended here.)"}));
        }
        out.push(m);
    }
    out
}

pub fn messages(cfg: &ModelConfig, req: &LlmRequest<'_>) -> Vec<Value> {
    let (messages, images) = (req.messages, req.images);
    let system = req.system;
    let mut out = vec![json!({"role": "system", "content": system})];
    let last_user = messages
        .iter()
        .rposition(|m| m.role == Role::User || m.role == Role::Context);
    for (i, m) in messages.iter().enumerate() {
        match m.role {
            Role::User | Role::Context => {
                if !images.is_empty() && Some(i) == last_user {
                    let mut parts = vec![json!({"type": "text", "text": m.text})];
                    parts.extend(images.iter().map(|img| {
                        json!({"type": "image_url", "image_url": {"url": format!("data:{};base64,{}", img.media_type, img.base64)}})
                    }));
                    out.push(json!({"role": "user", "content": parts}));
                } else {
                    out.push(json!({"role": "user", "content": m.text}));
                }
            }
            Role::Assistant => {
                if m.text.is_empty() && m.tool_calls.is_empty() {
                    continue;
                }
                let mut a = json!({"role": "assistant", "content": if m.text.is_empty() { Value::Null } else { json!(m.text) }});
                if !m.tool_calls.is_empty() {
                    a["tool_calls"] = m
                        .tool_calls
                        .iter()
                        .map(|c| json!({"id": c.id, "type": "function", "function": {"name": c.name, "arguments": c.args.to_string()}}))
                        .collect();
                }
                // DeepSeek refuses an answer that comes back without its reasoning.
                if cfg.provider == "deepseek" {
                    a["reasoning_content"] = json!(m.reasoning);
                }
                out.push(a);
                for (call, content, _) in paired_results(&messages[i + 1..], &m.tool_calls) {
                    out.push(json!({"role": "tool", "tool_call_id": call.id, "content": content}));
                }
            }
            Role::Tool | Role::Setup | Role::Declined => {}
        }
    }
    match cfg.provider.as_str() {
        "mistral" | "mistralai" => for_mistral(out),
        _ => out,
    }
}

pub async fn complete(
    client: &reqwest::Client,
    cfg: &ModelConfig,
    req: &LlmRequest<'_>,
    deltas: &UnboundedSender<Delta>,
) -> Result<LlmResponse, LlmError> {
    let mut body = Map::new();
    body.insert("model".into(), json!(cfg.model));
    body.insert("messages".into(), Value::Array(messages(cfg, req)));
    body.insert("stream".into(), json!(true));
    if !req.tools.is_empty() {
        body.insert(
            "tools".into(),
            req.tools
                .iter()
                .map(|t| json!({"type": "function", "function": {"name": t.name, "description": t.description, "parameters": t.parameters}}))
                .collect(),
        );
    }
    for k in PASSTHROUGH {
        if let Some(v) = cfg.extra.get(*k) {
            body.insert((*k).into(), v.clone());
        }
    }
    merge_extra(&mut body, cfg);

    let mut r = client
        .post(format!("{}/chat/completions", cfg.base_url()))
        .json(&body);
    if !cfg.api_key.is_empty() {
        r = r.bearer_auth(&cfg.api_key);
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
    let (mut text, mut reasoning) = (String::new(), String::new());
    let mut complete = false;
    let mut finish: Option<String> = None;
    // index -> (id, name, arguments)
    let mut calls: BTreeMap<u64, (String, String, String)> = BTreeMap::new();
    'outer: while let Some(chunk) = next_chunk(&mut stream).await? {
        for data in parser.push(&chunk) {
            if data.trim() == "[DONE]" {
                complete = true;
                break 'outer;
            }
            let Ok(v) = serde_json::from_str::<Value>(&data) else {
                continue;
            };
            if let Some(err) = v.get("error") {
                return Err(LlmError {
                    retryable: false,
                    ..LlmError::reported(500, err.to_string())
                });
            }
            let Some(choice) = v.pointer("/choices/0") else {
                continue;
            };
            let delta = &choice["delta"];
            let (said, mut thought) = parts(&delta["content"]);
            for key in ["reasoning_content", "reasoning"] {
                thought.push_str(delta[key].as_str().unwrap_or(""));
            }
            if !thought.is_empty() {
                reasoning.push_str(&thought);
                let _ = deltas.send(Delta::Reasoning(thought));
            }
            if !said.is_empty() {
                text.push_str(&said);
                let _ = deltas.send(Delta::Text(said));
            }
            for tc in delta
                .get("tool_calls")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let idx = tc
                    .get("index")
                    .and_then(Value::as_u64)
                    .unwrap_or(calls.len() as u64);
                let e = calls.entry(idx).or_default();
                if let Some(id) = tc.get("id").and_then(Value::as_str) {
                    e.0 = id.to_string();
                }
                if let Some(n) = tc.pointer("/function/name").and_then(Value::as_str) {
                    e.1.push_str(n);
                }
                if let Some(a) = tc.pointer("/function/arguments") {
                    match a {
                        Value::String(s) => e.2.push_str(s),
                        // Some servers send parsed arguments.
                        other if !other.is_null() => e.2 = other.to_string(),
                        _ => {}
                    }
                }
            }
            if let Some(f) = choice.get("finish_reason").and_then(Value::as_str) {
                finish = Some(f.to_string());
            }
        }
    }
    // A proxy can end the answer in good order when its own connection breaks.
    if !complete && finish.is_none() {
        return Err(LlmError::broken_off());
    }

    let tool_calls: Vec<ToolCall> = calls
        .into_values()
        .filter(|(_, name, _)| !name.is_empty())
        .map(|(id, name, args)| ToolCall {
            id: if id.is_empty() {
                format!("call_{}", uuid::Uuid::new_v4().simple())
            } else {
                id
            },
            name,
            args: crate::toolbox::parse_arguments(&args),
        })
        .collect();
    let stop = match finish.as_deref() {
        Some("length") => Stop::MaxTokens,
        Some("content_filter") => Stop::Refusal,
        _ if !tool_calls.is_empty() => Stop::ToolUse,
        Some("stop") | None => Stop::EndTurn,
        Some(other) => Stop::Other(other.to_string()),
    };
    Ok(LlmResponse {
        text,
        reasoning,
        tool_calls,
        stop,
        raw: None,
    })
}
