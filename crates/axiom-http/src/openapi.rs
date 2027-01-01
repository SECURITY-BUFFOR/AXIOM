//! OpenAPI 3.1 description of the REST API, derived from the route table in `routes/mod.rs`
//! (paths, methods, path parameters, handler names), and a self-contained HTML overview.

use std::collections::HashSet;
use std::sync::LazyLock;

use axum::Json;
use axum::response::Html;
use serde_json::{Map, Value, json};

struct Route {
    path: String,
    ops: Vec<(String, String)>,
}

fn parse() -> Vec<Route> {
    let src = include_str!("routes/mod.rs");
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(i) = rest.find(".route(") {
        let start = i + ".route(".len();
        let b = rest.as_bytes();
        let (mut depth, mut k) = (1, start);
        while depth > 0 && k < b.len() {
            match b[k] {
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            k += 1;
        }
        let body = &rest[start..k.saturating_sub(1)];
        rest = &rest[k..];
        let Some(q1) = body.find('"') else { continue };
        let Some(q2) = body[q1 + 1..].find('"').map(|x| x + q1 + 1) else {
            continue;
        };
        let path = body[q1 + 1..q2].to_string();
        let handlers = &body[q2..];
        let mut ops = Vec::new();
        for m in ["get", "post", "put", "patch", "delete"] {
            for (pos, _) in handlers.match_indices(&format!("{m}(")) {
                if handlers[..pos]
                    .chars()
                    .last()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_')
                {
                    continue;
                }
                let after = &handlers[pos + m.len() + 1..];
                let name: String = after
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == ':')
                    .collect();
                ops.push((m.to_string(), name));
            }
        }
        if !ops.is_empty() && path.starts_with("/api/") {
            out.push(Route { path, ops });
        }
    }
    out
}

/// Answers everybody, without signing in.
fn is_public(path: &str) -> bool {
    path.starts_with("/api/public")
        || path.starts_with("/api/v1/auth/")
        || ["/api/v1", "/api/v1/utils", "/api/v1/utils/healthcheck"].contains(&path)
}

/// How a route can be reached, as OpenAPI says it. Nothing for public routes.
fn security(path: &str) -> Option<Value> {
    if is_public(path) {
        return None;
    }
    let mut ways = vec![json!({"session": []})];
    if !needs_browser(path) {
        ways.push(json!({"apiToken": []}));
    }
    Some(Value::Array(ways))
}

/// What an API token does not open: everything that decides who can sign in.
fn needs_browser(path: &str) -> bool {
    let of_user = path.strip_prefix("/api/v1/pentestusers/{uid}/");
    of_user.is_some_and(|p| p.starts_with("apitokens") || p.starts_with("mfa"))
        || path.starts_with("/api/v1/pentestusers/self/admin/")
        || path == "/api/v1/pentestusers/self/change-password"
}

fn responses(path: &str, public: bool) -> Value {
    if path.starts_with("/api/ws/") {
        return json!({"101": {"description": "A websocket"}, "4XX": {"description": "Refused"}});
    }
    let mut all = json!({
        "2XX": {"description": "Success"},
        "400": {"description": "Validation error ({detail} or field errors)"},
        "403": {"description": "Permission denied"},
        "404": {"description": "Not found"},
        "default": {"description": "Another error ({detail, code})"},
    });
    if !public {
        all["401"] = json!({"description": "Not signed in"});
    }
    all
}

