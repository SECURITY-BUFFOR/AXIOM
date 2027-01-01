//! The dynamic configuration: typed settings resolved from the environment, then values
//! stored in the database, then defaults.

use std::collections::HashMap;
use std::fmt;
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

use axiom_fields::{Field, FieldType, ValueChecker, validate_field_list};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::core_settings::core_settings;
use crate::setting::Setting;
use crate::settings::parse_bool;

/// Shown instead of the value of a secret setting; sending it back leaves the value unchanged.
pub const SECRET_PLACEHOLDER: &str = "********";

/// Where the current value of a setting comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Environment,
    Database,
    Default,
}

/// A rejected change or registration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigError {
    UnknownSetting(String),
    /// The value comes from the environment, so it cannot be changed here.
    SetInEnvironment(String),
    /// The setting can only be set in the environment.
    EnvironmentOnly(String),
    /// The value does not fit the setting's definition.
    InvalidValue {
        id: String,
        message: String,
    },
    /// A plugin's settings are not valid field definitions or clash with existing ids.
    InvalidDefinition(String),
}

impl ConfigError {
    /// The setting the error is about (empty for definition errors).
    pub fn setting_id(&self) -> &str {
        match self {
            ConfigError::UnknownSetting(id)
            | ConfigError::SetInEnvironment(id)
            | ConfigError::EnvironmentOnly(id)
            | ConfigError::InvalidValue { id, .. } => id,
            ConfigError::InvalidDefinition(_) => "",
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::UnknownSetting(id) => write!(f, "{id}: there is no such setting"),
            ConfigError::SetInEnvironment(id) => write!(
                f,
                "{id}: the value is set in the environment; change it there"
            ),
            ConfigError::EnvironmentOnly(id) => {
                write!(f, "{id}: this setting can only be set in the environment")
            }
            ConfigError::InvalidValue { id, message } => write!(f, "{id}: {message}"),
            ConfigError::InvalidDefinition(m) => write!(f, "invalid setting definition: {m}"),
        }
    }
}

impl std::error::Error for ConfigError {}

/// Several rejected changes (one per setting at most).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateErrors(pub Vec<ConfigError>);

impl UpdateErrors {
    /// `{"<setting id>": ["message"]}`, the field error shape of the API.
    pub fn to_field_errors(&self) -> Value {
        let mut m = Map::new();
        for e in &self.0 {
            let msg = match e {
                ConfigError::UnknownSetting(_) => "There is no such setting.".to_string(),
                ConfigError::SetInEnvironment(_) => {
                    "The value is set in the environment and cannot be changed here.".to_string()
                }
                ConfigError::EnvironmentOnly(_) => {
                    "This setting can only be set in the environment.".to_string()
                }
                ConfigError::InvalidValue { message, .. } => message.clone(),
                ConfigError::InvalidDefinition(m) => m.clone(),
            };
            let entry = m
                .entry(e.setting_id().to_string())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Value::Array(a) = entry {
                a.push(Value::String(msg));
            }
        }
        Value::Object(m)
    }
}

impl fmt::Display for UpdateErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, e) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str("; ")?;
            }
            write!(f, "{e}")?;
        }
        Ok(())
    }
}

impl std::error::Error for UpdateErrors {}

/// One accepted change: store `Some(value)`, or remove the stored value with `None` (the
/// setting falls back to its default).
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub id: String,
    pub value: Option<Value>,
}

struct State {
    /// Registered settings in display order.
    settings: Vec<Setting>,
    index: HashMap<String, usize>,
    /// Raw environment (snapshot taken at construction).
    env_raw: HashMap<String, String>,
    /// Parsed environment values of registered settings.
    env: HashMap<String, Value>,
    /// Environment values that could not be used, by setting id.
    env_problems: HashMap<String, String>,
    /// Values stored in the database, also for ids that are not registered (yet).
    db: HashMap<String, Value>,
}

impl State {
    fn get(&self, id: &str) -> Option<&Setting> {
        self.index.get(id).map(|&i| &self.settings[i])
    }

    fn add(&mut self, setting: Setting) {
        let id = setting.id().to_string();
        self.env.remove(&id);
        self.env_problems.remove(&id);
        if let Some(raw) = self
            .env_raw
            .get(&id)
            .map(|r| r.trim())
            .filter(|r| !r.is_empty())
        {
            match parse_env_value(&setting.field, raw) {
                Ok(v) => {
                    self.env.insert(id.clone(), v);
                }
                Err(e) => {
                    self.env_problems.insert(id.clone(), e);
                }
            }
        }
        match self.index.get(&id) {
            Some(&i) => self.settings[i] = setting,
            None => {
                self.index.insert(id, self.settings.len());
                self.settings.push(setting);
            }
        }
    }

