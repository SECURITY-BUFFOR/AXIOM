//! AI agent end-to-end against a scripted model server (OpenAI-compatible and Anthropic APIs):
//! Agent mode creates a finding from a template and edits it, Ask mode cannot write, a question
//! interrupts the run and the answer resumes it, runs can be cancelled, the event stream replays, and Anthropic thinking blocks are
//! sent back unchanged.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test ai -- --include-ignored`.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::response::Response;
use common::*;
use http::{Method, StatusCode};
use serde_json::{Value, json};

#[derive(Clone, Default)]
struct Mock {
    requests: Arc<Mutex<Vec<Value>>>,
    /// Tag of this run's template (older runs leave templates with the same title).
    tag: Arc<Mutex<String>>,
}

fn sse(events: &[Value]) -> Response {
    let mut body = String::new();
    for e in events {
        body.push_str(&format!("data: {e}\n\n"));
    }
    body.push_str("data: [DONE]\n\n");
    Response::builder()
        .header("content-type", "text/event-stream")
        .body(body.into())
        .unwrap()
}

fn text_chunks(text: &str) -> Vec<Value> {
    let (a, b) = text.split_at(text.len() / 2);
    vec![
        json!({"model": "mock-1", "choices": [{"index": 0, "delta": {"role": "assistant", "content": a}}]}),
        json!({"choices": [{"index": 0, "delta": {"content": b}}]}),
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
    ]
}

/// Tool calls streamed the way OpenAI does: id and name first, arguments in pieces.
fn tool_chunks(calls: &[(&str, &str, Value)]) -> Vec<Value> {
    let mut out =
        vec![json!({"choices": [{"index": 0, "delta": {"role": "assistant", "content": null}}]})];
    for (i, (id, name, args)) in calls.iter().enumerate() {
        let args = args.to_string();
        let (a, b) = args.split_at(args.len() / 2);
        out.push(json!({"choices": [{"index": 0, "delta": {"tool_calls": [{"index": i, "id": id, "type": "function", "function": {"name": name, "arguments": a}}]}}]}));
        out.push(json!({"choices": [{"index": 0, "delta": {"tool_calls": [{"index": i, "function": {"arguments": b}}]}}]}));
    }
    out.push(json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}));
    out
}

fn last_user_text(messages: &[Value]) -> String {
    messages
        .iter()
        .rev()
        .find(|m| m["role"] == "user")
        .and_then(|m| m["content"].as_str())
        .unwrap_or("")
        .to_string()
}

