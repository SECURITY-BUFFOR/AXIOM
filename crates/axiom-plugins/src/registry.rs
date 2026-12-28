//! Discovering, enabling and running plugins.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, OnceLock};

use axiom_config::Source;
use axiom_core::AppContext;
use axiom_core::events::Event;
use axum::Router;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::manifest::{BackendKind, Manifest};
use crate::sidecar::SidecarPlugin;
use crate::wasm::WasmPlugin;

pub type BoxFuture = Pin<Box<dyn Future<Output = ()> + Send>>;

/// A plugin compiled into AXIOM.
pub trait BuiltinPlugin: Send + Sync + 'static {
    fn manifest(&self) -> Manifest;
    /// Former names, still accepted in `ENABLED_PLUGINS` for one release (with a warning).
    fn aliases(&self) -> &'static [&'static str] {
        &[]
    }
    /// Routes mounted under `/api/plugins/<id>/api`.
    fn router(&self) -> Router<AppContext> {
        Router::new()
    }
    /// Called for subscribed events (`manifest().hooks.events`).
    fn on_event(&self, _ctx: AppContext, _event: Event) -> BoxFuture {
        Box::pin(async {})
    }
    /// Frontend files served under `/static/plugins/<id>/`.
    fn static_files(&self) -> &'static [(&'static str, &'static [u8])] {
        &[]
    }
    /// Public values for the frontend (`frontend_settings` in the public settings).
    fn frontend_settings(&self) -> Value {
        json!({})
    }
}

pub enum PluginBackend {
    None,
    Wasm(Arc<WasmPlugin>),
    Sidecar(Arc<SidecarPlugin>),
    Builtin(Arc<dyn BuiltinPlugin>),
}

pub struct LoadedPlugin {
    pub manifest: Manifest,
    /// Directory of an external plugin.
    pub dir: Option<PathBuf>,
    pub enabled: bool,
    pub backend: PluginBackend,
    /// Why a plugin that should be enabled is not running.
    pub error: Option<String>,
    /// Problems that do not stop the plugin (deprecated names and settings).
    pub warnings: Vec<String>,
}

impl LoadedPlugin {
    pub fn static_dir(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| {
            d.join(
                self.manifest
                    .frontend
                    .static_dir
                    .as_deref()
                    .unwrap_or("static"),
            )
        })
    }

    pub fn kind(&self) -> &'static str {
        match self.backend {
            PluginBackend::None => "static",
            PluginBackend::Wasm(_) => "wasm",
            PluginBackend::Sidecar(_) => "sidecar",
            PluginBackend::Builtin(_) => "builtin",
        }
    }

    /// Entry in the public settings (`plugins`), the contract of the frontend loader.
    pub fn public_json(&self) -> Value {
        json!({
            "id": self.manifest.id,
            "name": self.manifest.name,
            "frontend_entry": self.manifest.frontend.entry.as_ref().map(|e| format!("/static/plugins/{}/{}", self.manifest.id, e.trim_start_matches('/'))),
            "frontend_settings": match &self.backend {
                PluginBackend::Builtin(b) if self.enabled => b.frontend_settings(),
                _ => json!({}),
            },
        })
    }
}

pub struct PluginRegistry {
    pub plugins: Vec<LoadedPlugin>,
    /// The full application router, for in-process API calls of WASM plugins.
    pub app_router: Arc<OnceLock<Router>>,
}

fn discover_dir(dir: &Path, out: &mut Vec<(Manifest, PathBuf)>) {
    let candidates: Vec<PathBuf> = if dir.join("plugin.toml").exists() {
        vec![dir.to_path_buf()]
    } else {
        std::fs::read_dir(dir)
            .map(|r| {
                r.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.join("plugin.toml").exists())
                    .collect()
            })
            .unwrap_or_default()
    };
    for p in candidates {
        match std::fs::read_to_string(p.join("plugin.toml"))
            .map_err(|e| e.to_string())
            .and_then(|t| Manifest::parse(&t).map_err(|e| e.to_string()))
        {
            Ok(m) => out.push((m, p)),
            Err(e) => tracing::error!("plugin {}: {e}", p.display()),
        }
    }
}

