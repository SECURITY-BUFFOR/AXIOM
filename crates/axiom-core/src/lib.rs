//! Domain services. Transport-agnostic: the HTTP layer and the CLI both call into here.
//!
//! Implemented by the foundation task: accounts and roles ([`users`]), passwords
//! ([`password`]), the sign-in state machine ([`login`]), second factors ([`mfa`]), single
//! sign-on ([`sso`]), password reset ([`reset`]), API tokens ([`apitoken`]), OpenPGP keys of
//! users ([`public_keys`]), sign-in identities ([`identities`]), dynamic configuration
//! ([`configuration`]), the public settings payload ([`public_settings`]), notifications of a
//! user ([`notifications`]), pagination, audit log and periodic tasks.
//!
//! Modules of the reporting domain (projects, designs, templates, notes, files, history,
//! collaboration, archiving ([`archiving`]), user groups ([`groups`]), fieldwork
//! ([`fieldwork`]), …) follow the same pattern.

pub mod access;
pub mod apitoken;
pub mod archiving;
pub mod audit;
pub mod backup;
pub mod checks;
pub mod collab;
pub mod comments;
pub mod configuration;
pub mod design_defaults;
pub mod designs;
pub mod domain;
pub mod error;
pub mod events;
pub mod fielddata;
pub mod fieldwork;
pub mod file_cleanup;
pub mod file_links;
pub mod files;
pub mod groups;
pub mod history;
pub mod identities;
pub mod import_export;
pub mod languages;
pub mod locks;
pub mod login;
pub mod lookup;
pub mod mail;
pub mod mfa;
pub mod notes;
pub mod notes_io;
pub mod notices;
pub mod notifications;
pub mod pagination;
pub mod password;
pub mod projects;
pub mod public_keys;
pub mod public_settings;
pub mod rendering;
pub mod reporting;
pub mod reset;
pub mod search;
pub mod session;
pub mod shares;
pub mod spellcheck;
pub mod sso;
pub mod starter;
pub mod stopping;
pub mod tarball;
pub mod tasks;
pub mod templates;
pub mod throttle;
pub mod updates;
pub mod users;

use std::sync::Arc;

use axiom_config::{Configuration, Settings};
use axiom_crypto::KeyRing;
use axiom_db::{Cipher, Db};

pub use error::ApiError;
pub use session::SessionData;

/// Storage areas for uploaded content (see <https://axiom.securitybuffor.com/docs/setup/configuration/>, "Storage").
#[derive(Clone)]
pub struct Storages {
    pub images: axiom_storage::Storage,
    pub files: axiom_storage::Storage,
    pub assets: axiom_storage::Storage,
    pub archived: axiom_storage::Storage,
}

/// Shared application context handed to every service call.
#[derive(Clone)]
pub struct AppContext {
    pub settings: Arc<Settings>,
    pub config: Arc<Configuration>,
    pub db: Db,
    pub cipher: Cipher,
    /// Finds sealed names and words.
    pub lookup: lookup::LookupKey,
    pub redis: Option<redis::aio::ConnectionManager>,
    pub storages: Storages,
    /// Domain events for plugins.
    pub events: tokio::sync::broadcast::Sender<events::Event>,
    /// Enabled plugins as listed in the public settings (`{id, name, frontend_entry, ...}`).
    pub plugins: Arc<std::sync::RwLock<Vec<serde_json::Value>>>,
    /// Report rendering: pooled headless Chromium and the PDF service (spec S05).
    pub render: Arc<axiom_render::RenderHost>,
    /// Real-time collaboration bus (spec S11).
    pub collab: collab::Hub,
    pub stopping: stopping::Stopping,
}

