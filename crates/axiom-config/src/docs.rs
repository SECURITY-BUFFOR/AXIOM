//! The "Dynamic settings" tables of `docs/configuration.md`.

use serde_json::Value;

use crate::setting::Setting;

/// Markdown tables of the given settings, one `###` section per group in order of first
/// appearance (internal settings are left out). Columns: setting, type, default, description.
pub fn settings_markdown(settings: &[Setting]) -> String {
    let mut groups: Vec<(&str, Vec<&Setting>)> = Vec::new();
    for s in settings.iter().filter(|s| !s.internal) {
        match groups.iter_mut().find(|(g, _)| *g == s.group) {
            Some((_, list)) => list.push(s),
            None => groups.push((&s.group, vec![s])),
        }
    }
    let mut out = String::new();
    for (i, (group, list)) in groups.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&format!(
            "### {}\n\n| Setting | Type | Default | Description |\n|---|---|---|---|\n",
            group.replace('_', " ")
        ));
        for s in list {
            out.push_str(&format!(
                "| `{}` | {} | {} | {} |\n",
                s.id(),
                s.field.field_type,
                default_cell(&s.default_value()),
                cell(s.field.help_text.as_deref().unwrap_or_default())
            ));
        }
    }
    out
}

/// The tables of the core settings.
pub fn core_settings_markdown() -> String {
    settings_markdown(&crate::core_settings())
}

fn default_cell(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) if s.is_empty() => String::new(),
        other => format!("`{}`", cell(&other.to_string())),
    }
}

fn cell(text: &str) -> String {
    text.replace('\n', " ").replace('|', "\\|")
}
