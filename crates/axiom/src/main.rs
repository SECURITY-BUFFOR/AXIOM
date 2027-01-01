//! `axiom` command line: serve | worker | migrate | user | keygen | check | seed | backup | restore

use anyhow::{Context, bail};
use axiom_config::Settings;
use axiom_core::AppContext;
use axiom_core::users::{CreateUserInput, PasswordChange, UserService};
use base64::Engine;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "axiom", version, about = "AXIOM pentest reporting platform")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the API server (HTTP + WebSockets)
    Serve {
        /// Override BIND_ADDRESS (host:port)
        #[arg(long)]
        bind: Option<String>,
        /// Apply pending migrations before serving
        #[arg(long)]
        migrate: bool,
    },
    /// Run the background worker (queue + periodic tasks)
    Worker,
    /// Apply database migrations
    Migrate,
    /// Manage users
    User {
        #[command(subcommand)]
        cmd: UserCmd,
    },
    /// Generate secrets for app.env (SECRET_KEY, ENCRYPTION_KEYS, BACKUP_KEY)
    Keygen,
    /// Validate configuration and connectivity
    Check,
    /// Add the starter design and finding templates that are missing (never overwrites)
    Seed {
        /// Superuser to import as (default: the first active superuser)
        #[arg(long = "as")]
        as_user: Option<String>,
    },
    /// Print the reference of the dynamic settings as Markdown
    #[command(hide = true)]
    ConfigDocs,
    /// Manage plugins
    Plugin {
        #[command(subcommand)]
        cmd: PluginCmd,
    },
    /// Write an encrypted backup (database and files) using BACKUP_KEY
    Backup {
        /// Output file
        #[arg(long, short)]
        output: std::path::PathBuf,
    },
    /// Restore an encrypted backup, REPLACING all data of this instance
    Restore {
        /// Backup file created by `axiom backup` or the backup API
        #[arg(long, short)]
        input: std::path::PathBuf,
        /// Confirm that existing data is replaced
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum PluginCmd {
    /// List available plugins and whether they are enabled
    List,
    /// Enable a plugin (stored in the database setting ENABLED_PLUGINS; restart to apply)
    Enable { name: String },
    /// Disable a plugin (restart to apply)
    Disable { name: String },
    /// Print the shared secret of a sidecar plugin (for verifying AXIOM's signatures)
    Secret { name: String },
    /// Create a new WebAssembly plugin skeleton
    New {
        name: String,
        /// Parent directory (default: ./plugins)
        #[arg(long, default_value = "plugins")]
        dir: std::path::PathBuf,
    },
}

#[derive(Subcommand)]
enum UserCmd {
    /// Create a user. Password from --password, AXIOM_PASSWORD, or an interactive prompt.
    Create {
        #[arg(long)]
        username: String,
        /// Other users of this computer can see it in the list of processes, and the shell keeps it.
        /// Leave it out to be asked.
        #[arg(long, env = "AXIOM_PASSWORD", hide_env_values = true)]
        password: Option<String>,
        #[arg(long)]
        email: Option<String>,
        #[arg(long)]
        superuser: bool,
        #[arg(long)]
        designer: bool,
        #[arg(long)]
        template_editor: bool,
        #[arg(long)]
        user_manager: bool,
        #[arg(long)]
        project_admin: bool,
        #[arg(long)]
        system: bool,
        /// Force a password change at first login
        #[arg(long)]
        must_change_password: bool,
    },
    /// Set a user's password (invalidates their sessions)
    SetPassword {
        #[arg(long)]
        username: String,
        /// Other users of this computer can see it in the list of processes, and the shell keeps it.
        /// Leave it out to be asked.
        #[arg(long, env = "AXIOM_PASSWORD", hide_env_values = true)]
        password: Option<String>,
    },
}

fn init_tracing() {
    use tracing_subscriber::{EnvFilter, fmt, prelude::*};
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn,tower_http=info"));
    let json = std::env::var("LOG_FORMAT")
        .map(|v| v == "json")
        .unwrap_or(false);
    let registry = tracing_subscriber::registry().with(filter);
    // Logs go to stderr: stdout carries command output (`axiom backup --output -`).
    if json {
        registry
            .with(fmt::layer().json().with_writer(std::io::stderr))
            .init();
    } else {
        registry
            .with(fmt::layer().with_writer(std::io::stderr))
            .init();
    }
}

fn read_password(provided: Option<String>) -> anyhow::Result<String> {
    if let Some(p) = provided {
        return Ok(p);
    }
    let p1 = rpassword::prompt_password("Password: ").context("reading password")?;
    let p2 = rpassword::prompt_password("Password (again): ").context("reading password")?;
    if p1 != p2 {
        bail!("passwords do not match");
    }
    Ok(p1)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_tracing();
    let cli = Cli::parse();

    if let Command::Keygen = cli.command {
        return keygen();
    }
    // A plugin skeleton needs no configuration.
    if let Command::Plugin {
        cmd: PluginCmd::New { name, dir },
    } = &cli.command
    {
        let made = axiom_plugins::scaffold::new_plugin(dir, name)?;
        println!(
            "created {} (build it with {}/build.sh, then add \"{name}\" to ENABLED_PLUGINS)",
            made.display(),
            made.display()
        );
        return Ok(());
    }

    let mut settings = Settings::from_env()?;

    match cli.command {
        Command::Serve { bind, migrate } => {
            if let Some(b) = bind {
                settings.bind = b.parse().context("invalid --bind")?;
            }
            refuse_unsafe(&settings)?;
            let ctx = AppContext::init(settings).await?;
            ctx.stopping.begin_at_signal();
            if migrate {
                ctx.db.migrate().await?;
            }
            if !ctx.db.migrations_applied().await? {
                tracing::warn!("database has pending migrations; run `axiom migrate`");
            }
            prepare(&ctx).await;
            if !ctx.settings.disable_periodic_tasks {
                axiom_core::tasks::spawn_scheduler(ctx.clone(), std::time::Duration::from_secs(30));
            }
            let bind = ctx.settings.bind;
            let (router, _plugins) = axiom_plugins::app(&ctx);
            axiom_http::serve_router(router, bind, &ctx.stopping).await?;
            ctx.stopping.finish().await;
            Ok(())
        }
        Command::Worker => {
            refuse_unsafe(&settings)?;
            let ctx = AppContext::init(settings).await?;
            ctx.stopping.begin_at_signal();
            prepare(&ctx).await;
            axiom_core::tasks::spawn_scheduler(ctx.clone(), std::time::Duration::from_secs(30));
            let consumer = format!(
                "{}-{}",
                std::env::var("HOSTNAME").unwrap_or_else(|_| "worker".into()),
                std::process::id()
            );
            tracing::info!("worker {consumer} started");
            axiom_core::tasks::run_worker(ctx.clone(), consumer).await?;
            ctx.stopping.finish().await;
            Ok(())
        }
        Command::Migrate => {
            let db = axiom_db::Db::connect(&settings.database_url, 2).await?;
            db.migrate().await?;
            println!("migrations applied");
            Ok(())
        }
        Command::User { cmd } => {
            let ctx = AppContext::init(settings).await?;
            match cmd {
                UserCmd::Create {
                    username,
                    password,
                    email,
                    superuser,
                    designer,
                    template_editor,
                    user_manager,
                    project_admin,
                    system,
                    must_change_password,
                } => {
                    let password = read_password(password)?;
                    let user = UserService::create(
                        &ctx,
                        CreateUserInput {
                            username,
                            password: Some(password),
                            email,
                            must_change_password,
                            is_active: true,
                            is_superuser: superuser,
                            is_designer: designer,
                            is_template_editor: template_editor,
                            is_user_manager: user_manager,
                            is_project_admin: project_admin,
                            is_system_user: system,
                            can_login_local: true,
                            ..Default::default()
                        },
                    )
                    .await
                    .map_err(|e| anyhow::anyhow!("{}", e.body))?;
                    println!("created user {} ({})", user.username, user.id);
                    Ok(())
                }
                UserCmd::SetPassword { username, password } => {
                    let user = UserService::by_username(&ctx, &username)
                        .await
                        .map_err(|e| anyhow::anyhow!("{}", e.body))?
                        .context("user not found")?;
                    let password = read_password(password)?;
                    let new = PasswordChange {
                        unlock: true,
                        ..PasswordChange::to(&password)
                    };
                    UserService::set_password(&ctx, &user, new)
                        .await
                        .map_err(|e| anyhow::anyhow!("{}", e.body))?;
                    println!("password updated for {}", user.username);
                    Ok(())
                }
            }
        }
        Command::Check => {
            for w in settings.warnings() {
                println!("WARNING: {w}");
            }
            // Exit status 1 when anything needs attention (scripts rely on it).
            let mut failed = false;
            if let Some(err) = settings.fatal_misconfiguration() {
                println!("ERROR: {err}");
                failed = true;
            }
            let redis_configured = settings.redis_url.is_some();
            let ctx = match AppContext::init(settings).await {
                Ok(ctx) => ctx,
                Err(e) => {
                    println!("ERROR: {e:#}");
                    std::process::exit(1);
                }
            };
            for w in ctx.cipher.ring().warnings() {
                println!("WARNING: {w}");
            }
            let db_ok = ctx.db.ping().await;
            println!("database: {}", if db_ok { "ok" } else { "FAILED" });
            let migrated = ctx.db.migrations_applied().await?;
            println!(
                "migrations: {}",
                if migrated { "applied" } else { "PENDING" }
            );
            let redis = match &ctx.redis {
                Some(_) if ctx.redis_ping().await => "ok",
                Some(_) => "FAILED",
                None if redis_configured => "FAILED (unreachable)",
                None => "not configured",
            };
            println!("redis: {redis}");
            failed |= !db_ok || !migrated || redis.starts_with("FAILED");
            if failed {
                std::process::exit(1);
            }
            Ok(())
        }
        Command::Backup { output } => {
            let ctx = AppContext::init(settings).await?;
            backup_command(&ctx, &output).await
        }
        Command::Restore { input, yes } => {
            if !yes {
                bail!(
                    "restoring REPLACES all data of this instance; stop axiom and axiom-worker, and run again with --yes"
                );
            }
            let key = settings
                .backup_key
                .clone()
                .filter(|k| k.len() >= axiom_core::backup::MIN_KEY_LEN)
                .context("BACKUP_KEY is not configured (at least 20 characters)")?;
            let ctx = AppContext::init(settings).await?;
            let summary = axiom_core::backup::restore(&ctx, &input, &key)
                .await
                .map_err(|e| anyhow::anyhow!("{}", e.message()))?;
            println!(
                "restored {} rows and {} files (backup from {})",
                summary["rows"], summary["files"], summary["created"]
            );
            if summary["missing_files"] != 0 {
                eprintln!(
                    "warning: {} files were missing already when the backup was made",
                    summary["missing_files"]
                );
            }
            Ok(())
        }
        Command::ConfigDocs => {
            print!("{}", axiom_config::core_settings_markdown());
            Ok(())
        }
        Command::Seed { as_user } => {
            let ctx = AppContext::init(settings).await?;
            let user = match as_user {
                Some(name) => UserService::by_username(&ctx, &name)
                    .await
                    .map_err(|e| anyhow::anyhow!("{}", e.body))?
                    .context("user not found")?,
                None => {
                    let id: uuid::Uuid = axiom_db::sqlx::query_scalar(
                        "SELECT id FROM users WHERE is_superuser AND is_active ORDER BY created LIMIT 1",
                    )
                    .fetch_optional(&ctx.db.pool)
                    .await?
                    .context("no active superuser; create one with `axiom user create --superuser` or pass --as")?;
                    UserService::get(&ctx, id)
                        .await
                        .map_err(|e| anyhow::anyhow!("{}", e.body))?
                        .context("user not found")?
                }
            };
            if !user.is_superuser {
                bail!("{} is not a superuser", user.username);
            }
            let seeded = axiom_core::starter::seed(&ctx, &user)
                .await
                .map_err(|e| anyhow::anyhow!("{}", e.message()))?;
            println!(
                "starter content: {} design(s) and {} finding template(s) added",
                seeded.designs, seeded.templates
            );
            Ok(())
        }
        Command::Plugin { cmd } => plugin_command(settings, cmd).await,
        Command::Keygen => unreachable!(),
    }
}

/// Stores `ENABLED_PLUGINS` in the database (it takes effect after a restart).
async fn store_enabled_plugins(ctx: &AppContext, list: Vec<String>) -> anyhow::Result<()> {
    if ctx.config.is_set_in_env("ENABLED_PLUGINS") {
        bail!("ENABLED_PLUGINS is set in the environment; change it there");
    }
    let mut req = serde_json::Map::new();
    req.insert("ENABLED_PLUGINS".into(), serde_json::json!(list));
    axiom_core::configuration::ConfigurationService::update(ctx, req, None)
        .await
        .map_err(|e| anyhow::anyhow!("{}", e.message()))?;
    println!("ENABLED_PLUGINS = {}", list.join(", "));
    println!("restart AXIOM to apply");
    Ok(())
}

/// `axiom plugin list|enable|disable|secret` (`new` is handled before configuration loads).
async fn plugin_command(settings: Settings, cmd: PluginCmd) -> anyhow::Result<()> {
    let ctx = AppContext::init(settings).await?;
    let registry = axiom_plugins::PluginRegistry::load(&ctx, axiom_plugins::builtin::all());
    let find = |name: &str| {
        registry
            .get(name)
            .ok_or_else(|| anyhow::anyhow!("no plugin named {name:?} (see `axiom plugin list`)"))
    };
    // Entries of ENABLED_PLUGINS that name `p` (name, id or a former name).
    let names_of = |p: &axiom_plugins::registry::LoadedPlugin, entry: &str| {
        let e = entry.trim().to_lowercase();
        e == p.manifest.name
            || e == p.manifest.id.to_string()
            || registry
                .get(&e)
                .is_some_and(|q| q.manifest.id == p.manifest.id)
    };
    match cmd {
        PluginCmd::List => {
            println!(
                "{:<16} {:<8} {:<8} {:<10} ID",
                "NAME", "KIND", "ENABLED", "VERSION"
            );
            for p in registry.list_json() {
                let text = |k: &str| p[k].as_str().unwrap_or("").to_string();
                println!(
                    "{:<16} {:<8} {:<8} {:<10} {}",
                    text("name"),
                    text("kind"),
                    if p["enabled"] == true { "yes" } else { "no" },
                    text("version"),
                    text("id")
                );
                if let Some(a) = p["aliases"].as_array().filter(|a| !a.is_empty()) {
                    let a: Vec<&str> = a.iter().filter_map(|x| x.as_str()).collect();
                    println!("    former name: {}", a.join(", "));
                }
                if let Some(e) = p["error"].as_str() {
                    println!("    error: {e}");
                }
                for w in p["warnings"].as_array().into_iter().flatten() {
                    println!("    warning: {}", w.as_str().unwrap_or(""));
                }
            }
            Ok(())
        }
        PluginCmd::Enable { name } => {
            let p = find(&name)?;
            let mut list: Vec<String> = ctx
                .config
                .get_str_list("ENABLED_PLUGINS")
                .into_iter()
                .filter(|e| !names_of(p, e))
                .collect();
            list.push(p.manifest.name.clone());
            store_enabled_plugins(&ctx, list).await
        }
        PluginCmd::Disable { name } => {
            let p = find(&name)?;
            let before = ctx.config.get_str_list("ENABLED_PLUGINS");
            if before.iter().any(|e| e.trim() == "*") {
                bail!("ENABLED_PLUGINS is \"*\" (every plugin); list the plugins to keep instead");
            }
            let list: Vec<String> = before.into_iter().filter(|e| !names_of(p, e)).collect();
            store_enabled_plugins(&ctx, list).await
        }
        PluginCmd::Secret { name } => {
            let p = find(&name)?;
            if p.manifest.backend.kind != axiom_plugins::manifest::BackendKind::Sidecar {
                eprintln!("note: {} is not a sidecar plugin", p.manifest.name);
            }
            println!("{}", axiom_plugins::sidecar::secret(&ctx, &p.manifest));
            Ok(())
        }
        PluginCmd::New { .. } => unreachable!("handled before configuration loads"),
    }
}

fn refuse_unsafe(settings: &Settings) -> anyhow::Result<()> {
    match settings.fatal_misconfiguration() {
        Some(problem) => bail!("{problem}"),
        None => Ok(()),
    }
}

/// What takes a while after an update is better done before the first request needs it.
async fn prepare(ctx: &AppContext) {
    if let Err(e) = axiom_core::lookup::prepare(ctx).await {
        tracing::warn!("the search is not ready yet: {}", e.message());
    }
}

/// `axiom backup --output FILE` (`-` writes to standard output).
async fn backup_command(ctx: &AppContext, output: &std::path::Path) -> anyhow::Result<()> {
    let message = |e: axiom_core::ApiError| anyhow::anyhow!("{}", e.message());
    let to_stdout = output.as_os_str() == "-";
    let folder = axiom_core::backup::WorkDir::new().map_err(message)?;
    let path = if to_stdout {
        folder.path().join("output")
    } else {
        output.to_path_buf()
    };
    let made = axiom_core::backup::create(ctx, &path, None)
        .await
        .map_err(message)?;
    let (rows, files) = (made.rows, made.files);
    if to_stdout {
        std::fs::File::open(&path)
            .and_then(|mut f| {
                let mut out = std::io::stdout().lock();
                std::io::copy(&mut f, &mut out)?;
                std::io::Write::flush(&mut out)
            })
            .context("writing the backup to standard output")?;
    }
    tracing::info!("backup written: {rows} rows, {files} files");
    if made.missing > 0 {
        eprintln!(
            "warning: {} files are not in the storage and so not in the backup; the lines above name them",
            made.missing
        );
    }
    if !to_stdout {
        println!(
            "backup written to {} ({rows} rows, {files} files)",
            path.display()
        );
    }
    Ok(())
}

fn keygen() -> anyhow::Result<()> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let secret_key = axiom_crypto::hash::random_string(64, axiom_crypto::hash::ALPHANUMERIC);
    let key_id = uuid::Uuid::new_v4();
    let key = b64.encode(axiom_crypto::hash::random_bytes(32));
    let backup_key = axiom_crypto::hash::random_string(48, axiom_crypto::hash::ALPHANUMERIC);
    println!(
        "# Add these to deploy/app.env (keep them secret; losing ENCRYPTION_KEYS makes data unrecoverable)"
    );
    println!("SECRET_KEY={secret_key}");
    println!(
        // Single-quoted: the JSON has spaces and double quotes, which a .env reader would
        // otherwise split or strip.
        "ENCRYPTION_KEYS='[{{\"id\": \"{key_id}\", \"key\": \"{key}\", \"cipher\": \"AES-GCM\", \"revoked\": false}}]'"
    );
    println!("DEFAULT_ENCRYPTION_KEY_ID={key_id}");
    println!("ENCRYPTION_PLAINTEXT_FALLBACK=false");
    println!("BACKUP_KEY={backup_key}");
    Ok(())
}