impl AppContext {
    /// Connect to the database (and Redis if configured), build the key ring, load dynamic
    /// configuration and start listening for configuration changes of other processes.
    pub async fn init(settings: Settings) -> anyhow::Result<Self> {
        let ring = KeyRing::from_env(
            settings.encryption_keys_json.as_deref(),
            settings.default_encryption_key_id.clone(),
            settings.encryption_plaintext_fallback,
        )?;
        for w in ring.warnings().into_iter().chain(settings.warnings()) {
            tracing::warn!("{w}");
        }
        let cipher = Cipher::new(ring);
        let config = Arc::new(Configuration::from_env());
        if let Some(problem) = config.env_problems(None).first() {
            anyhow::bail!("invalid value for {problem}");
        }
        let db = Db::connect(&settings.database_url, settings.database_pool_max).await?;
        let redis = match &settings.redis_url {
            Some(url) => connect_redis(url).await?,
            None => None,
        };
        let storages = open_storages(&settings, &cipher)?;
        let hub = collab::Hub::new(
            cipher.clone(),
            settings.redis_url.clone().zip(redis.clone()),
            settings.database_pool_max,
        );
        let ctx = Self {
            events: tokio::sync::broadcast::channel(events::CAPACITY).0,
            plugins: Arc::new(std::sync::RwLock::new(Vec::new())),
            render: Arc::new(axiom_render::RenderHost::new(rendering::host_config(
                &settings,
            ))),
            settings: Arc::new(settings),
            config,
            db,
            cipher,
            lookup: lookup::LookupKey::default(),
            storages,
            collab: hub,
            redis,
            stopping: stopping::Stopping::default(),
        };
        if ctx.settings.load_configurations_from_db {
            if let Err(e) = configuration::reload(&ctx).await {
                tracing::warn!(
                    "could not load configuration from the database (not migrated yet?): {}",
                    e.message()
                );
            }
            for problem in ctx.config.problems() {
                tracing::warn!("configuration: {problem}");
            }
            configuration::spawn_reload_listener(&ctx);
        }
        Ok(ctx)
    }

    pub async fn redis_ping(&self) -> bool {
        let Some(cm) = &self.redis else { return false };
        let mut cm = cm.clone();
        redis::cmd("PING")
            .query_async::<String>(&mut cm)
            .await
            .map(|r| r == "PONG")
            .unwrap_or(false)
    }
}

/// Redis may still be starting (containers): retry for about 30 seconds, then run without it.
async fn connect_redis(url: &str) -> anyhow::Result<Option<redis::aio::ConnectionManager>> {
    let client = redis::Client::open(url)?;
    let mut attempt = 0;
    loop {
        match redis::aio::ConnectionManager::new(client.clone()).await {
            Ok(cm) => return Ok(Some(cm)),
            Err(e) if attempt < 15 => {
                attempt += 1;
                tracing::info!("redis not reachable yet ({e}), retrying");
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
            Err(e) => {
                tracing::warn!("redis not reachable at startup: {e}; running without it");
                return Ok(None);
            }
        }
    }
}

fn open_storages(settings: &Settings, cipher: &Cipher) -> anyhow::Result<Storages> {
    let ring = cipher.ring_arc();
    let open = |a: &axiom_config::settings::StorageArea,
                encrypted: bool|
     -> anyhow::Result<axiom_storage::Storage> {
        let cfg = axiom_storage::StorageConfig {
            backend: if a.backend == "s3" {
                axiom_storage::Backend::S3
            } else {
                axiom_storage::Backend::Filesystem
            },
            location: a.location.clone(),
            s3_access_key: a.s3_access_key.clone(),
            s3_secret_key: a.s3_secret_key.clone(),
            s3_session_token: a.s3_session_token.clone(),
            s3_bucket: a.s3_bucket.clone(),
            s3_endpoint: a.s3_endpoint.clone(),
            s3_region: a.s3_region.clone(),
            encrypted,
        };
        Ok(axiom_storage::Storage::from_config(&cfg, ring.clone())?)
    };
    Ok(Storages {
        images: open(&settings.storage.images, true)?,
        files: open(&settings.storage.files, true)?,
        assets: open(&settings.storage.assets, true)?,
        // Archives are encrypted to the key holders already.
        archived: open(&settings.storage.archived, false)?,
    })
}
