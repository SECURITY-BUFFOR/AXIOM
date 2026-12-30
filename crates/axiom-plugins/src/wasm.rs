//! WebAssembly plugins (Extism). Each call runs in a sandbox with a memory limit and a timeout;
//! the plugin reaches AXIOM only through these host functions (all take and return strings,
//! JSON where structured):
//!
//! | function | input | output |
//! |----------|-------|--------|
//! | `axiom_log` | level, message | — |
//! | `axiom_config_get` | setting id (only the plugin's own) | JSON value |
//! | `axiom_kv_get` / `axiom_kv_set` / `axiom_kv_delete` / `axiom_kv_list` | key [, JSON value] | JSON |
//! | `axiom_api_call` | `{method, path, body}` | `{status, body}` — the AXIOM API as the requesting user |
//!
//! Plugin exports: `handle_http` (`{method, path, query, headers, body, user}` → `{status,
//! headers, body}`) and optionally `on_event` (event JSON).

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axiom_core::AppContext;
use extism::{Manifest as XManifest, PTR, Plugin, PluginBuilder, UserData, Wasm, host_fn};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crate::manifest::Manifest;

/// Credentials of the HTTP request a call serves (forwarded by `axiom_api_call`).
#[derive(Clone, Default)]
pub struct CallContext {
    pub cookie: Option<String>,
    pub authorization: Option<String>,
    pub csrf: Option<String>,
}

pub struct HostState {
    ctx: AppContext,
    plugin_id: Uuid,
    config_ids: Vec<String>,
    router: Arc<OnceLock<axum::Router>>,
    call: Option<CallContext>,
}

fn block<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Handle::current().block_on(f)
}

fn state(user_data: &UserData<HostState>) -> Result<(AppContext, Uuid), extism::Error> {
    let s = user_data.get()?;
    let s = s
        .lock()
        .map_err(|_| extism::Error::msg("host state poisoned"))?;
    Ok((s.ctx.clone(), s.plugin_id))
}

host_fn!(axiom_log(user_data: HostState; level: String, message: String) {
    let (_, id) = state(&user_data)?;
    match level.as_str() {
        "error" => tracing::error!(plugin = %id, "{message}"),
        "warn" => tracing::warn!(plugin = %id, "{message}"),
        "debug" => tracing::debug!(plugin = %id, "{message}"),
        _ => tracing::info!(plugin = %id, "{message}"),
    }
    Ok(())
});

host_fn!(axiom_config_get(user_data: HostState; key: String) -> String {
    let s = user_data.get()?;
    let s = s.lock().map_err(|_| extism::Error::msg("host state poisoned"))?;
    if !s.config_ids.contains(&key) {
        return Ok("null".to_string());
    }
    Ok(s.ctx.config.get(&key).to_string())
});

host_fn!(axiom_kv_get(user_data: HostState; key: String) -> String {
    let (ctx, id) = state(&user_data)?;
    let v = block(crate::kv::get(&ctx, id, &key)).map_err(|e| extism::Error::msg(e.to_string()))?;
    Ok(v.unwrap_or(Value::Null).to_string())
});

host_fn!(axiom_kv_set(user_data: HostState; key: String, value: String) -> String {
    let (ctx, id) = state(&user_data)?;
    let v: Value = serde_json::from_str(&value).map_err(|e| extism::Error::msg(format!("value is not JSON: {e}")))?;
    block(crate::kv::set(&ctx, id, &key, &v)).map_err(|e| extism::Error::msg(e.to_string()))?;
    Ok("true".to_string())
});

host_fn!(axiom_kv_delete(user_data: HostState; key: String) -> String {
    let (ctx, id) = state(&user_data)?;
    block(crate::kv::delete(&ctx, id, &key)).map_err(|e| extism::Error::msg(e.to_string()))?;
    Ok("true".to_string())
});

host_fn!(axiom_kv_list(user_data: HostState; prefix: String) -> String {
    let (ctx, id) = state(&user_data)?;
    let v = block(crate::kv::list(&ctx, id, &prefix)).map_err(|e| extism::Error::msg(e.to_string()))?;
    Ok(Value::Array(v).to_string())
});

