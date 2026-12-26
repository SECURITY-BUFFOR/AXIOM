//! AXIOM demo plugin (WebAssembly).
//!
//! `handle_http` receives `{method, path, query, headers, body, user}` and returns
//! `{status, headers, body}`. `on_event` receives domain events. Everything else goes through
//! the host functions declared below.

use extism_pdk::*;
use serde_json::{json, Value};

#[host_fn]
extern "ExtismHost" {
    fn axiom_log(level: String, message: String);
    fn axiom_config_get(key: String) -> String;
    fn axiom_kv_get(key: String) -> String;
    fn axiom_kv_set(key: String, value: String) -> String;
    fn axiom_kv_list(prefix: String) -> String;
    fn axiom_api_call(request: String) -> String;
}

fn kv_get(key: &str) -> Result<Value, Error> {
    let raw = unsafe { axiom_kv_get(key.to_string())? };
    Ok(serde_json::from_str(&raw).unwrap_or(Value::Null))
}

fn kv_set(key: &str, value: &Value) -> Result<(), Error> {
    unsafe { axiom_kv_set(key.to_string(), value.to_string())? };
    Ok(())
}

fn reply(status: u16, body: Value) -> FnResult<String> {
    Ok(json!({"status": status, "headers": {"content-type": "application/json"}, "body": body}).to_string())
}

#[plugin_fn]
pub fn handle_http(input: String) -> FnResult<String> {
    let req: Value = serde_json::from_str(&input)?;
    let method = req["method"].as_str().unwrap_or("GET");
    let path = req["path"].as_str().unwrap_or("/");
    let user = [&req["user"]["name"], &req["user"]["username"]].iter().filter_map(|v| v.as_str()).find(|s| !s.trim().is_empty()).unwrap_or("stranger").to_string();

    match (method, path) {
        ("GET", "/hello") => {
            let greeting = unsafe { axiom_config_get("PLUGIN_DEMOPLUGIN_GREETING".into())? };
            let greeting: Value = serde_json::from_str(&greeting).unwrap_or(Value::Null);
            let greeting = greeting.as_str().unwrap_or("Hello");
            reply(200, json!({"message": format!("{greeting}, {user}!")}))
        }
        ("GET", "/notes") => {
            let raw = unsafe { axiom_kv_list("note:".into())? };
            let notes: Value = serde_json::from_str(&raw).unwrap_or(json!([]));
            let list: Vec<Value> = notes.as_array().into_iter().flatten().map(|e| e["value"].clone()).collect();
            reply(200, json!(list))
        }
        ("POST", "/notes") => {
            let body: Value = serde_json::from_str(req["body"].as_str().unwrap_or("{}")).unwrap_or(Value::Null);
            let text = body["text"].as_str().unwrap_or("").trim().to_string();
            if text.is_empty() {
                return reply(400, json!({"text": ["This field may not be blank."]}));
            }
            let n = kv_get("note_counter")?.as_i64().unwrap_or(0) + 1;
            kv_set("note_counter", &json!(n))?;
            let note = json!({"id": n, "text": text, "author": user});
            kv_set(&format!("note:{n:08}"), &note)?;
            unsafe { axiom_log("info".into(), format!("note {n} added by {user}"))? };
            reply(201, note)
        }
        ("GET", "/events") => {
            let raw = unsafe { axiom_kv_list("event:".into())? };
            let counts: Value = serde_json::from_str(&raw).unwrap_or(json!([]));
            let map: serde_json::Map<String, Value> = counts
                .as_array()
                .into_iter()
                .flatten()
                .map(|e| (e["key"].as_str().unwrap_or("").trim_start_matches("event:").to_string(), e["value"].clone()))
                .collect();
            reply(200, Value::Object(map))
        }
        ("GET", "/projects") => {
            // Calls the AXIOM API as the requesting user: only their projects are visible.
            let res = unsafe { axiom_api_call(json!({"method": "GET", "path": "/api/v1/pentestprojects/?page_size=100"}).to_string())? };
            let res: Value = serde_json::from_str(&res)?;
            let names: Vec<Value> = res["body"]["results"].as_array().into_iter().flatten().map(|p| p["name"].clone()).collect();
            reply(200, json!({"count": names.len(), "names": names}))
        }
        _ => reply(404, json!({"detail": "Not found."})),
    }
}

#[plugin_fn]
pub fn on_event(input: String) -> FnResult<String> {
    let event: Value = serde_json::from_str(&input)?;
    let kind = event["type"].as_str().unwrap_or("unknown");
    let key = format!("event:{kind}");
    let n = kv_get(&key)?.as_i64().unwrap_or(0) + 1;
    kv_set(&key, &json!(n))?;
    Ok(String::new())
}