async fn openai(State(m): State<Mock>, Json(body): Json<Value>) -> Response {
    m.requests.lock().unwrap().push(body.clone());
    let msgs = body["messages"].as_array().cloned().unwrap_or_default();
    let last = msgs.last().cloned().unwrap_or(Value::Null);
    let user = last_user_text(&msgs);
    let tool_results: Vec<&Value> = msgs
        .iter()
        .rev()
        .take_while(|m| m["role"] == "tool")
        .collect();

    if user.contains("slow") {
        tokio::time::sleep(Duration::from_secs(20)).await;
        return sse(&text_chunks("too late"));
    }
    if last["role"] == "user" {
        // `SCRIPT: [{"name": …, "args": …}, …]`: call exactly these tools.
        if let Some((_, script)) = user.split_once("SCRIPT:") {
            let calls: Vec<Value> = serde_json::from_str(script.trim()).unwrap();
            let calls: Vec<(String, String, Value)> = calls
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    (
                        format!("s{i}"),
                        c["name"].as_str().unwrap().to_string(),
                        c["args"].clone(),
                    )
                })
                .collect();
            let borrowed: Vec<(&str, &str, Value)> = calls
                .iter()
                .map(|(i, n, a)| (i.as_str(), n.as_str(), a.clone()))
                .collect();
            return sse(&tool_chunks(&borrowed));
        }
        if user.contains("Add the TLS finding") {
            return sse(&tool_chunks(&[
                ("call_read", "outline", json!({})),
                ("call_list", "find_templates", json!({"query": "tls"})),
            ]));
        }
        if user.contains("Which language") {
            return sse(&tool_chunks(&[(
                "call_ask",
                "ask_question",
                json!({"question": "Which language should I use?", "choices": ["English", "German"]}),
            )]));
        }
        if user.contains("Create a finding anyway") {
            return sse(&tool_chunks(&[(
                "call_write",
                "add_finding",
                json!({"values": {"title": "Should not exist"}}),
            )]));
        }
        return sse(&text_chunks("Hello from the mock."));
    }
    // After tool results.
    let names: Vec<&str> = tool_results
        .iter()
        .filter_map(|t| t["tool_call_id"].as_str())
        .collect();
    if user.contains("SCRIPT:") {
        return sse(&text_chunks("Script done."));
    }
    if names.contains(&"call_list") {
        let listing = tool_results
            .iter()
            .find(|t| t["tool_call_id"] == "call_list")
            .unwrap()["content"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let overview = tool_results
            .iter()
            .find(|t| t["tool_call_id"] == "call_read")
            .unwrap()["content"]
            .as_str()
            .unwrap_or("")
            .to_string();
        if !overview.contains("FINDING FIELDS") {
            return sse(&text_chunks("the outline was not readable"));
        }
        // Other templates in the database may match too: pick this test's template.
        let tag = m.tag.lock().unwrap().clone();
        let id = listing
            .lines()
            .find(|l| l.contains("| Outdated TLS versions |") && l.contains(&tag))
            .and_then(|l| l.split(" | ").next())
            .unwrap_or("")
            .trim()
            .to_string();
        return sse(&tool_chunks(&[(
            "call_create",
            "add_finding",
            json!({"template_id": id, "values": {"affected_components": ["10.0.0.7:443"]}}),
        )]));
    }
    if names.contains(&"call_create") {
        // "Created finding:<id> …": the reference of the new finding.
        let r = tool_results[0]["content"].as_str().unwrap_or("");
        let item = r
            .split_whitespace()
            .find(|w| w.starts_with("finding:"))
            .unwrap_or("")
            .to_string();
        return sse(&tool_chunks(&[(
            "call_edit",
            "edit_text",
            json!({"ref": item, "field": "description", "find": "outdated", "replace": "deprecated"}),
        )]));
    }
    if names.contains(&"call_edit") {
        return sse(&text_chunks(&format!(
            "Done: {}",
            tool_results[0]["content"].as_str().unwrap_or("")
        )));
    }
    if names.contains(&"call_ask") {
        return sse(&text_chunks(&format!(
            "OK, {}",
            tool_results[0]["content"].as_str().unwrap_or("")
        )));
    }
    if names.contains(&"call_write") {
        return sse(&text_chunks(&format!(
            "Result: {}",
            tool_results[0]["content"].as_str().unwrap_or("")
        )));
    }
    sse(&text_chunks("unexpected"))
}

fn anthropic_sse(events: &[Value]) -> Response {
    let mut body = String::new();
    for e in events {
        body.push_str(&format!(
            "event: {}\ndata: {e}\n\n",
            e["type"].as_str().unwrap()
        ));
    }
    Response::builder()
        .header("content-type", "text/event-stream")
        .body(body.into())
        .unwrap()
}

async fn anthropic(
    State(m): State<Mock>,
    headers: http::HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let mut recorded = body.clone();
    recorded["_headers"] = json!({
        "version": headers.get("anthropic-version").and_then(|v| v.to_str().ok()),
        "key": headers.get("x-api-key").and_then(|v| v.to_str().ok()),
    });
    m.requests.lock().unwrap().push(recorded);
    let msgs = body["messages"].as_array().cloned().unwrap_or_default();
    let last = msgs.last().unwrap();
    let first_block = &last["content"][0];
    if first_block["type"] == "tool_result" {
        return anthropic_sse(&[
            json!({"type": "message_start", "message": {"model": "claude-mock", "content": []}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "The project has "}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "no findings yet."}}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}}),
            json!({"type": "message_stop"}),
        ]);
    }
    anthropic_sse(&[
        json!({"type": "message_start", "message": {"model": "claude-mock", "content": []}}),
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": ""}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "I should look at the findings."}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "sig-123"}}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({"type": "content_block_start", "index": 1, "content_block": {"type": "tool_use", "id": "toolu_1", "name": "outline", "input": {}}}),
        json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": "{\"pa"}}),
        json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": "rt\": \"notes\"}"}}),
        json!({"type": "content_block_stop", "index": 1}),
        json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}}),
        json!({"type": "message_stop"}),
    ])
}