    fn remove_where(&mut self, pred: impl Fn(&Setting) -> bool) {
        self.settings.retain(|s| !pred(s));
        self.index = self
            .settings
            .iter()
            .enumerate()
            .map(|(i, s)| (s.id().to_string(), i))
            .collect();
        let ids: Vec<String> = self.env.keys().cloned().collect();
        for id in ids {
            if !self.index.contains_key(&id) {
                self.env.remove(&id);
            }
        }
        self.env_problems
            .retain(|id, _| self.index.contains_key(id));
    }

    /// The stored value if it still has the right shape for the setting.
    fn db_value(&self, s: &Setting) -> Option<&Value> {
        self.db.get(s.id()).filter(|v| !v.is_null()).filter(|v| {
            ValueChecker::lenient()
                .check_value(&s.field, v, s.id())
                .is_empty()
        })
    }

    fn resolve(&self, s: &Setting) -> (Value, Source) {
        if let Some(v) = self.env.get(s.id()) {
            return (v.clone(), Source::Environment);
        }
        if !s.env_only
            && let Some(v) = self.db_value(s)
        {
            return (v.clone(), Source::Database);
        }
        (s.default_value(), Source::Default)
    }
}

/// The dynamic configuration of one process. Cheap to read; values change through
/// [`Configuration::set_db_values`] (reload) and [`Configuration::apply`].
pub struct Configuration {
    state: RwLock<State>,
}

impl fmt::Debug for Configuration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Configuration")
            .field("settings", &self.read().settings.len())
            .finish()
    }
}

impl Default for Configuration {
    fn default() -> Self {
        Configuration::with_env(std::iter::empty::<(String, String)>())
    }
}

impl Configuration {
    /// Core settings, with environment values from the current process.
    pub fn from_env() -> Self {
        Configuration::with_env(std::env::vars())
    }

    /// Core settings, with the given environment instead of the process environment.
    pub fn with_env<K, V>(vars: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<String>,
        V: Into<String>,
    {
        let mut state = State {
            settings: Vec::new(),
            index: HashMap::new(),
            env_raw: vars
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
            env: HashMap::new(),
            env_problems: HashMap::new(),
            db: HashMap::new(),
        };
        for s in core_settings() {
            state.add(s);
        }
        Configuration {
            state: RwLock::new(state),
        }
    }

    fn read(&self) -> RwLockReadGuard<'_, State> {
        self.state.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> RwLockWriteGuard<'_, State> {
        self.state.write().unwrap_or_else(|e| e.into_inner())
    }

    /// Adds (or replaces) the settings of a plugin. Fields may carry flags in `extra_info`
    /// (see [`Setting::from_field`]); `group` is used when a field names none. Ids must be
    /// valid, unique, and not used by core settings or another plugin.
    pub fn register_plugin_settings(
        &self,
        plugin_id: &str,
        group: &str,
        fields: Vec<Field>,
    ) -> Result<(), ConfigError> {
        validate_field_list(&fields, plugin_id)
            .map_err(|e| ConfigError::InvalidDefinition(e.to_string()))?;
        let mut state = self.write();
        for f in &fields {
            if let Some(existing) = state.get(&f.id)
                && existing.plugin.as_deref() != Some(plugin_id)
            {
                return Err(ConfigError::InvalidDefinition(format!(
                    "{}: the id is already used by {}",
                    f.id,
                    existing
                        .plugin
                        .as_deref()
                        .map_or("a core setting".to_string(), |p| format!("plugin {p}"))
                )));
            }
        }
        state.remove_where(|s| s.plugin.as_deref() == Some(plugin_id));
        for f in fields {
            let mut s = Setting::from_field(f, group);
            s.plugin = Some(plugin_id.to_string());
            state.add(s);
        }
        Ok(())
    }

    /// Replaces all values loaded from the database (at startup, and when another process
    /// announces a change). Values of ids that are not registered are kept for later.
    pub fn set_db_values<K: Into<String>>(&self, values: impl IntoIterator<Item = (K, Value)>) {
        let mut state = self.write();
        state.db = values.into_iter().map(|(k, v)| (k.into(), v)).collect();
    }

    /// Applies accepted changes to the database layer of this process (after they are stored).
    pub fn apply(&self, changes: &[Change]) {
        let mut state = self.write();
        for c in changes {
            match &c.value {
                Some(v) => state.db.insert(c.id.clone(), v.clone()),
                None => state.db.remove(&c.id),
            };
        }
    }

