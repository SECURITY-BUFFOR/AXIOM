//! Dynamic configuration service (S12): reading the definition and values, validated
//! updates stored as sealed values in `config_values`, and reloading in every process.
//!
//! Resolution order is environment → database → default (see `axiom_config::Configuration`).
//! After a change the process that stored it publishes the changed ids on the Redis channel
//! [`CHANNEL`]; every process listening (see [`spawn_reload_listener`]) reloads the stored
//! values of those ids. Without Redis only the changing process sees the change until
//! restart.

use futures_util::StreamExt;
use serde_json::{Map, Value, json};

use crate::audit::{self, Entry, Event};
use crate::users::User;
use crate::{ApiError, AppContext, sso};

pub const CHANNEL: &str = "axiom:configuration-changed";

/// Load the stored values into this process's configuration.
pub async fn reload(ctx: &AppContext) -> Result<(), ApiError> {
    let rows = axiom_db::configuration::load_all(&ctx.db.pool).await?;
    let mut values = Vec::with_capacity(rows.len());
    for (id, sealed) in rows {
        match ctx.cipher.dec_json::<Value>(&sealed) {
            Ok(v) => values.push((id, v)),
            Err(e) => tracing::warn!("configuration value {id} cannot be read: {e}"),
        }
    }
    ctx.config.set_db_values(values);
    Ok(())
}

/// Listen for changes made by other processes (needs Redis). Reconnects after errors.
pub fn spawn_reload_listener(ctx: &AppContext) {
    let Some(url) = ctx.settings.redis_url.clone() else {
        return;
    };
    let ctx = ctx.clone();
    tokio::spawn(async move {
        loop {
            match listen(&ctx, &url).await {
                Ok(()) => tracing::info!("configuration listener: connection closed"),
                Err(e) => tracing::warn!("configuration listener: {e}"),
            }
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
    });
}

async fn listen(ctx: &AppContext, url: &str) -> redis::RedisResult<()> {
    let client = redis::Client::open(url)?;
    let mut pubsub = client.get_async_pubsub().await?;
    pubsub.subscribe(CHANNEL).await?;
    // Nobody repeats what was announced before.
    if let Err(e) = reload(ctx).await {
        tracing::warn!("configuration reload failed: {}", e.message());
    }
    let mut messages = pubsub.on_message();
    while let Some(msg) = messages.next().await {
        let ids: Vec<String> = msg
            .get_payload::<String>()
            .ok()
            .and_then(|p| serde_json::from_str::<Value>(&p).ok())
            .and_then(|v| serde_json::from_value(v["ids"].clone()).ok())
            .unwrap_or_default();
        if let Err(e) = reload_ids(ctx, &ids).await {
            tracing::warn!("configuration reload failed: {}", e.message());
        }
    }
    Ok(())
}

/// Reload the stored values of some settings (removed values fall back to the default).
pub async fn reload_ids(ctx: &AppContext, ids: &[String]) -> Result<(), ApiError> {
    if ids.is_empty() {
        return Ok(());
    }
    let rows = axiom_db::configuration::load_some(&ctx.db.pool, ids).await?;
    let mut changes = Vec::with_capacity(ids.len());
    for id in ids {
        let value = match rows.iter().find(|(rid, _)| rid == id) {
            Some((_, sealed)) => match ctx.cipher.dec_json::<Value>(sealed) {
                Ok(v) => Some(v),
                Err(e) => {
                    tracing::warn!("configuration value {id} cannot be read: {e}");
                    continue;
                }
            },
            None => None,
        };
        changes.push(axiom_config::Change {
            id: id.clone(),
            value,
        });
    }
    ctx.config.apply(&changes);
    Ok(())
}

async fn announce(ctx: &AppContext, ids: &[&str]) {
    let Some(cm) = &ctx.redis else { return };
    let mut cm = cm.clone();
    let res: redis::RedisResult<i64> = redis::cmd("PUBLISH")
        .arg(CHANNEL)
        .arg(json!({"ids": ids}).to_string())
        .query_async(&mut cm)
        .await;
    if let Err(e) = res {
        tracing::warn!("configuration change not announced: {e}");
    }
}

/// Refuses changes after which no superuser could sign in any more.
async fn keep_a_way_in(ctx: &AppContext, changes: &[axiom_config::Change]) -> Result<(), ApiError> {
    let decides = |c: &&axiom_config::Change| sso::SIGN_IN_SETTINGS.contains(&c.id.as_str());
    let Some(first) = changes.iter().find(decides) else {
        return Ok(());
    };
    let after = sso::ways_with(|id| match changes.iter().find(|c| c.id == id) {
        Some(c) => c
            .value
            .clone()
            .unwrap_or_else(|| ctx.config.default_value(id)),
        None => ctx.config.get(id),
    });
    let pool = &ctx.db.pool;
    if axiom_db::users::superuser_can_sign_in(pool, &after).await?
        || !axiom_db::users::superuser_can_sign_in(pool, &sso::ways(ctx)).await?
    {
        return Ok(());
    }
    Err(ApiError::field(
        &first.id,
        "No superuser could sign in any more. Link a superuser to a single sign-on \
         provider first, or keep the sign-in with password.",
    ))
}

/// The setting that lists the enabled plugins (changes are logged per plugin).
const ENABLED_PLUGINS: &str = "ENABLED_PLUGINS";

pub struct ConfigurationService;

impl ConfigurationService {
    /// Definition of the settings page (`{"core": [...], "plugins": [...]}`).
    pub fn definition(ctx: &AppContext) -> Value {
        ctx.config.definition_json()
    }

    /// Current values (secrets masked, internal settings hidden).
    pub fn values(ctx: &AppContext) -> Map<String, Value> {
        ctx.config.values_json()
    }

    /// Validate and store a change request (`{"ID": value, …}`; `null` resets to the
    /// default). Returns the new values.
    pub async fn update(
        ctx: &AppContext,
        request: Map<String, Value>,
        actor: Option<&User>,
    ) -> Result<Map<String, Value>, ApiError> {
        let changes = ctx
            .config
            .validate_update(&request)
            .map_err(|e| ApiError::with_body(400, e.to_field_errors()))?;
        if changes.is_empty() {
            return Ok(Self::values(ctx));
        }
        keep_a_way_in(ctx, &changes).await?;
        let ids: Vec<&str> = changes.iter().map(|c| c.id.as_str()).collect();
        let mut sealed = Vec::with_capacity(changes.len());
        for c in &changes {
            let value = c.value.as_ref().map(|v| ctx.cipher.enc_json(v));
            sealed.push((c.id.as_str(), value.transpose()?));
        }
        let details = json!({"settings": ids});
        let entry = Entry::new(ctx, Event::SettingsChanged, actor, None, &details)?;
        axiom_db::configuration::change(&ctx.db.pool, &sealed, entry.row()).await?;
        let plugins_before = ctx.config.get_str_list(ENABLED_PLUGINS);
        ctx.config.apply(&changes);
        announce(ctx, &ids).await;
        let plugins_after = ctx.config.get_str_list(ENABLED_PLUGINS);
        for (event, list, other) in [
            (Event::PluginEnabled, &plugins_after, &plugins_before),
            (Event::PluginDisabled, &plugins_before, &plugins_after),
        ] {
            for name in list.iter().filter(|p| !other.contains(p)) {
                let details = json!({"plugin": name, "applies_after_restart": true});
                audit::record(ctx, event, actor, None, details).await;
            }
        }
        Ok(Self::values(ctx))
    }
}