async fn spawn_mock(mock: Mock) -> String {
    use axum::routing::post;
    let app = axum::Router::new()
        .route("/v1/chat/completions", post(openai))
        .route("/v1/messages", post(anthropic))
        .with_state(mock);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

async fn wait_done(c: &mut Client, thread: &str) -> Value {
    for _ in 0..100 {
        let (_, t) = c.get(&format!("/api/v1/utils/chat/{thread}/")).await;
        if t["run_status"] != "running" {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("run did not finish");
}

fn sse_events(body: &[u8]) -> Vec<Value> {
    String::from_utf8_lossy(body)
        .split("\n\n")
        .filter_map(|frame| {
            frame
                .lines()
                .find_map(|l| l.strip_prefix("data: "))
                .and_then(|d| serde_json::from_str(d).ok())
        })
        .collect()
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn agent_modes_interrupts_cancel_and_providers() {
    let Some(ctx) = context().await else { return };
    let mock = Mock::default();
    let base = spawn_mock(mock.clone()).await;
    let mut db = std::collections::HashMap::new();
    db.insert(
        "AI_AGENT_MODELS".to_string(),
        json!([
            json!({"id": "mock", "label": "Mock model", "model": "mock-1", "api_key": "sk-test", "base_url": format!("{base}/v1")}).to_string(),
            json!({"id": "claude", "model": "claude-opus-5-5", "provider": "anthropic", "api_key": "ant-test", "base_url": base}).to_string(),
            json!({"id": "secret", "model": "x", "base_url": base, "hidden": true}).to_string(),
        ]),
    );
    db.insert(
        "AI_AGENT_SYSTEM_PROMPT".to_string(),
        json!("Always be precise."),
    );
    ctx.config.set_db_values(db);

    let mut a = Client::new(ctx.clone());
    let (name, pw) = create_user(&ctx, true).await;
    for _ in 0..2 {
        assert_eq!(
            a.post(
                "/api/v1/auth/login/",
                json!({"username": &name, "password": &pw})
            )
            .await
            .0,
            StatusCode::OK
        );
    }
    assert_eq!(
        a.post("/api/v1/pentestusers/self/admin/enable/", json!({}))
            .await
            .0,
        StatusCode::OK
    );
    let (_, settings) = a.get("/api/public/utils/settings/").await;
    let ids: Vec<&str> = settings["ai_agent_models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["mock", "claude"], "hidden models are not listed");

    let (_, design) = a
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "AI Design", "scope": "global"}),
        )
        .await;
    let (_, project) = a
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "AI project", "project_type": design["id"]}),
        )
        .await;
    let pid = project["id"].as_str().unwrap().to_string();
    // Project instructions for the assistant, with one guide below them.
    let (_, instructions) = a
        .post(
            &format!("/api/v1/pentestprojects/{pid}/notes/"),
            json!({"title": "Assistant instructions", "text": "Use the customer's naming: ACME-WEB."}),
        )
        .await;
    a.post(&format!("/api/v1/pentestprojects/{pid}/notes/"), json!({"title": "Retest guide", "text": "How retest findings are written.\n\nDetails follow.", "parent": instructions["id"]})).await;
    let tag = format!("aitest-{}", axiom_crypto::hash::random_hex(3));
    *mock.tag.lock().unwrap() = tag.clone();
    let (_, tmpl) = a
        .post(
            "/api/v1/findingtemplates/",
            json!({"tags": [tag, "tls"], "translations": [{"language": "en-US", "is_main": true, "data": {"title": "Outdated TLS versions", "description": "The server supports outdated protocol versions."}}]}),
        )
        .await;
    assert!(tmpl["id"].is_string(), "{tmpl}");

    // Validation.
    assert_eq!(
        a.post(
            "/api/v1/utils/chat/",
            json!({"agent": "project_agent", "project": pid})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        a.post(
            "/api/v1/utils/chat/",
            json!({"agent": "project_agent", "project": pid, "messages": ["x"], "model": "secret"})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        a.post(
            "/api/v1/utils/chat/",
            json!({"agent": "nope", "project": pid, "messages": ["x"]})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );

    // Agent mode: read, search templates, create from template, edit markdown.
    let (s, started) = a
        .post("/api/v1/utils/chat/", json!({"agent": "project_agent", "model": "mock", "project": pid, "messages": ["Add the TLS finding for 10.0.0.7"], "context": {"finding_id": null}}))
        .await;
    assert_eq!(s, StatusCode::OK, "{started}");
    let thread = started["thread_id"].as_str().unwrap().to_string();
    let t = wait_done(&mut a, &thread).await;
    assert_eq!(t["run_status"], "completed", "{t}");
    assert_eq!(t["title"], "Add the TLS finding for 10.0.0.7");
    let (_, findings) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/findings/"))
        .await;
    let f = findings
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["data"]["title"] == "Outdated TLS versions")
        .expect("finding created from template");
    assert_eq!(f["template"], tmpl["id"]);
    assert_eq!(f["data"]["affected_components"], json!(["10.0.0.7:443"]));
    assert_eq!(
        f["data"]["description"],
        "The server supports deprecated protocol versions."
    );
    let msgs = t["messages"].as_array().unwrap();
    assert_eq!(msgs[0]["role"], "user");
    let tool_names: Vec<&str> = msgs
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["tool_call"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        tool_names,
        ["outline", "find_templates", "add_finding", "edit_text"]
    );
    assert!(
        msgs.iter()
            .all(|m| m["role"] != "tool" || m["tool_call"]["status"] == "success"),
        "{msgs:#?}"
    );
    let created = msgs
        .iter()
        .find(|m| m["tool_call"]["name"] == "add_finding")
        .unwrap();
    assert_eq!(created["tool_call"]["output"]["id"], f["id"]);
    assert!(
        msgs.last().unwrap()["text"]
            .as_str()
            .unwrap()
            .starts_with("Done: Replaced 1 passage in description of finding:")
    );
    // What the model saw: system prompt with admin and project instructions, a context block.
    let first = mock
        .requests
        .lock()
        .unwrap()
        .iter()
        .find(|r| last_user_text(r["messages"].as_array().unwrap()).contains("TLS"))
        .cloned()
        .unwrap();
    let system = first["messages"][0]["content"].as_str().unwrap();
    assert!(
        system.contains("Current mode: Agent")
            && system.contains("Always be precise.")
            && system.contains("ACME-WEB")
            && system.contains("\"Retest guide\": How retest findings are written."),
        "{system}"
    );
    assert!(
        first["messages"][1]["content"]
            .as_str()
            .unwrap()
            .starts_with("<situation>")
    );
    let tools: Vec<&str> = first["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap())
        .collect();
    assert!(
        tools.contains(&"add_finding")
            && tools.contains(&"read_guide")
            && !tools.contains(&"inspect_image")
    );
    // The instruction notes are not shown as project notes.
    let outlines: Vec<String> = mock
        .requests
        .lock()
        .unwrap()
        .iter()
        .flat_map(|r| r["messages"].as_array().cloned().unwrap_or_default())
        .filter(|m| m["role"] == "tool" && m["tool_call_id"] == "call_read")
        .map(|m| m["content"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(!outlines.is_empty());
    assert!(
        outlines.iter().all(|o| o.contains("NOTES (")
            && !o.contains("Retest guide")
            && !o.contains("Assistant instructions")),
        "{outlines:?}"
    );

    // The finished thread streams its snapshot and status.
    let (s, body, h) = a
        .raw(
            Method::GET,
            &format!("/api/v1/utils/chat/{thread}/stream/"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h["content-type"], "text/event-stream");
    let events = sse_events(&body);
    assert_eq!(events[0]["type"], "snapshot");
    assert_eq!(
        events[0]["content"]["messages"].as_array().unwrap().len(),
        msgs.len()
    );
    assert_eq!(events.last().unwrap()["content"]["status"], "completed");

    // Ask mode: write tools are not offered and refused when called anyway.
    let before = findings.as_array().unwrap().len();
    let (_, started) = a.post("/api/v1/utils/chat/", json!({"agent": "project_ask", "model": "mock", "project": pid, "messages": ["Create a finding anyway"]})).await;
    let ask_thread = started["thread_id"].as_str().unwrap().to_string();
    let t = wait_done(&mut a, &ask_thread).await;
    assert_eq!(t["run_status"], "completed");
    let tool = t["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool")
        .unwrap();
    assert_eq!(tool["tool_call"]["status"], "error");
    assert!(
        t["messages"].as_array().unwrap().last().unwrap()["text"]
            .as_str()
            .unwrap()
            .contains("not available in Ask mode")
    );
    let (_, findings) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/findings/"))
        .await;
    assert_eq!(findings.as_array().unwrap().len(), before);
    let ask_req = mock
        .requests
        .lock()
        .unwrap()
        .iter()
        .find(|r| last_user_text(r["messages"].as_array().unwrap()).contains("anyway"))
        .cloned()
        .unwrap();
    assert!(
        !ask_req["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["function"]["name"] == "add_finding")
    );

    // A question: the run stops with a question, the answer resumes it.
    let (_, started) = a
        .post(
            "/api/v1/utils/chat/",
            json!({"agent": "project_agent", "project": pid, "messages": ["Which language?"]}),
        )
        .await;
    let q_thread = started["thread_id"].as_str().unwrap().to_string();
    let t = wait_done(&mut a, &q_thread).await;
    assert_eq!(t["run_status"], "interrupted", "{t}");
    assert_eq!(t["model"], Value::Null, "default model used");
    let interrupt = &t["interrupts"][0];
    assert_eq!(interrupt["value"]["options"], json!(["English", "German"]));
    let iid = interrupt["id"].as_str().unwrap();
    assert_eq!(
        a.post("/api/v1/utils/chat/", json!({"resume": {iid: "German"}}))
            .await
            .0,
        StatusCode::BAD_REQUEST,
        "resume needs the thread id"
    );
    let (s, _) = a
        .post(
            "/api/v1/utils/chat/",
            json!({"id": q_thread, "resume": {iid: "German"}}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let t = wait_done(&mut a, &q_thread).await;
    assert_eq!(t["run_status"], "completed");
    assert_eq!(t["interrupts"], json!([]));
    assert_eq!(
        t["messages"].as_array().unwrap().last().unwrap()["text"],
        "OK, Answer from the user: German"
    );

    // Live stream of a running run, busy thread, cancel.
    let (_, started) = a
        .post(
            "/api/v1/utils/chat/",
            json!({"agent": "project_ask", "project": pid, "messages": ["Something slow please"]}),
        )
        .await;
    let slow = started["thread_id"].as_str().unwrap().to_string();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (s, busy) = a
        .post(
            "/api/v1/utils/chat/",
            json!({"id": slow, "messages": ["again"]}),
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT, "{busy}");
    assert_eq!(busy["code"], "thread_busy");
    let ctx2 = ctx.clone();
    let mut b = Client::new(ctx2);
    b.cookies = a.cookies.clone();
    let slow2 = slow.clone();
    let stream = tokio::spawn(async move {
        b.raw(
            Method::GET,
            &format!("/api/v1/utils/chat/{slow2}/stream/"),
            None,
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (s, c) = a
        .post(&format!("/api/v1/utils/chat/{slow}/cancel/"), json!({}))
        .await;
    assert_eq!(s, StatusCode::OK, "{c}");
    let (_, body, _) = tokio::time::timeout(Duration::from_secs(5), stream)
        .await
        .expect("stream ends on cancel")
        .unwrap();
    let events = sse_events(&body);
    assert_eq!(events[0]["type"], "snapshot");
    assert_eq!(
        events[0]["content"]["messages"][0]["text"],
        "Something slow please"
    );
    assert_eq!(events.last().unwrap()["content"]["status"], "cancelled");
    assert_eq!(
        a.post(&format!("/api/v1/utils/chat/{slow}/cancel/"), json!({}))
            .await
            .0,
        StatusCode::NOT_FOUND
    );

    // Anthropic: thinking and tool_use blocks come back unchanged with the tool result.
    let (_, started) = a.post("/api/v1/utils/chat/", json!({"agent": "project_ask", "model": "claude", "project": pid, "messages": ["What is in the project?"]})).await;
    let c_thread = started["thread_id"].as_str().unwrap().to_string();
    let t = wait_done(&mut a, &c_thread).await;
    assert_eq!(t["run_status"], "completed", "{t}");
    let entries = t["messages"].as_array().unwrap();
    assert_eq!(entries[1]["reasoning"], "I should look at the findings.");
    assert_eq!(entries[2]["tool_call"]["args"], json!({"part": "notes"}));
    assert_eq!(
        entries.last().unwrap()["text"],
        "The project has no findings yet."
    );
    let reqs: Vec<Value> = mock
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r["model"] == "claude-opus-5-5")
        .cloned()
        .collect();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0]["_headers"]["version"], "2026-10-21");
    assert_eq!(reqs[0]["_headers"]["key"], "ant-test");
    assert_eq!(reqs[0]["thinking"]["type"], "adaptive");
    assert!(
        reqs[0].get("fallbacks").is_none(),
        "no server-side fallbacks through a custom base URL"
    );
    assert_eq!(reqs[0]["tools"][0]["eager_input_streaming"], true);
    let second = reqs[1]["messages"].as_array().unwrap();
    let assistant = &second[1];
    assert_eq!(assistant["role"], "assistant");
    assert_eq!(
        assistant["content"][0],
        json!({"type": "thinking", "thinking": "I should look at the findings.", "signature": "sig-123"})
    );
    assert_eq!(assistant["content"][1]["input"], json!({"part": "notes"}));
    assert_eq!(second[2]["content"][0]["type"], "tool_result");
    assert!(
        second[2]["content"][0]["content"]
            .as_str()
            .unwrap()
            .contains("NOTES (")
    );

    // Listing and deleting threads.
    let (_, list) = a.get(&format!("/api/v1/utils/chat/?project={pid}")).await;
    assert_eq!(list.as_array().unwrap().len(), 5);
    let (_, other_name_pw) = (0, create_user(&ctx, false).await);
    let mut other = login(&ctx, &other_name_pw.0, &other_name_pw.1).await;
    assert_eq!(
        other.get(&format!("/api/v1/utils/chat/{thread}/")).await.0,
        StatusCode::NOT_FOUND,
        "threads are private"
    );
    assert_eq!(
        a.delete(&format!("/api/v1/utils/chat/{thread}/")).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        a.get(&format!("/api/v1/utils/chat/{thread}/")).await.0,
        StatusCode::NOT_FOUND
    );
}

/// Logs in a new superuser with admin mode on.
async fn admin_client(ctx: &axiom_core::AppContext) -> Client {
    let mut a = Client::new(ctx.clone());
    let (name, pw) = create_user(ctx, true).await;
    for _ in 0..2 {
        a.post(
            "/api/v1/auth/login/",
            json!({"username": &name, "password": &pw}),
        )
        .await;
    }
    a.post("/api/v1/pentestusers/self/admin/enable/", json!({}))
        .await;
    a
}

fn script(calls: Value) -> String {
    format!("SCRIPT: {calls}")
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn tools_read_and_write_through_the_services() {
    let Some(ctx) = context().await else { return };
    let mock = Mock::default();
    let base = spawn_mock(mock.clone()).await;
    let mut db = std::collections::HashMap::new();
    db.insert(
        "AI_AGENT_MODELS".to_string(),
        json!([
            json!({"id": "mock", "model": "mock-1", "base_url": format!("{base}/v1")}).to_string()
        ]),
    );
    ctx.config.set_db_values(db);
    let mut a = admin_client(&ctx).await;

    let (_, design) = a
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "AI Tools Design", "scope": "global"}),
        )
        .await;
    let (_, project) = a
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "AI tools", "project_type": design["id"]}),
        )
        .await;
    let pid = project["id"].as_str().unwrap().to_string();
    let (s, finding) = a
        .post(
            &format!("/api/v1/pentestprojects/{pid}/findings/"),
            json!({"data": {"title": "Old title", "description": "An outdated library is used."}}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{finding}");
    let fid = finding["id"].as_str().unwrap().to_string();
    let (_, sections) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/sections/"))
        .await;
    let section = sections[0]["id"].as_str().unwrap().to_string();
    let (_, ins) = a
        .post(
            &format!("/api/v1/pentestprojects/{pid}/notes/"),
            json!({"title": "assistant instructions", "text": "Be formal."}),
        )
        .await;
    let ins_id = ins["id"].as_str().unwrap().to_string();
    a.post(
        &format!("/api/v1/pentestprojects/{pid}/notes/"),
        json!({"title": "Retest guide", "text": "Mark fixed findings.", "parent": ins_id}),
    )
    .await;

    let calls = json!([
        {"name": "search_project", "args": {"text": "OUTDATED"}},
        {"name": "set_field", "args": {"ref": format!("finding:{fid}"), "field": "title", "value": "Weak library"}},
        {"name": "add_note", "args": {"title": "Agent note", "text": "line 1\r\nline 2"}},
        {"name": "read_guide", "args": {"guide": "retest GUIDE"}},
        {"name": "open_item", "args": {"ref": format!("note:{ins_id}")}},
        {"name": "add_note", "args": {"title": "Sneaky", "parent": format!("note:{ins_id}")}},
        {"name": "set_field", "args": {"ref": format!("finding:{fid}"), "field": "no_such_field", "value": 1}},
        {"name": "open_item", "args": {"ref": format!("section:{section}")}},
        {"name": "plan_steps", "args": {"steps": [{"step": "Look", "state": "done"}, {"step": "Write", "state": "active"}]}},
        {"name": "edit_text", "args": {"ref": format!("finding:{fid}"), "field": "description", "find": "library", "replace": "component"}},
        {"name": "open_item", "args": {"ref": "/project/findings"}},
        {"name": "inspect_image", "args": {"image": "x.png"}}
    ]);
    let (s, started) = a
        .post(
            "/api/v1/utils/chat/",
            json!({"agent": "project_agent", "project": pid, "messages": [script(calls)],
                   "context": {"finding_id": fid}}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{started}");
    let thread = started["thread_id"].as_str().unwrap().to_string();
    let t = wait_done(&mut a, &thread).await;
    assert_eq!(t["run_status"], "completed", "{t}");
    let tools: Vec<&Value> = t["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| &m["tool_call"])
        .collect();
    let statuses: Vec<&str> = tools
        .iter()
        .map(|c| c["status"].as_str().unwrap())
        .collect();
    assert_eq!(
        statuses,
        [
            "success", "success", "success", "success", "error", "error", "error", "success",
            "success", "success", "error", "error"
        ],
        "{tools:#?}"
    );
    assert_eq!(tools[1]["output"]["type"], "finding");
    assert_eq!(tools[2]["output"]["type"], "note");
    assert_eq!(tools[8]["output"]["steps"][1]["state"], "active");

    // What the model read.
    let reqs = mock.requests.lock().unwrap().clone();
    let last = reqs.last().unwrap()["messages"].as_array().unwrap().clone();
    let result = |id: &str| {
        last.iter().find(|m| m["tool_call_id"] == id).unwrap()["content"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert!(
        result("s0").contains(&format!("finding:{fid}")),
        "{}",
        result("s0")
    );
    assert!(result("s0").contains("description"));
    assert!(result("s3").contains("Mark fixed findings."));
    assert!(result("s4").starts_with("Not found"));
    assert!(result("s6").contains("no field \"no_such_field\""));
    assert!(result("s7").starts_with(&format!("[section:{section}]")));
    assert!(result("s10").contains("not a reference"));
    let situation = last
        .iter()
        .find(|m| {
            m["content"]
                .as_str()
                .is_some_and(|c| c.starts_with("<situation>"))
        })
        .unwrap();
    assert!(
        situation["content"]
            .as_str()
            .unwrap()
            .contains(&format!("finding:{fid} \"Old title\"")),
        "{situation}"
    );
    let system = last[0]["content"].as_str().unwrap();
    assert!(
        system.contains("Be formal.") && system.contains("\"Retest guide\": Mark fixed findings.")
    );

    // The effects, through the REST API.
    let (_, f) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/findings/{fid}/"))
        .await;
    assert_eq!(f["data"]["title"], "Weak library");
    assert_eq!(f["data"]["description"], "An outdated component is used.");
    let (_, notes) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/notes/"))
        .await;
    let notes = notes.as_array().unwrap();
    let agent_note = notes.iter().find(|n| n["title"] == "Agent note").unwrap();
    assert_eq!(
        agent_note["text"], "line 1\nline 2",
        "line breaks normalised"
    );
    assert!(!notes.iter().any(|n| n["title"] == "Sneaky"));

    // Finished projects only get Ask mode.
    let (s, _) = a
        .patch(
            &format!("/api/v1/pentestprojects/{pid}/readonly/"),
            json!({"readonly": true}),
        )
        .await;
    assert!(s.is_success());
    let (s, body) = a
        .post(
            "/api/v1/utils/chat/",
            json!({"id": thread, "agent": "project_agent", "messages": ["more"]}),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "agent_not_allowed");
    let (s, _) = a
        .post(
            "/api/v1/utils/chat/",
            json!({"id": thread, "agent": "project_ask", "messages": ["Hello"]}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let t = wait_done(&mut a, &thread).await;
    assert_eq!(t["run_status"], "completed");
    assert_eq!(t["agent"], "project_ask");

    // A run whose server stopped (no heartbeat for over a minute) is reported as failed.
    axiom_db::sqlx::query(
        "UPDATE chat_threads SET run_state = 'running', run_id = gen_random_uuid(), \
         run_heartbeat = now() - interval '5 minutes' WHERE id = $1::uuid",
    )
    .bind(&thread)
    .execute(&ctx.db.pool)
    .await
    .unwrap();
    let (_, t) = a.get(&format!("/api/v1/utils/chat/{thread}/")).await;
    assert_eq!(t["run_status"], "error");
    assert!(t["run_error"].as_str().unwrap().contains("stopped"));

    // Switched off: the API refuses.
    let mut db = std::collections::HashMap::new();
    db.insert("AI_AGENT_ENABLED".to_string(), json!(false));
    ctx.config.set_db_values(db);
    assert_eq!(
        a.get(&format!("/api/v1/utils/chat/?project={pid}")).await.0,
        StatusCode::FORBIDDEN
    );
}

/// `edit_text` reads a field, changes it and writes it back. Runs at the same time on the same
/// field must each see the others' results (the read and the write happen under the project's
/// collaboration lock); otherwise all but the last replacement are lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs DATABASE_URL"]
async fn concurrent_edits_of_one_field_are_not_lost() {
    use axiom_ai::message::ToolCall;
    use axiom_ai::store::Mode;
    use axiom_ai::toolbox::{Budget, Env, execute};

    let Some(ctx) = context().await else { return };
    let mut a = admin_client(&ctx).await;
    let (_, design) = a
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "AI Concurrency Design", "scope": "global"}),
        )
        .await;
    let (_, project) = a
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "AI concurrency", "project_type": design["id"]}),
        )
        .await;
    let pid = project["id"].as_str().unwrap().to_string();
    const N: usize = 8;
    let markers: String = (0..N).map(|i| format!("[{i}] ")).collect();
    let (s, finding) = a
        .post(
            &format!("/api/v1/pentestprojects/{pid}/findings/"),
            json!({"data": {"title": "Race", "description": markers.trim_end()}}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{finding}");
    let fid = finding["id"].as_str().unwrap().to_string();
    let (s, note) = a
        .post(
            &format!("/api/v1/pentestprojects/{pid}/notes/"),
            json!({"title": "Race note", "text": markers.trim_end()}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{note}");
    let nid = note["id"].as_str().unwrap().to_string();

    let (_, me) = a.get("/api/v1/pentestusers/self/").await;
    let uid = uuid::Uuid::parse_str(me["id"].as_str().unwrap()).unwrap();
    let user = axiom_db::users::get(&ctx.db.pool, uid)
        .await
        .unwrap()
        .unwrap();
    let caller = axiom_core::access::Caller::new(user.into(), true);
    let model =
        axiom_ai::config::ModelConfig::parse(&json!({"id": "mock", "model": "mock-1"})).unwrap();
    let budget = Budget::new(100);
    let cancel = tokio_util::sync::CancellationToken::new();
    let env = Env {
        ctx: &ctx,
        caller: &caller,
        project_id: uuid::Uuid::parse_str(&pid).unwrap(),
        mode: Mode::Agent,
        model: &model,
        budget: &budget,
        cancel: &cancel,
        helper: false,
    };
    let calls: Vec<ToolCall> = (0..N)
        .flat_map(|i| {
            [format!("finding:{fid}"), format!("note:{nid}")]
                .into_iter()
                .enumerate()
                .map(move |(k, r)| ToolCall {
                    id: format!("c{i}-{k}"),
                    name: "edit_text".into(),
                    args: json!({"ref": r, "field": if k == 0 { "description" } else { "text" },
                                 "find": format!("[{i}]"), "replace": format!("<{i}>")}),
                })
        })
        .collect();
    let results = futures_util::future::join_all(calls.iter().map(|c| execute(&env, c))).await;
    for r in &results {
        assert_eq!(r.status, "success", "{r:?}");
    }

    let expected: String = (0..N).map(|i| format!("<{i}> ")).collect();
    let (_, f) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/findings/{fid}/"))
        .await;
    assert_eq!(f["data"]["description"], expected.trim_end(), "finding");
    let (_, n) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/notes/{nid}/"))
        .await;
    assert_eq!(n["text"], expected.trim_end(), "note");
}