    /// Checks a change request (`{"ID": value, …}`, `null` resets to the default) as sent by
    /// the settings page. Returns the changes to store, or every problem found. A secret sent
    /// back as [`SECRET_PLACEHOLDER`] is left unchanged.
    pub fn validate_update(
        &self,
        request: &Map<String, Value>,
    ) -> Result<Vec<Change>, UpdateErrors> {
        let state = self.read();
        let mut changes = Vec::new();
        let mut errors = Vec::new();
        for (id, value) in request {
            let Some(s) = state.get(id).filter(|s| !s.internal) else {
                errors.push(ConfigError::UnknownSetting(id.clone()));
                continue;
            };
            if s.secret && value.as_str() == Some(SECRET_PLACEHOLDER) {
                continue;
            }
            if s.env_only {
                errors.push(ConfigError::EnvironmentOnly(id.clone()));
                continue;
            }
            if state.env.contains_key(id) {
                errors.push(ConfigError::SetInEnvironment(id.clone()));
                continue;
            }
            if value.is_null() {
                changes.push(Change {
                    id: id.clone(),
                    value: None,
                });
                continue;
            }
            match check(&s.field, value) {
                Ok(()) => changes.push(Change {
                    id: id.clone(),
                    value: Some(value.clone()),
                }),
                Err(message) => errors.push(ConfigError::InvalidValue {
                    id: id.clone(),
                    message,
                }),
            }
        }
        if errors.is_empty() {
            Ok(changes)
        } else {
            Err(UpdateErrors(errors))
        }
    }

    /// [`Configuration::validate_update`] followed by [`Configuration::apply`]. The caller
    /// stores the returned changes and tells the other processes to reload.
    pub fn update(&self, request: &Map<String, Value>) -> Result<Vec<Change>, UpdateErrors> {
        let changes = self.validate_update(request)?;
        self.apply(&changes);
        Ok(changes)
    }

    /// The current value (`null` for unknown settings and unset values without default).
    pub fn get(&self, id: &str) -> Value {
        let state = self.read();
        state
            .get(id)
            .map(|s| state.resolve(s).0)
            .unwrap_or(Value::Null)
    }

    /// The current value and where it comes from.
    pub fn get_with_source(&self, id: &str) -> Option<(Value, Source)> {
        let state = self.read();
        state.get(id).map(|s| state.resolve(s))
    }

    /// Where the current value comes from (`None` for unknown settings).
    pub fn source(&self, id: &str) -> Option<Source> {
        self.get_with_source(id).map(|(_, s)| s)
    }

    /// True when the environment provides the value (the settings page shows it read-only).
    pub fn is_set_in_env(&self, id: &str) -> bool {
        self.read().env.contains_key(id)
    }

    /// A boolean setting (`false` when unset or not a boolean).
    pub fn get_bool(&self, id: &str) -> bool {
        self.get(id).as_bool().unwrap_or(false)
    }