/// The plugins in all of these folders. One that is in several, as the image of AXIOM has a copy of
/// those in the repository, counts in the first.
fn discover(dirs: &[PathBuf]) -> Vec<(Manifest, PathBuf)> {
    let mut found: Vec<(Manifest, PathBuf)> = Vec::new();
    for dir in dirs {
        let mut here = Vec::new();
        discover_dir(dir, &mut here);
        here.retain(|(m, _)| !found.iter().any(|(f, _)| f.id == m.id && f.name == m.name));
        found.append(&mut here);
    }
    found
}

impl PluginRegistry {
    /// Discover builtins and plugins in `PLUGIN_DIRS`; start the enabled ones.
    pub fn load(ctx: &AppContext, builtins: Vec<Arc<dyn BuiltinPlugin>>) -> Arc<Self> {
        let enabled_names: Vec<String> = ctx
            .config
            .get_str_list("ENABLED_PLUGINS")
            .into_iter()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let is_enabled = |m: &Manifest| {
            enabled_names
                .iter()
                .any(|n| *n == m.name || *n == m.id.to_string() || n == "*")
        };
        let app_router: Arc<OnceLock<Router>> = Arc::new(OnceLock::new());
        let mut plugins: Vec<LoadedPlugin> = Vec::new();

        for b in builtins {
            let manifest = b.manifest();
            let mut warnings = Vec::new();
            let mut enabled = is_enabled(&manifest);
            for alias in b.aliases() {
                if enabled_names.iter().any(|n| n == alias) {
                    enabled = true;
                    let w = format!(
                        "ENABLED_PLUGINS: \"{alias}\" is the former name of the builtin plugin \"{}\"; \
                         write \"{}\" instead (the old name is accepted for this release only)",
                        manifest.name, manifest.name
                    );
                    tracing::warn!("{w}");
                    warnings.push(w);
                }
            }
            plugins.push(LoadedPlugin {
                enabled,
                manifest,
                dir: None,
                backend: PluginBackend::Builtin(b),
                error: None,
                warnings,
            });
        }
        for (manifest, dir) in discover(&ctx.settings.plugin_dirs) {
            let taken = plugins.iter().any(|p| {
                p.manifest.id == manifest.id
                    || p.manifest.name == manifest.name
                    || matches!(&p.backend, PluginBackend::Builtin(b) if b.aliases().contains(&manifest.name.as_str()))
            });
            if taken {
                tracing::error!(
                    "plugin {} ({}) is defined twice; ignoring {}",
                    manifest.name,
                    manifest.id,
                    dir.display()
                );
                continue;
            }
            let enabled = is_enabled(&manifest);
            let mut error = None;
            let backend = if !enabled {
                PluginBackend::None
            } else {
                match manifest.backend.kind {
                    BackendKind::Wasm => {
                        match WasmPlugin::load(ctx, &manifest, &dir, app_router.clone()) {
                            Ok(w) => PluginBackend::Wasm(Arc::new(w)),
                            Err(e) => {
                                tracing::error!("plugin {}: {e}", manifest.name);
                                error = Some(e.to_string());
                                PluginBackend::None
                            }
                        }
                    }
                    BackendKind::Sidecar => match SidecarPlugin::new(&manifest) {
                        Ok(s) => PluginBackend::Sidecar(Arc::new(s)),
                        Err(e) => {
                            tracing::error!("plugin {}: {e}", manifest.name);
                            error = Some(e.to_string());
                            PluginBackend::None
                        }
                    },
                    BackendKind::Builtin => {
                        error = Some(
                            "no builtin plugin with this id is compiled into this AXIOM build"
                                .into(),
                        );
                        PluginBackend::None
                    }
                    BackendKind::None => PluginBackend::None,
                }
            };
            plugins.push(LoadedPlugin {
                enabled: enabled && error.is_none(),
                manifest,
                dir: Some(dir),
                backend,
                error,
                warnings: Vec::new(),
            });
        }

        // Settings of enabled plugins appear under "plugins" in the settings page.
        for p in plugins
            .iter_mut()
            .filter(|p| p.enabled && !p.manifest.configuration.is_empty())
        {
            let fields = p.manifest.configuration.clone();
            if let Err(e) = ctx.config.register_plugin_settings(
                &p.manifest.id.to_string(),
                &p.manifest.name,
                fields,
            ) {
                let w = format!("invalid configuration: {e}");
                tracing::error!("plugin {}: {w}", p.manifest.name);
                p.warnings.push(w);
            }
            let deprecated = deprecated_settings(ctx, &p.manifest);
            p.warnings.extend(deprecated);
        }
        if let Ok(mut list) = ctx.plugins.write() {
            *list = plugins
                .iter()
                .filter(|p| p.enabled)
                .map(LoadedPlugin::public_json)
                .collect();
        }
        let enabled: Vec<&str> = plugins
            .iter()
            .filter(|p| p.enabled)
            .map(|p| p.manifest.name.as_str())
            .collect();
        tracing::info!(
            "plugins enabled: {}",
            if enabled.is_empty() {
                "none".into()
            } else {
                enabled.join(", ")
            }
        );
        let registry = Self {
            plugins,
            app_router,
        };
        for name in registry.unknown(&enabled_names) {
            let dirs = &ctx.settings.plugin_dirs;
            let dirs: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
            tracing::error!(
                "ENABLED_PLUGINS names \"{name}\", but AXIOM brings no such plugin and can read none in {}",
                if dirs.is_empty() {
                    "PLUGIN_DIRS".into()
                } else {
                    dirs.join(", ")
                }
            );
        }
        Arc::new(registry)
    }

