//! `axiom plugin new <name>`: a minimal WebAssembly plugin to start from.

use std::path::{Path, PathBuf};

use uuid::Uuid;

pub fn new_plugin(parent: &Path, name: &str) -> anyhow::Result<PathBuf> {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        || name.starts_with(|c: char| c.is_ascii_digit())
    {
        anyhow::bail!(
            "plugin names use lowercase letters, digits and underscores, starting with a letter"
        );
    }
    let dir = parent.join(name);
    if dir.exists() {
        anyhow::bail!("{} already exists", dir.display());
    }
    let id = Uuid::new_v4();
    let setting = format!("PLUGIN_{}_GREETING", name.to_uppercase());
    let files: Vec<(&str, String)> = vec![
        (
            "plugin.toml",
            format!(
                r#"id = "{id}"
name = "{name}"
version = "0.1.0"
description = ""
min_axiom_version = "0.1"

[backend]
kind = "wasm"
module = "backend/plugin.wasm"

[frontend]
entry = "plugin.js"

[[configuration]]
id = "{setting}"
type = "string"
label = "Greeting"
default = "Hello"

[hooks]
events = []
"#
            ),
        ),
        (
            "build.sh",
            format!("#!/bin/sh\nset -e\ncd \"$(dirname \"$0\")/backend\"\ncargo build --release --target wasm32-unknown-unknown\ncp target/wasm32-unknown-unknown/release/{name}.wasm plugin.wasm\n"),
        ),
        (
            "backend/Cargo.toml",
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\npublish = false\n\n[workspace]\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\nextism-pdk = \"1\"\nserde_json = \"1\"\n\n[profile.release]\nopt-level = \"s\"\nlto = true\nstrip = true\n"
            ),
        ),
        (
            "backend/src/lib.rs",
            format!(
                r#"use extism_pdk::*;
use serde_json::{{json, Value}};

#[host_fn]
extern "ExtismHost" {{
    fn axiom_config_get(key: String) -> String;
}}

/// Requests to /api/plugins/{id}/api/<path>.
#[plugin_fn]
pub fn handle_http(input: String) -> FnResult<String> {{
    let req: Value = serde_json::from_str(&input)?;
    let greeting: Value = serde_json::from_str(&unsafe {{ axiom_config_get("{setting}".into())? }})?;
    let user = req["user"]["username"].as_str().unwrap_or("stranger");
    let body = match req["path"].as_str() {{
        Some("/hello") => json!({{"message": format!("{{}}, {{user}}!", greeting.as_str().unwrap_or("Hello"))}}),
        _ => return Ok(json!({{"status": 404, "body": {{"detail": "Not found."}}}}).to_string()),
    }};
    Ok(json!({{"status": 200, "headers": {{"content-type": "application/json"}}, "body": body}}).to_string())
}}
"#
            ),
        ),
        (
            "static/plugin.js",
            format!(
                "export default function (options) {{\n  const {{ addRoute, iframeComponent }} = options.pluginHelpers;\n  addRoute({{ scope: 'main', route: {{ path: '{name}', component: () => iframeComponent({{ src: 'index.html' }}) }}, menu: {{ title: '{name}' }} }});\n}}\n"
            ),
        ),
        (
            "static/index.html",
            "<!doctype html>\n<html lang=\"en\">\n<head><meta charset=\"utf-8\" /><title>Plugin</title></head>\n<body>\n  <h1 id=\"message\">…</h1>\n  <script type=\"module\" src=\"index.js\"></script>\n</body>\n</html>\n".into(),
        ),
        (
            "static/index.js",
            "const pluginId = location.pathname.split('/')[3];\nconst res = await fetch(`/api/plugins/${pluginId}/api/hello`, { credentials: 'same-origin' });\ndocument.getElementById('message').textContent = (await res.json()).message;\n".into(),
        ),
    ];
    for (path, content) in files {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().expect("has parent"))?;
        std::fs::write(&p, content)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("build.sh"), std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(dir)
}
