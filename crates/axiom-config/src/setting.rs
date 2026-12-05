//! One dynamic setting: a field definition plus flags.

use axiom_fields::Field;
use serde_json::{Map, Value, json};

/// A dynamic setting.
///
/// The field gives id, type, label, help text, default and type rules (S04). The flags say
/// where the value may come from and who sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct Setting {
    pub field: Field,
    /// Group heading in the settings page (`ai_agent` is shown as "ai agent").
    pub group: String,
    /// Only the environment can set it; the settings page shows it read-only.
    pub env_only: bool,
    /// The value is never returned by the API (a placeholder is shown when it is set).
    pub secret: bool,
    /// Not listed in the settings page, the API or the documentation.
    pub internal: bool,
    /// Id of the plugin that added the setting (`None` for core settings).
    pub plugin: Option<String>,
}

/// `extra_info` keys that carry the flags when a setting is described as a plain field (plugin
/// manifests).
pub const FLAG_KEYS: [&str; 5] = ["group", "env_only", "secret", "internal", "plugin"];

impl Setting {
    pub fn new(field: Field, group: &str) -> Self {
        Setting {
            field,
            group: group.to_string(),
            env_only: false,
            secret: false,
            internal: false,
            plugin: None,
        }
    }

    /// Marks the setting as settable only through the environment.
    pub fn env_only(mut self) -> Self {
        self.env_only = true;
        self
    }

    /// Marks the value as secret.
    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }

    /// Hides the setting from the API and documentation.
    pub fn internal(mut self) -> Self {
        self.internal = true;
        self
    }

    pub fn id(&self) -> &str {
        &self.field.id
    }

    /// Reads a setting from a plain field; flags come from `extra_info` (`group`, `env_only`,
    /// `secret`, `internal`, `plugin`) and `default_group` is used when it has no group.
    pub fn from_field(field: Field, default_group: &str) -> Self {
        let flag = |k: &str| field.extra_info_value(k).and_then(Value::as_bool) == Some(true);
        let text = |k: &str| {
            field
                .extra_info_value(k)
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        Setting {
            group: text("group").unwrap_or_else(|| default_group.to_string()),
            env_only: flag("env_only"),
            secret: flag("secret"),
            internal: flag("internal"),
            plugin: text("plugin"),
            field,
        }
    }

    /// The setting as a plain field with the flags in `extra_info` (inverse of
    /// [`Setting::from_field`]).
    pub fn to_field(&self) -> Field {
        let mut f = self.field.clone();
        f.set_extra_info("group", json!(self.group));
        for (k, on) in [
            ("env_only", self.env_only),
            ("secret", self.secret),
            ("internal", self.internal),
        ] {
            if on {
                f.set_extra_info(k, json!(true));
            }
        }
        if let Some(p) = &self.plugin {
            f.set_extra_info("plugin", json!(p));
        }
        f
    }

    /// The default value (`null` when there is none).
    pub fn default_value(&self) -> Value {
        self.field.default.clone().unwrap_or(Value::Null)
    }

    /// The definition entry the settings page uses: the field JSON plus `group`,
    /// `set_in_env` (a value comes from the environment), `read_only` (set in the environment
    /// or settable only there), `env_only`, `secret` and `plugin`.
    pub(crate) fn definition_entry(&self, set_in_env: bool) -> Value {
        let mut v = self.field.to_json();
        if let Value::Object(m) = &mut v {
            let extra: Map<String, Value> = [
                ("group", json!(self.group)),
                ("set_in_env", json!(set_in_env)),
                ("read_only", json!(set_in_env || self.env_only)),
                ("env_only", json!(self.env_only)),
                ("secret", json!(self.secret)),
                ("plugin", json!(self.plugin)),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
            m.extend(extra);
        }
        v
    }
}