    /// Those of these names in `ENABLED_PLUGINS` that no plugin has.
    fn unknown<'a>(&self, names: &'a [String]) -> Vec<&'a str> {
        let names = names.iter().map(String::as_str);
        names
            .filter(|n| *n != "*" && self.get(n).is_none())
            .collect()
    }

    /// A plugin by id, name or (builtins) former name.
    pub fn get(&self, id_or_name: &str) -> Option<&LoadedPlugin> {
        let wanted = id_or_name.trim().to_lowercase();
        self.plugins.iter().find(|p| {
            p.manifest.id.to_string() == wanted
                || p.manifest.name == wanted
                || matches!(&p.backend, PluginBackend::Builtin(b) if b.aliases().contains(&wanted.as_str()))
        })
    }

    pub fn enabled(&self, id: Uuid) -> Option<&LoadedPlugin> {
        self.plugins
            .iter()
            .find(|p| p.enabled && p.manifest.id == id)
    }

    /// Admin listing (`/api/v1/utils/plugins/`).
    pub fn list_json(&self) -> Vec<Value> {
        self.plugins
            .iter()
            .map(|p| {
                json!({
                    "id": p.manifest.id, "name": p.manifest.name, "version": p.manifest.version,
                    "description": p.manifest.description, "kind": if p.enabled { p.kind() } else { match p.manifest.backend.kind {
                        BackendKind::None => "static", BackendKind::Wasm => "wasm", BackendKind::Sidecar => "sidecar", BackendKind::Builtin => "builtin" } },
                    "enabled": p.enabled, "error": p.error, "warnings": p.warnings,
                    "aliases": match &p.backend { PluginBackend::Builtin(b) => b.aliases().to_vec(), _ => vec![] },
                    "events": p.manifest.hooks.events,
                    "frontend_entry": p.public_json()["frontend_entry"],
                })
            })
            .collect()
    }

    /// Deliver domain events to subscribed plugins.
    pub fn spawn_event_dispatcher(self: &Arc<Self>, ctx: &AppContext) {
        let mut rx = ctx.events.subscribe();
        let registry = self.clone();
        let ctx = ctx.clone();
        tokio::spawn(async move {
            loop {
                let event = match rx.recv().await {
                    Ok(e) => e,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!("plugin dispatcher lagged, {n} events dropped");
                        continue;
                    }
                    Err(_) => return,
                };
                for p in registry
                    .plugins
                    .iter()
                    .filter(|p| p.enabled && p.manifest.wants(&event.kind))
                {
                    let ctx = ctx.clone();
                    let event = event.clone();
                    match &p.backend {
                        PluginBackend::Builtin(b) => {
                            tokio::spawn(b.on_event(ctx, event));
                        }
                        PluginBackend::Wasm(w) if w.has_on_event => {
                            let w = w.clone();
                            let name = p.manifest.name.clone();
                            tokio::task::spawn_blocking(move || {
                                let value = serde_json::to_value(&event).unwrap_or(Value::Null);
                                if let Err(e) = w.call("on_event", &value, None) {
                                    tracing::warn!(plugin = %name, "on_event failed: {e}");
                                }
                            });
                        }
                        PluginBackend::Sidecar(s) => {
                            let s = s.clone();
                            tokio::spawn(async move {
                                let value = serde_json::to_value(&event).unwrap_or(Value::Null);
                                s.send_event(&ctx, &value).await;
                            });
                        }
                        _ => {}
                    }
                }
            }
        });
    }
}

