//! The settings the web interface needs before and after signing in
//! (`/api/public/utils/settings/`): sign-in providers, languages, enabled features and
//! permission switches; signed-in users also get statuses, member roles and AI models.
//! No licence information is included.

use serde_json::{Map, Value, json};

use crate::languages::LANGUAGES;
use crate::users::User;
use crate::{AppContext, sso};

fn non_empty(v: Option<String>) -> Value {
    match v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        Some(s) => json!(s),
        None => Value::Null,
    }
}

pub fn auth_providers(ctx: &AppContext) -> Vec<Value> {
    let mut out = Vec::new();
    if ctx.config.get_bool("LOCAL_USER_AUTH_ENABLED") {
        out.push(json!({"type": "local", "id": "local", "name": "Local User"}));
    }
    for p in sso::oidc_providers(ctx) {
        out.push(json!({"type": "oidc", "id": p.id, "name": p.label}));
    }
    if ctx.config.get_bool("REMOTE_USER_AUTH_ENABLED") {
        out.push(json!({"type": "remoteuser", "id": sso::REMOTE_USER, "name": "Remote User"}));
    }
    out
}

/// Languages in display order: the preferred ones first (enabled), then the others.
pub fn languages(ctx: &AppContext) -> Vec<Value> {
    let preferred = ctx.config.get_str_list("PREFERRED_LANGUAGES");
    let entry = |(code, name, spell): &(&str, &str, bool), enabled: bool| json!({"code": code, "name": name, "spellcheck": spell, "enabled": enabled});
    if preferred.is_empty() {
        return LANGUAGES.iter().map(|l| entry(l, true)).collect();
    }
    let mut out: Vec<Value> = preferred
        .iter()
        .filter_map(|p| LANGUAGES.iter().find(|(c, _, _)| c == p))
        .map(|l| entry(l, true))
        .collect();
    out.extend(
        LANGUAGES
            .iter()
            .filter(|(c, _, _)| !preferred.iter().any(|p| p == c))
            .map(|l| entry(l, false)),
    );
    out
}

pub fn features(ctx: &AppContext) -> Value {
    let c = &ctx.config;
    json!({
        "websockets": !ctx.settings.disable_websockets,
        "forgot_password": crate::reset::available(ctx),
        "private_designs": c.get_bool("ENABLE_PRIVATE_DESIGNS"),
        "spellcheck": ctx.settings.spellcheck_url.is_some(),
        "archiving": true,
        "permissions": true,
        "backup": ctx.settings.backup_key.as_deref().is_some_and(|k| k.len() >= 20),
        "sharing": !c.get_bool("DISABLE_SHARING"),
        "ai_agent": c.get_bool("AI_AGENT_ENABLED"),
    })
}

const PERMISSION_SETTINGS: &[&str] = &[
    "SHARING_PASSWORD_REQUIRED",
    "SHARING_READONLY_REQUIRED",
    "GUEST_USERS_CAN_IMPORT_PROJECTS",
    "GUEST_USERS_CAN_CREATE_PROJECTS",
    "GUEST_USERS_CAN_DELETE_PROJECTS",
    "GUEST_USERS_CAN_UPDATE_PROJECT_SETTINGS",
    "GUEST_USERS_CAN_EDIT_PROJECTS",
    "GUEST_USERS_CAN_SHARE_NOTES",
    "GUEST_USERS_CAN_SEE_ALL_USERS",
    "PROJECT_MEMBERS_CAN_ARCHIVE_PROJECTS",
];

pub fn permissions(ctx: &AppContext) -> Value {
    let m: Map<String, Value> = PERMISSION_SETTINGS
        .iter()
        .map(|id| (id.to_lowercase(), json!(ctx.config.get_bool(id))))
        .collect();
    Value::Object(m)
}

/// Review states: `in-progress`, the configured extra states, `finished`.
pub fn statuses(ctx: &AppContext) -> Vec<Value> {
    let mut out = vec![json!({
        "id": "in-progress", "label": "In progress", "icon": "mdi-pencil", "allowed_next_statuses": null,
    })];
    let configured = match ctx.config.get("STATUS_DEFINITIONS") {
        Value::Array(a) => a,
        Value::String(s) => serde_json::from_str::<Vec<Value>>(&s).unwrap_or_default(),
        _ => Vec::new(),
    };
    for s in configured {
        let Some(id) = s.get("id").and_then(Value::as_str) else {
            continue;
        };
        if matches!(id, "in-progress" | "finished") {
            continue;
        }
        out.push(json!({
            "id": id,
            "label": s.get("label").and_then(Value::as_str).unwrap_or(id),
            "icon": s.get("icon").and_then(Value::as_str),
            "allowed_next_statuses": s.get("allowed_next_statuses").cloned().unwrap_or(Value::Null),
        }));
    }
    out.push(json!({
        "id": "finished", "label": "Finished", "icon": "mdi-check-all", "allowed_next_statuses": null,
    }));
    out
}

/// Project member roles; the built-in ones are preselected for new members.
pub fn project_member_roles() -> Vec<Value> {
    vec![
        json!({"role": "lead", "default": true}),
        json!({"role": "pentester", "default": true}),
        json!({"role": "reviewer", "default": false}),
    ]
}

/// Visible AI models as `{id, label}` (entries are objects or JSON text).
pub fn ai_models(ctx: &AppContext) -> Vec<Value> {
    let Value::Array(entries) = ctx.config.get("AI_AGENT_MODELS") else {
        return Vec::new();
    };
    entries
        .into_iter()
        .filter_map(|e| match e {
            Value::String(s) => serde_json::from_str::<Value>(&s).ok(),
            other => Some(other),
        })
        .filter(|m| m.get("hidden").and_then(Value::as_bool) != Some(true))
        .filter_map(|m| {
            let model = m.get("model").and_then(Value::as_str)?;
            let id = m.get("id").and_then(Value::as_str).unwrap_or(model);
            let label = m.get("label").and_then(Value::as_str).unwrap_or(id);
            Some(json!({"id": id, "label": label}))
        })
        .collect()
}

/// The payload; `user` adds the parts for signed-in users.
pub fn build(ctx: &AppContext, user: Option<&User>) -> Value {
    let c = &ctx.config;
    let plugins = ctx.plugins.read().map(|p| p.clone()).unwrap_or_default();
    let mut v = json!({
        "auth_providers": auth_providers(ctx),
        "default_auth_provider": non_empty(c.get_str("DEFAULT_AUTH_PROVIDER")),
        "default_reauth_provider": non_empty(c.get_str("DEFAULT_REAUTH_PROVIDER")),
        "elastic_apm_rum_config": null,
        "languages": languages(ctx),
        "features": features(ctx),
        "permissions": permissions(ctx),
        "plugins": plugins,
        "instance_tags": ctx.settings.instance_tags,
    });
    if user.is_some()
        && let Value::Object(m) = &mut v
    {
        m.insert("statuses".into(), json!(statuses(ctx)));
        m.insert("project_member_roles".into(), json!(project_member_roles()));
        m.insert(
            "archiving_threshold".into(),
            json!(c.get_u64("ARCHIVING_THRESHOLD").unwrap_or(2)),
        );
        m.insert(
            "ai_agent_disclaimer".into(),
            json!(c.get_str("AI_AGENT_DISCLAIMER").unwrap_or_default()),
        );
        m.insert("ai_agent_models".into(), json!(ai_models(ctx)));
    }
    v
}