host_fn!(axiom_api_call(user_data: HostState; request: String) -> String {
    let (router, call) = {
        let s = user_data.get()?;
        let s = s.lock().map_err(|_| extism::Error::msg("host state poisoned"))?;
        (s.router.clone(), s.call.clone())
    };
    let Some(call) = call else {
        return Ok(json!({"status": 403, "body": {"detail": "API calls are only available while handling a request"}}).to_string());
    };
    let Some(router) = router.get().cloned() else {
        return Ok(json!({"status": 503, "body": {"detail": "API not ready"}}).to_string());
    };
    let req: Value = serde_json::from_str(&request).map_err(|e| extism::Error::msg(e.to_string()))?;
    let path = req["path"].as_str().unwrap_or_default().to_string();
    if !path.starts_with("/api/v1/") {
        return Ok(json!({"status": 400, "body": {"detail": "Only /api/v1/ paths can be called"}}).to_string());
    }
    let method = req["method"].as_str().unwrap_or("GET").to_uppercase();
    // The in-process router has no trailing-slash normalisation (the server adds it).
    let path = match path.split_once('?') {
        Some((p, q)) => format!("{}?{q}", p.trim_end_matches('/')),
        None => path.trim_end_matches('/').to_string(),
    };
    let mut b = http::Request::builder().method(method.as_str()).uri(&path);
    if let Some(c) = &call.cookie { b = b.header(http::header::COOKIE, c); }
    if let Some(a) = &call.authorization { b = b.header(http::header::AUTHORIZATION, a); }
    if let Some(t) = &call.csrf { b = b.header("x-csrftoken", t); }
    let body = match req.get("body") {
        Some(Value::Null) | None => axum::body::Body::empty(),
        Some(v) => {
            b = b.header(http::header::CONTENT_TYPE, "application/json");
            axum::body::Body::from(v.to_string())
        }
    };
    let request = b.body(body).map_err(|e| extism::Error::msg(e.to_string()))?;
    let out = block(async move {
        // The router always answers.
        let Ok(res) = router.oneshot(request).await;
        let status = res.status().as_u16();
        let bytes = http_body_util::BodyExt::collect(res.into_body()).await.map_err(|e| e.to_string())?.to_bytes();
        let body: Value = serde_json::from_slice(&bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        Ok::<_, String>(json!({"status": status, "body": body}))
    }).map_err(extism::Error::msg)?;
    Ok(out.to_string())
});

pub struct WasmPlugin {
    plugin: Mutex<Plugin>,
    state: UserData<HostState>,
    pub has_on_event: bool,
}

impl WasmPlugin {
    pub fn load(
        ctx: &AppContext,
        manifest: &Manifest,
        dir: &Path,
        router: Arc<OnceLock<axum::Router>>,
    ) -> anyhow::Result<Self> {
        let module = dir.join(manifest.backend.module.as_deref().unwrap_or("plugin.wasm"));
        let mut xm = XManifest::new([Wasm::file(&module)])
            .with_timeout(Duration::from_millis(
                manifest.backend.timeout_ms.unwrap_or(10_000),
            ))
            .with_memory_max(manifest.backend.memory_max_pages.unwrap_or(1024));
        xm.allowed_hosts = Some(manifest.backend.allowed_hosts.clone());
        let state = UserData::new(HostState {
            ctx: ctx.clone(),
            plugin_id: manifest.id,
            config_ids: manifest
                .configuration
                .iter()
                .map(|f| f.id.clone())
                .collect(),
            router,
            call: None,
        });
        let s = || state.clone();
        let plugin = PluginBuilder::new(xm)
            .with_wasi(false)
            .with_function("axiom_log", [PTR, PTR], [], s(), axiom_log)
            .with_function("axiom_config_get", [PTR], [PTR], s(), axiom_config_get)
            .with_function("axiom_kv_get", [PTR], [PTR], s(), axiom_kv_get)
            .with_function("axiom_kv_set", [PTR, PTR], [PTR], s(), axiom_kv_set)
            .with_function("axiom_kv_delete", [PTR], [PTR], s(), axiom_kv_delete)
            .with_function("axiom_kv_list", [PTR], [PTR], s(), axiom_kv_list)
            .with_function("axiom_api_call", [PTR], [PTR], s(), axiom_api_call)
            .build()
            .map_err(|e| anyhow::anyhow!("cannot load {}: {e}", module.display()))?;
        if !plugin.function_exists("handle_http") && !plugin.function_exists("on_event") {
            anyhow::bail!(
                "{} exports neither handle_http nor on_event",
                module.display()
            );
        }
        let has_on_event = plugin.function_exists("on_event");
        Ok(Self {
            plugin: Mutex::new(plugin),
            state,
            has_on_event,
        })
    }

    /// Call an export with JSON in and out. Blocking: run on a blocking thread.
    pub fn call(
        &self,
        function: &str,
        input: &Value,
        call: Option<CallContext>,
    ) -> anyhow::Result<Value> {
        let mut plugin = self
            .plugin
            .lock()
            .map_err(|_| anyhow::anyhow!("plugin poisoned"))?;
        if !plugin.function_exists(function) {
            anyhow::bail!("plugin does not export {function}");
        }
        if let Ok(s) = self.state.get()
            && let Ok(mut s) = s.lock()
        {
            s.call = call;
        }
        let res = plugin.call::<String, String>(function, input.to_string());
        if let Ok(s) = self.state.get()
            && let Ok(mut s) = s.lock()
        {
            s.call = None;
        }
        let out = res?;
        if out.trim().is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_str(&out).unwrap_or(Value::String(out)))
    }
}