fn spec() -> Value {
    let mut paths = Map::new();
    let mut ids = HashSet::new();
    for r in parse() {
        let params: Vec<Value> = r
            .path
            .split('/')
            .filter_map(|seg| seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')))
            .map(|p| {
                let name = p.trim_start_matches('*');
                json!({"name": name, "in": "path", "required": true, "schema": {"type": "string"}})
            })
            .collect();
        let path = format!("{}/", r.path.replace("{*", "{"));
        let entry = paths.entry(path).or_insert_with(|| json!({}));
        for (method, handler) in &r.ops {
            let (module, op) = handler
                .rsplit_once("::")
                .unwrap_or(("api", handler.as_str()));
            let tag = module.rsplit("::").next().unwrap_or(module);
            let security = security(&r.path);
            // Some handlers answer under more than one address.
            let mut id = format!("{tag}_{op}_{method}");
            let mut n = 1;
            while !ids.insert(id.clone()) {
                n += 1;
                id = format!("{tag}_{op}_{method}_{n}");
            }
            let mut o = json!({
                "operationId": id,
                "summary": op.replace('_', " "),
                "tags": [tag],
                "parameters": params,
                "responses": responses(&r.path, security.is_none()),
            });
            if let Some(security) = security {
                o["security"] = security;
            }
            entry[method] = o;
        }
    }
    json!({
        "openapi": "3.1.0",
        "info": {"title": "AXIOM API", "version": env!("CARGO_PKG_VERSION"), "description": "AXIOM pentest reporting API."},
        "servers": [{"url": "/"}],
        "components": {"securitySchemes": {
            "session": {"type": "apiKey", "in": "cookie", "name": "sessionid", "description": "Session cookie; unsafe methods also need the X-CSRFToken header."},
            "apiToken": {"type": "http", "scheme": "bearer", "description": "API token (Settings → Security)."},
        }},
        "paths": paths,
    })
}

static SPEC: LazyLock<Value> = LazyLock::new(spec);

pub async fn openapi() -> Json<Value> {
    Json(SPEC.clone())
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Endpoint overview without external scripts (the CSP allows only same-origin code).
pub async fn overview() -> Html<String> {
    let mut by_tag: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for (path, item) in SPEC["paths"].as_object().into_iter().flatten() {
        for (method, op) in item.as_object().into_iter().flatten() {
            let tag = op["tags"][0].as_str().unwrap_or("api").to_string();
            by_tag.entry(tag).or_default().push(format!(
                "<tr><td class=\"m {m}\">{M}</td><td><code>{p}</code></td><td>{s}</td></tr>",
                m = esc(method),
                M = esc(&method.to_uppercase()),
                p = esc(path),
                s = esc(op["summary"].as_str().unwrap_or(""))
            ));
        }
    }
    let mut body = String::new();
    for (tag, rows) in &by_tag {
        body.push_str(&format!(
            "<h2>{}</h2><table>{}</table>",
            esc(tag),
            rows.join("")
        ));
    }
    Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>AXIOM API</title>\
<style>body{{font:14px system-ui,sans-serif;margin:2rem auto;max-width:1100px;padding:0 1rem;color:#222;background:#fff}}h2{{margin-top:2rem;text-transform:capitalize}}table{{border-collapse:collapse;width:100%}}td{{padding:4px 8px;border-bottom:1px solid #eee;vertical-align:top}}td.m{{font-weight:600;width:70px}}.get{{color:#1b7f3b}}.post{{color:#1a5fb4}}.put,.patch{{color:#9a6700}}.delete{{color:#c01c28}}code{{word-break:break-all}}</style></head>\
<body><h1>AXIOM API {v}</h1><p>Machine-readable: <a href=\"/api/public/utils/openapi/\">/api/public/utils/openapi/</a>. Authenticate with the session cookie or <code>Authorization: Bearer &lt;API token&gt;</code>.</p>{body}</body></html>",
        v = env!("CARGO_PKG_VERSION")
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn describes_the_routes() {
        let s = super::spec();
        let paths = s["paths"].as_object().unwrap();
        assert!(paths.len() >= 200, "{}", paths.len());
        assert!(paths["/api/v1/utils/cwes/"]["get"].is_object());
        assert!(paths["/api/v1/pentestprojects/import/"]["post"].is_object());
        assert!(paths["/api/v1/pentestprojects/{id}/findings/{finding_id}/"]["patch"].is_object());
        let op = &paths["/api/v1/pentestusers/{uid}/apitokens/{id}/"]["delete"];
        assert_eq!(op["parameters"][1]["name"], "id");
        assert!(op["security"].is_array());
        assert!(
            paths["/api/public/utils/settings/"]["get"]
                .get("security")
                .is_none()
        );
        assert!(!paths.contains_key("/api/v1/utils/license/"));
        assert!(paths["/api/v1/pentestprojects/{id}/generate/"]["post"].is_object());
        assert!(paths["/api/v1/projecttypes/{id}/preview/"]["post"].is_object());
        assert!(paths["/api/v1/utils/chat/{id}/stream/"]["get"].is_object());
    }
}