    /// A text setting (`None` when unset).
    pub fn get_str(&self, id: &str) -> Option<String> {
        match self.get(id) {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    /// A number setting.
    pub fn get_f64(&self, id: &str) -> Option<f64> {
        self.get(id).as_f64()
    }

    /// A whole, non-negative number setting (fractions are cut off).
    pub fn get_u64(&self, id: &str) -> Option<u64> {
        let v = self.get(id);
        v.as_u64()
            .or_else(|| v.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64))
    }

    /// The text elements of a list setting (`[]` when unset).
    pub fn get_str_list(&self, id: &str) -> Vec<String> {
        match self.get(id) {
            Value::Array(a) => a
                .into_iter()
                .filter_map(|v| match v {
                    Value::String(s) => Some(s),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The value when nothing is set.
    pub fn default_value(&self, id: &str) -> Value {
        let state = self.read();
        state.get(id).map_or(Value::Null, |s| s.default_value())
    }

    /// A `json` setting as a JSON value: text is parsed, other values are returned as they
    /// are. `None` when unset, empty or not valid JSON.
    pub fn get_json(&self, id: &str) -> Option<Value> {
        match self.get(id) {
            Value::Null => None,
            Value::String(s) if s.trim().is_empty() => None,
            Value::String(s) => serde_json::from_str(&s).ok(),
            other => Some(other),
        }
    }

    /// The value converted to a Rust type (`json` text is parsed first).
    pub fn get_as<T: DeserializeOwned>(&self, id: &str) -> Option<T> {
        let state = self.read();
        let s = state.get(id)?;
        let (v, _) = state.resolve(s);
        let v = match (&s.field.field_type, v) {
            (FieldType::Json, Value::String(t)) => serde_json::from_str(&t).ok()?,
            (_, v) => v,
        };
        serde_json::from_value(v).ok()
    }

    /// A registered setting.
    pub fn setting(&self, id: &str) -> Option<Setting> {
        self.read().get(id).cloned()
    }

    /// All registered settings (including internal ones), in display order.
    pub fn settings(&self) -> Vec<Setting> {
        self.read().settings.clone()
    }

    /// The definition for the settings page: `{"core": [...], "plugins": [...]}` without
    /// internal settings (see `Setting` for the extra keys of each entry).
    pub fn definition_json(&self) -> Value {
        let state = self.read();
        let entry = |s: &Setting| s.definition_entry(state.env.contains_key(s.id()));
        let visible = || state.settings.iter().filter(|s| !s.internal);
        serde_json::json!({
            "core": visible().filter(|s| s.plugin.is_none()).map(entry).collect::<Vec<_>>(),
            "plugins": visible().filter(|s| s.plugin.is_some()).map(entry).collect::<Vec<_>>(),
        })
    }

    /// Current values for the settings page, without internal settings. Secrets that have a
    /// value are replaced by [`SECRET_PLACEHOLDER`].
    pub fn values_json(&self) -> Map<String, Value> {
        let state = self.read();
        state
            .settings
            .iter()
            .filter(|s| !s.internal)
            .map(|s| {
                let (v, _) = state.resolve(s);
                let shown = if s.secret && !is_blank(&v) {
                    Value::String(SECRET_PLACEHOLDER.into())
                } else {
                    v
                };
                (s.id().to_string(), shown)
            })
            .collect()
    }

    /// Values of the environment that cannot be used: those of a plugin, or of AXIOM itself.
    /// The defaults mostly allow things, so nobody must go on with them instead.
    pub fn env_problems(&self, plugin: Option<&str>) -> Vec<String> {
        let state = self.read();
        let of_plugin = state
            .settings
            .iter()
            .filter(|s| s.plugin.as_deref() == plugin);
        of_plugin
            .filter_map(|s| Some(format!("{}: {}", s.id(), state.env_problems.get(s.id())?)))
            .collect()
    }

    /// Values of the database that were ignored or are questionable, for warnings.
    pub fn problems(&self) -> Vec<String> {
        let state = self.read();
        let mut out = Vec::new();
        for s in &state.settings {
            if state.env.contains_key(s.id()) || s.env_only {
                continue;
            }
            if let Some(v) = state.db.get(s.id()).filter(|v| !v.is_null())
                && let Err(e) = check(&s.field, v)
            {
                out.push(format!(
                    "{}: stored value ignored or questionable: {e}",
                    s.id()
                ));
            }
        }
        out
    }
}

fn is_blank(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        _ => false,
    }
}

/// Strict validation of a setting value; the first problem as a message.
fn check(field: &Field, value: &Value) -> Result<(), String> {
    let issues = ValueChecker::strict().check_value(field, value, &field.id);
    match issues.into_iter().next() {
        None => Ok(()),
        Some(i) if i.path == field.id => Err(i.message),
        Some(i) => Err(i.to_string()),
    }
}

/// Parses an environment value by the setting's type and validates it.
///
/// * boolean: as [`parse_bool`];
/// * number: a decimal number;
/// * list and object: JSON; a list of text also accepts comma-separated values;
/// * json: the text itself (it must parse as JSON);
/// * every other type: the text itself.
pub fn parse_env_value(field: &Field, raw: &str) -> Result<Value, String> {
    let raw = raw.trim();
    let value = match field.field_type {
        FieldType::Boolean => match parse_bool(raw) {
            Some(on) => Value::Bool(on),
            None => return Err(format!("\"{raw}\" is not a boolean (use true or false)")),
        },
        FieldType::Number => {
            if let Ok(i) = raw.parse::<i64>() {
                Value::from(i)
            } else {
                match raw.parse::<f64>() {
                    Ok(f) if f.is_finite() => Value::from(f),
                    _ => return Err(format!("\"{raw}\" is not a number")),
                }
            }
        }
        FieldType::List | FieldType::Object => match serde_json::from_str::<Value>(raw) {
            Ok(v) => v,
            Err(e) => {
                let text_items = field.field_type == FieldType::List
                    && field.items.as_ref().is_some_and(|i| i.field_type.is_text())
                    && !raw.starts_with('[');
                if !text_items {
                    return Err(format!("not valid JSON: {e}"));
                }
                Value::Array(
                    raw.split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| Value::String(s.to_string()))
                        .collect(),
                )
            }
        },
        _ => Value::String(raw.to_string()),
    };
    check(field, &value)?;
    Ok(value)
}
