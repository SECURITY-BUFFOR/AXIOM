//! `plugin.toml`: what a plugin is and which parts it brings.

use axiom_fields::Field;
use base64::Engine;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BackendKind {
    /// Frontend only (static files).
    #[default]
    None,
    /// WebAssembly module run in a sandbox inside AXIOM.
    Wasm,
    /// Separate HTTP service; requests are proxied, events delivered as signed webhooks.
    Sidecar,
    /// Compiled into AXIOM.
    Builtin,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Backend {
    #[serde(default)]
    pub kind: BackendKind,
    /// WASM module path, relative to the plugin directory.
    pub module: Option<String>,
    /// Sidecar base URL.
    pub url: Option<String>,
    /// The key that AXIOM signs its requests to the sidecar with. Without it, AXIOM derives one
    /// (`axiom plugin secret <name>` prints either).
    #[serde(skip_serializing)]
    pub secret: Option<String>,
    /// Fingerprint of the sidecar's key, as curl writes it (`sha256//…`), for a certificate that no
    /// known authority signed.
    pub pin: Option<String>,
    /// Hosts a WASM plugin may reach over HTTP.
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
    /// Per-call time limit (WASM) or request timeout (sidecar).
    pub timeout_ms: Option<u64>,
    /// WASM memory limit in 64 KiB pages.
    pub memory_max_pages: Option<u32>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Frontend {
    /// ES module entry, relative to the static directory (`plugin.js`).
    pub entry: Option<String>,
    /// Static directory relative to the plugin directory (default `static`).
    #[serde(rename = "static")]
    pub static_dir: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Hooks {
    /// Event types to receive; `project.*` matches a prefix, `*` everything.
    #[serde(default)]
    pub events: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Manifest {
    pub id: Uuid,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    pub min_axiom_version: Option<String>,
    #[serde(default)]
    pub backend: Backend,
    #[serde(default)]
    pub frontend: Frontend,
    /// Settings fields (same definition format as core settings).
    #[serde(default)]
    pub configuration: Vec<Field>,
    #[serde(default)]
    pub hooks: Hooks,
}

#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    #[error("invalid plugin.toml: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("invalid plugin name {0:?}: use lowercase letters, digits and underscores")]
    Name(String),
    #[error("plugin requires AXIOM {0} or newer")]
    Version(String),
    #[error("{0}")]
    Invalid(String),
}

const SECRET_MIN: usize = 32;

fn is_pin(text: &str) -> bool {
    let hash = text.strip_prefix("sha256//");
    hash.and_then(|h| base64::engine::general_purpose::STANDARD.decode(h).ok())
        .is_some_and(|h| h.len() == 32)
}

fn version_tuple(v: &str) -> Vec<u64> {
    v.split(['.', '-']).filter_map(|p| p.parse().ok()).collect()
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        let m: Manifest = toml::from_str(text)?;
        m.validate()?;
        Ok(m)
    }

    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.name.is_empty()
            || !self
                .name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            return Err(ManifestError::Name(self.name.clone()));
        }
        if let Some(min) = &self.min_axiom_version
            && version_tuple(env!("CARGO_PKG_VERSION")) < version_tuple(min)
        {
            return Err(ManifestError::Version(min.clone()));
        }
        match self.backend.kind {
            BackendKind::Wasm if self.backend.module.is_none() => {
                return Err(ManifestError::Invalid(
                    "backend.module is required for wasm plugins".into(),
                ));
            }
            BackendKind::Sidecar if self.backend.url.is_none() => {
                return Err(ManifestError::Invalid(
                    "backend.url is required for sidecar plugins".into(),
                ));
            }
            _ => {}
        }
        if self
            .backend
            .secret
            .as_ref()
            .is_some_and(|s| s.len() < SECRET_MIN)
        {
            return Err(ManifestError::Invalid(format!(
                "backend.secret needs at least {SECRET_MIN} characters"
            )));
        }
        if self.backend.pin.as_deref().is_some_and(|p| !is_pin(p)) {
            return Err(ManifestError::Invalid(
                "backend.pin must be sha256// and the SHA-256 of the key in Base64".into(),
            ));
        }
        Ok(())
    }

    /// Whether the plugin subscribed to an event type.
    pub fn wants(&self, event: &str) -> bool {
        self.hooks.events.iter().any(|p| {
            p == "*"
                || p == event
                || p.strip_suffix('*')
                    .is_some_and(|pre| event.starts_with(pre))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_manifest() {
        let m = Manifest::parse(
            r#"
id = "db365aa0-ed36-4e90-93b6-a28effc4ed47"
name = "demoplugin"
version = "1.0.0"
[backend]
kind = "wasm"
module = "backend/plugin.wasm"
allowed_hosts = ["api.example.com"]
[frontend]
entry = "plugin.js"
[[configuration]]
id = "PLUGIN_DEMOPLUGIN_SETTING"
type = "string"
default = "x"
[hooks]
events = ["project.*", "finding.updated"]
"#,
        )
        .unwrap();
        assert_eq!(m.backend.kind, BackendKind::Wasm);
        assert_eq!(m.configuration[0].id, "PLUGIN_DEMOPLUGIN_SETTING");
        assert!(
            m.wants("project.created") && m.wants("finding.updated") && !m.wants("finding.created")
        );
        assert!(Manifest::parse("id = \"db365aa0-ed36-4e90-93b6-a28effc4ed47\"\nname = \"Bad Name\"\nversion = \"1\"").is_err());
        assert!(Manifest::parse("id = \"db365aa0-ed36-4e90-93b6-a28effc4ed47\"\nname = \"x\"\nversion = \"1\"\nmin_axiom_version = \"99.0\"").is_err());
    }

    #[test]
    fn a_sidecar_can_bring_its_key_and_its_pin() {
        let with = |lines: &str| {
            Manifest::parse(&format!(
                "id = \"db365aa0-ed36-4e90-93b6-a28effc4ed47\"\nname = \"x\"\nversion = \"1\"\n\
                 [backend]\nkind = \"sidecar\"\nurl = \"https://x.test\"\n{lines}"
            ))
        };
        let (key, pin) = ("k".repeat(32), format!("sha256//{}=", "A".repeat(43)));
        let m = with(&format!("secret = \"{key}\"\npin = \"{pin}\"")).unwrap();
        assert_eq!(m.backend.secret.as_deref(), Some(&*key));
        assert_eq!(m.backend.pin.as_deref(), Some(&*pin));
        // Nobody reads the key out of what AXIOM shows of a plugin.
        assert!(!serde_json::to_string(&m).unwrap().contains(&key));
        for wrong in [
            format!("secret = \"{}\"", "k".repeat(31)),
            "secret = \"\"".into(),
            "pin = \"\"".into(),
            format!("pin = \"{}=\"", "A".repeat(43)),
            "pin = \"sha256//AAAA\"".into(),
        ] {
            assert!(with(&wrong).is_err(), "{wrong}");
        }
    }
}
