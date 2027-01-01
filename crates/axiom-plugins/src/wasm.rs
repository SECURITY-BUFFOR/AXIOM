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
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axiom_core::AppContext;
use extism::{
    CompiledPlugin, Manifest as XManifest, PTR, Plugin, PluginBuilder, UserData, Wasm, host_fn,
};
use serde_json::{Value, json};
use tokio::sync::{Mutex, Semaphore};
use tower::ServiceExt;
use uuid::Uuid;

use crate::manifest::Manifest;

/// Most requests of users that wait for a plugin, which does one after the other.
const MAX_WAITING: usize = 64;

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
    /// Longest time for a call, also while AXIOM works for the plugin.
    timeout: Duration,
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
    let (router, call, timeout) = {
        let s = user_data.get()?;
        let s = s.lock().map_err(|_| extism::Error::msg("host state poisoned"))?;
        (s.router.clone(), s.call.clone(), s.timeout)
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
    let answer = async move {
        // The router always answers.
        let Ok(res) = router.oneshot(request).await;
        let status = res.status().as_u16();
        let bytes = http_body_util::BodyExt::collect(res.into_body()).await.map_err(|e| e.to_string())?.to_bytes();
        let body: Value = serde_json::from_slice(&bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        Ok::<_, String>(json!({"status": status, "body": body}))
    };
    // The time limit of the sandbox does not count while the plugin waits for AXIOM.
    let out = block(async { tokio::time::timeout(timeout, answer).await });
    let out = out.unwrap_or_else(|_| Ok(json!({"status": 504, "body": {"detail": "The API did not answer in time"}})));
    Ok(out.map_err(extism::Error::msg)?.to_string())
});

pub struct WasmPlugin {
    /// Waited for without a thread: those are for all of AXIOM.
    plugin: Arc<Mutex<Plugin>>,
    compiled: Arc<CompiledPlugin>,
    waiting: Semaphore,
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
        let timeout = Duration::from_millis(manifest.backend.timeout_ms.unwrap_or(10_000));
        let mut xm = XManifest::new([Wasm::file(&module)])
            .with_timeout(timeout)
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
            timeout,
        });
        let s = || state.clone();
        let builder = PluginBuilder::new(xm)
            .with_wasi(false)
            .with_function("axiom_log", [PTR, PTR], [], s(), axiom_log)
            .with_function("axiom_config_get", [PTR], [PTR], s(), axiom_config_get)
            .with_function("axiom_kv_get", [PTR], [PTR], s(), axiom_kv_get)
            .with_function("axiom_kv_set", [PTR, PTR], [PTR], s(), axiom_kv_set)
            .with_function("axiom_kv_delete", [PTR], [PTR], s(), axiom_kv_delete)
            .with_function("axiom_kv_list", [PTR], [PTR], s(), axiom_kv_list)
            .with_function("axiom_api_call", [PTR], [PTR], s(), axiom_api_call);
        let compiled = CompiledPlugin::new(builder)
            .map_err(|e| anyhow::anyhow!("cannot load {}: {e}", module.display()))?;
        let plugin = Plugin::new_from_compiled(&compiled)
            .map_err(|e| anyhow::anyhow!("cannot load {}: {e}", module.display()))?;
        if !plugin.function_exists("handle_http") && !plugin.function_exists("on_event") {
            anyhow::bail!(
                "{} exports neither handle_http nor on_event",
                module.display()
            );
        }
        let has_on_event = plugin.function_exists("on_event");
        Ok(Self {
            plugin: Arc::new(Mutex::new(plugin)),
            compiled: Arc::new(compiled),
            waiting: Semaphore::new(MAX_WAITING),
            state,
            has_on_event,
        })
    }

    /// Answers the request of a user; `None` when too many wait already.
    pub async fn request(&self, input: Value, call: CallContext) -> Option<anyhow::Result<Value>> {
        let _place = self.waiting.try_acquire().ok()?;
        Some(self.call("handle_http", input, Some(call)).await)
    }

    /// Calls an export with JSON in and out, one call after the other.
    pub async fn call(
        &self,
        function: &'static str,
        input: Value,
        call: Option<CallContext>,
    ) -> anyhow::Result<Value> {
        let mut plugin = self.plugin.clone().lock_owned().await;
        let (state, compiled) = (self.state.clone(), self.compiled.clone());
        tokio::task::spawn_blocking(move || {
            if !plugin.function_exists(function) {
                anyhow::bail!("plugin does not export {function}");
            }
            set_call(&state, call);
            let res = plugin.call::<String, String>(function, input.to_string());
            set_call(&state, None);
            if res.is_err() {
                // What a call that was cut off left in the memory would break the next ones.
                *plugin = Plugin::new_from_compiled(&compiled)?;
            }
            let out = res?;
            if out.trim().is_empty() {
                return Ok(Value::Null);
            }
            Ok(serde_json::from_str(&out).unwrap_or(Value::String(out)))
        })
        .await?
    }
}

fn set_call(state: &UserData<HostState>, call: Option<CallContext>) {
    if let Ok(s) = state.get()
        && let Ok(mut s) = s.lock()
    {
        s.call = call;
    }
}
