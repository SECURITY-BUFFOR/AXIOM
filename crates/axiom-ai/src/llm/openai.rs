//! OpenAI-compatible chat completions (OpenAI, DeepSeek, Mistral, Ollama, vLLM, OpenRouter, …).

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use tokio::sync::mpsc::UnboundedSender;

use super::sse::SseParser;
use super::{
    Delta, LlmError, LlmRequest, LlmResponse, Stop, extra_headers, merge_extra, next_chunk,
};
use crate::config::ModelConfig;
use crate::message::{Msg, Role, ToolCall};
use crate::paired_results;

const PASSTHROUGH: &[&str] = &[
    "max_tokens",
    "max_completion_tokens",
    "temperature",
    "top_p",
    "reasoning_effort",
    "seed",
];

pub fn messages(system: &str, messages: &[Msg], images: &[super::Image]) -> Vec<Value> {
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
                out.push(a);
                for (call, content, _) in paired_results(&messages[i + 1..], &m.tool_calls) {
                    out.push(json!({"role": "tool", "tool_call_id": call.id, "content": content}));
                }
            }
            Role::Tool | Role::Setup | Role::Declined => {}
        }
    }
    out
}

pub async fn complete(
    client: &reqwest::Client,
    cfg: &ModelConfig,
    req: &LlmRequest<'_>,
    deltas: &UnboundedSender<Delta>,
) -> Result<LlmResponse, LlmError> {
    let mut body = Map::new();
    body.insert("model".into(), json!(cfg.model));
    body.insert(
        "messages".into(),
        Value::Array(messages(req.system, req.messages, req.images)),
    );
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
    let (mut text, mut reasoning, mut model) = (String::new(), String::new(), cfg.model.clone());
    let mut finish: Option<String> = None;
    // index -> (id, name, arguments)
    let mut calls: BTreeMap<u64, (String, String, String)> = BTreeMap::new();
    'outer: while let Some(chunk) = next_chunk(&mut stream).await? {
        for ev in parser.push(&chunk) {
            if ev.data.trim() == "[DONE]" {
                break 'outer;
            }
            let Ok(v) = serde_json::from_str::<Value>(&ev.data) else {
                continue;
            };
            if let Some(err) = v.get("error") {
                let msg = err
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown error");
                return Err(LlmError::fatal(format!("model API error: {msg}")));
            }
            if let Some(m) = v.get("model").and_then(Value::as_str) {
                model = m.to_string();
            }
            let Some(choice) = v.pointer("/choices/0") else {
                continue;
            };
            let delta = &choice["delta"];
            if let Some(t) = delta
                .get("content")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())
            {
                text.push_str(t);
                let _ = deltas.send(Delta::Text(t.to_string()));
            }
            for key in ["reasoning_content", "reasoning"] {
                if let Some(t) = delta
                    .get(key)
                    .and_then(Value::as_str)
                    .filter(|t| !t.is_empty())
                {
                    reasoning.push_str(t);
                    let _ = deltas.send(Delta::Reasoning(t.to_string()));
                }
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
        model,
    })
}
