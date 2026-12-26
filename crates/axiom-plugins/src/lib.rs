//! Plugin system.
//!
//! Plugins come in four kinds sharing one manifest (`plugin.toml`) and one frontend contract:
//! static (browser only), WebAssembly (sandboxed inside AXIOM), sidecar (separate HTTP service)
//! and builtin (compiled into AXIOM). See <https://axiom.securitybuffor.com/docs/plugins/writing/>.

pub mod builtin;
pub mod kv;
pub mod manifest;
pub mod registry;
pub mod routes;
pub mod scaffold;
pub mod sidecar;
pub mod wasm;

pub use manifest::Manifest;
pub use registry::{BuiltinPlugin, PluginRegistry};

use std::sync::Arc;

use axiom_core::AppContext;

/// Load plugins and build the complete application router (core + plugins). Starts event
/// delivery to plugins.
pub fn app(ctx: &AppContext) -> (axum::Router, Arc<PluginRegistry>) {
    let registry = PluginRegistry::load(ctx, builtin::all());
    let router = axiom_http::build_router_with(ctx.clone(), routes::router(registry.clone()));
    let _ = registry.app_router.set(router.clone());
    registry.spawn_event_dispatcher(ctx);
    (router, registry)
}