/// Extra-info key of a setting kept for a former plugin name: the id of the setting that
/// replaces it. Such settings are internal (not on the settings page) and only read when the
/// new setting is not set.
pub const REPLACED_BY: &str = "replaced_by";

/// Warnings for former settings of `manifest` that still carry a value.
fn deprecated_settings(ctx: &AppContext, manifest: &Manifest) -> Vec<String> {
    let mut out = Vec::new();
    for f in &manifest.configuration {
        let Some(new) = f.extra_info_value(REPLACED_BY).and_then(Value::as_str) else {
            continue;
        };
        if ctx
            .config
            .get_with_source(&f.id)
            .is_some_and(|(_, s)| s != Source::Default)
        {
            let w = format!(
                "setting {} is deprecated: use {new} (the old setting is read only while {new} is not set)",
                f.id
            );
            tracing::warn!("plugin {}: {w}", manifest.name);
            out.push(w);
        }
    }
    out
}

/// Value of a plugin setting, falling back to the former setting `legacy` while the current
/// one is not set (environment or database).
pub fn setting_with_legacy(ctx: &AppContext, id: &str, legacy: &str) -> Value {
    let current = ctx.config.get_with_source(id);
    if let Some((v, s)) = &current
        && *s != Source::Default
    {
        return v.clone();
    }
    match ctx.config.get_with_source(legacy) {
        Some((v, s)) if s != Source::Default => v,
        _ => current.map(|(v, _)| v).unwrap_or(Value::Null),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_without_a_plugin_are_found() {
        let plugins = crate::builtin::all()
            .into_iter()
            .map(|b| LoadedPlugin {
                manifest: b.manifest(),
                dir: None,
                enabled: true,
                backend: PluginBackend::Builtin(b),
                error: None,
                warnings: Vec::new(),
            })
            .collect();
        let registry = PluginRegistry {
            plugins,
            app_router: Arc::default(),
        };
        let id = registry.plugins[0].manifest.id.to_string();
        // By name, by id and by a former name, then every plugin.
        let known = ["scanimport", &id, "markdownexport", "*"].map(String::from);
        assert!(registry.unknown(&known).is_empty());
        let names = ["scanimport", "siphon", "mdexprot"].map(String::from);
        assert_eq!(registry.unknown(&names), ["siphon", "mdexprot"]);
    }

    #[test]
    fn the_first_folder_wins() {
        let root = std::env::temp_dir().join(format!("axiom-dirs-{}", Uuid::new_v4()));
        let plugin = |place: &str, id: u8, name: &str| {
            let dir = root.join(place);
            std::fs::create_dir_all(&dir).unwrap();
            let id = Uuid::from_bytes([id; 16]);
            let text = format!("id = \"{id}\"\nname = \"{name}\"\nversion = \"1\"\n");
            std::fs::write(dir.join("plugin.toml"), text).unwrap();
        };
        plugin("own/demo", 1, "demo");
        plugin("own/siphon", 2, "siphon");
        plugin("image/demo", 1, "demo");
        plugin("image/other", 3, "other");
        // Not the same plugin: whoever reads the log has to know.
        plugin("image/taken", 4, "siphon");
        let found = discover(&["own", "image", "missing"].map(|d| root.join(d)));
        std::fs::remove_dir_all(&root).unwrap();
        let mut found: Vec<String> = found
            .iter()
            .map(|(_, dir)| dir.strip_prefix(&root).unwrap().display().to_string())
            .collect();
        found.sort();
        assert_eq!(
            found,
            ["image/other", "image/taken", "own/demo", "own/siphon"]
        );
    }
}
