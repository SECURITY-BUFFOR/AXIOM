use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

pub const SECRET_KEY_PLACEHOLDER: &str = "TODO-change-me-generate-a-random-secret-key";

/// The branch that `deploy/update.sh` gets.
const NEWEST_VERSION: &str =
    "https://raw.githubusercontent.com/SECURITY-BUFFOR/AXIOM/main/Cargo.toml";

#[derive(Clone, Debug)]
pub struct Settings {
    pub secret_key: String,
    pub debug: bool,
    pub allow_insecure_defaults: bool,
    pub bind: SocketAddr,
    pub allowed_hosts: Vec<String>,
    pub secure_cookies: bool,
    pub use_x_forwarded_host: bool,
    /// Take the client address from the last `X-Forwarded-For` entry (set by the reverse proxy).
    pub use_x_forwarded_for: bool,
    pub database_url: String,
    pub database_pool_max: u32,
    pub redis_url: Option<String>,
    pub media_root: PathBuf,
    pub frontend_dir: PathBuf,
    pub plugin_dirs: Vec<PathBuf>,
    pub session_cookie_age: Duration,
    pub mfa_server_name: String,
    pub mfa_fido2_rp_id: Option<String>,
    pub mfa_max_failed_attempts: u32,
    pub mfa_login_timeout: Duration,
    pub sensitive_operation_timeout: Duration,
    /// Compiled render bundle (`bundle.js`) executed inside Chromium.
    pub pdf_render_script_path: PathBuf,
    pub pdf_render_concurrency: usize,
    /// Turn off realtime collaboration over websockets (clients use the HTTP fallback).
    pub disable_websockets: bool,
    /// Do not run periodic maintenance in `axiom serve` (when a separate `axiom worker` does).
    pub disable_periodic_tasks: bool,
    /// Where the version of the newest release is written; `None`: nobody looks for one.
    pub update_check_url: Option<String>,
    /// The image that runs, when AXIOM was installed from images.
    pub image: Option<String>,
    pub encryption_keys_json: Option<String>,
    pub default_encryption_key_id: Option<String>,
    pub encryption_plaintext_fallback: bool,
    pub backup_key: Option<String>,
    pub spellcheck_url: Option<String>,
    pub pdf_sidecar_url: Option<String>,
    pub chromium_executable: String,
    pub pdf_rendering_time_limit: Duration,
    pub email: EmailSettings,
    pub instance_tags: Vec<String>,
    pub load_configurations_from_db: bool,
    pub upload_randomize_name: bool,
    pub storage: StorageAreas,
    /// Limits for reading uploaded export archives (`IMPORT_MAX_*`).
    pub import_limits: ImportLimits,
}

/// Limits for reading an uploaded archive (designs, templates, projects, notes). Exceeding one
/// makes the import fail with a validation error before anything is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImportLimits {
    /// `IMPORT_MAX_ENTRIES`: entries (files and folders) in one archive.
    pub max_entries: usize,
    /// `IMPORT_MAX_UNPACKED_SIZE`: bytes of all entries together once unpacked.
    pub max_unpacked_bytes: u64,
    /// `IMPORT_MAX_JSON_SIZE`: bytes of one exported object (`<id>.json`).
    pub max_json_bytes: u64,
}

impl Default for ImportLimits {
    fn default() -> Self {
        ImportLimits {
            max_entries: 10_000,
            max_unpacked_bytes: 1024 * 1024 * 1024,
            max_json_bytes: 64 * 1024 * 1024,
        }
    }
}

impl ImportLimits {
    fn from_env() -> Result<Self, SettingsError> {
        let d = ImportLimits::default();
        Ok(ImportLimits {
            max_entries: env_number("IMPORT_MAX_ENTRIES", d.max_entries)?,
            max_unpacked_bytes: env_number("IMPORT_MAX_UNPACKED_SIZE", d.max_unpacked_bytes)?,
            max_json_bytes: env_number("IMPORT_MAX_JSON_SIZE", d.max_json_bytes)?,
        })
    }
}

/// Storage backend configuration for one area (`UPLOADED_IMAGE_*`, `UPLOADED_FILE_*`, `UPLOADED_ASSET_*`, `ARCHIVED_FILE_*`).
#[derive(Clone, Debug)]
pub struct StorageArea {
    /// `filesystem` or `s3`.
    pub backend: String,
    pub location: String,
    pub s3_access_key: Option<String>,
    pub s3_secret_key: Option<String>,
    pub s3_session_token: Option<String>,
    pub s3_bucket: Option<String>,
    pub s3_endpoint: Option<String>,
    pub s3_region: Option<String>,
}

#[derive(Clone, Debug)]
pub struct StorageAreas {
    pub images: StorageArea,
    pub files: StorageArea,
    pub assets: StorageArea,
    pub archived: StorageArea,
}

fn storage_area(
    prefix: &str,
    default_backend: &str,
    media_root: &std::path::Path,
    subdir: &str,
) -> Result<StorageArea, SettingsError> {
    let backend = env(&format!("{prefix}_STORAGE"))
        .unwrap_or_else(|| default_backend.to_string())
        .to_ascii_lowercase();
    if backend != "filesystem" && backend != "s3" {
        return Err(SettingsError::Message(format!(
            "{prefix}_STORAGE must be 'filesystem' or 's3'"
        )));
    }
    let location = env(&format!("{prefix}_LOCATION")).unwrap_or_else(|| {
        if backend == "filesystem" {
            media_root.join(subdir).to_string_lossy().into_owned()
        } else {
            subdir.to_string()
        }
    });
    let s3 =
        |name: &str, default: &str| env(&format!("{prefix}_S3_{name}")).or_else(|| env(default));
    Ok(StorageArea {
        backend,
        location,
        s3_access_key: s3("ACCESS_KEY", "DEFAULT_S3_ACCESS_KEY"),
        s3_secret_key: s3("SECRET_KEY", "DEFAULT_S3_SECRET_KEY"),
        s3_session_token: s3("SESSION_TOKEN", "DEFAULT_S3_SESSION_TOKEN"),
        s3_bucket: s3("BUCKET_NAME", "DEFAULT_S3_BUCKET_NAME"),
        s3_endpoint: s3("ENDPOINT_URL", "DEFAULT_S3_ENDPOINT_URL"),
        s3_region: s3("REGION", "DEFAULT_S3_REGION"),
    })
}

#[derive(Clone, Debug, Default)]
pub struct EmailSettings {
    pub host: Option<String>,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub use_tls: bool,
    pub use_ssl: bool,
    pub timeout: Duration,
    pub from: String,
}

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("invalid value for {0}: {1}")]
    Invalid(&'static str, String),
    #[error("{0}")]
    Message(String),
}

fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn env_bool(name: &'static str, default: bool) -> Result<bool, SettingsError> {
    match env(name) {
        None => Ok(default),
        Some(v) => parse_bool(&v).ok_or(SettingsError::Invalid(name, v)),
    }
}

/// Python `strtobool` semantics.
pub fn parse_bool(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" | "t" | "true" | "on" | "1" => Some(true),
        "n" | "no" | "f" | "false" | "off" | "0" | "" => Some(false),
        _ => None,
    }
}

fn env_csv(name: &str, default: &[&str]) -> Vec<String> {
    match env(name) {
        None => default.iter().map(|s| s.to_string()).collect(),
        Some(v) => v
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
    }
}

/// A positive whole number (`0` and garbage are refused).
fn env_number<T>(name: &'static str, default: T) -> Result<T, SettingsError>
where
    T: std::str::FromStr + PartialOrd + From<u8>,
{
    match env(name) {
        None => Ok(default),
        Some(v) => match v.parse::<T>() {
            Ok(n) if n > T::from(0) => Ok(n),
            _ => Err(SettingsError::Invalid(name, v)),
        },
    }
}

fn env_secs(name: &'static str, default_secs: u64) -> Result<Duration, SettingsError> {
    env_number(name, default_secs).map(Duration::from_secs)
}

/// Describes a `.env` error without the text of the line: it usually holds a secret.
fn dotenv_error(e: &dotenvy::Error) -> String {
    match e {
        dotenvy::Error::LineParse(line, _) => {
            let name = line.split('=').next().unwrap_or("").trim();
            let name = name.strip_prefix("export ").unwrap_or(name).trim();
            // Setting names are upper case; anything else may be part of a value.
            if name.len() <= 64
                && name.starts_with(|c: char| c.is_ascii_uppercase())
                && name
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            {
                format!("the value of {name} cannot be parsed")
            } else {
                "a line cannot be parsed".into()
            }
        }
        dotenvy::Error::Io(e) => e.to_string(),
        other => other.to_string(),
    }
}

/// People write a host as they open it. Browsers name the port apart, so it would match nothing.
fn without_port(host: &str) -> &str {
    match host.rsplit_once(':') {
        // An address of IPv6 has colons of its own, inside brackets.
        Some((name, port))
            if port.parse::<u16>().is_ok() && (name.ends_with(']') || !name.contains(':')) =>
        {
            name
        }
        _ => host,
    }
}

fn database_address(user: &str, password: &str, host: &str, port: &str, name: &str) -> String {
    let [user, password, name] = [user, password, name].map(urlencoding::encode);
    format!("postgres://{user}:{password}@{host}:{port}/{name}")
}

impl Settings {
    /// Load `.env` (if present) and the process environment.
    pub fn from_env() -> Result<Self, SettingsError> {
        // A missing .env is fine; one that cannot be read must not be ignored silently, or the
        // server would start with defaults (wrong database, no encryption keys).
        if let Err(e) = dotenvy::dotenv()
            && !e.not_found()
        {
            return Err(SettingsError::Message(format!(
                ".env could not be read: {}. Values with spaces or double quotes (such as \
                 ENCRYPTION_KEYS from older `axiom keygen` output) must be in single quotes: \
                 ENCRYPTION_KEYS='[...]'",
                dotenv_error(&e)
            )));
        }

        let database_url = match env("DATABASE_URL") {
            Some(u) => u,
            None => {
                let host = env("DATABASE_HOST").unwrap_or_else(|| "localhost".into());
                let port = env("DATABASE_PORT").unwrap_or_else(|| "5432".into());
                let name = env("DATABASE_NAME").unwrap_or_else(|| "axiom".into());
                let user = env("DATABASE_USER").unwrap_or_else(|| "axiom".into());
                let password = env("DATABASE_PASSWORD").unwrap_or_default();
                database_address(&user, &password, &host, &port, &name)
            }
        };
        let bind: SocketAddr = env("BIND_ADDRESS")
            .unwrap_or_else(|| "0.0.0.0:8000".into())
            .parse()
            .map_err(|e: std::net::AddrParseError| {
                SettingsError::Invalid("BIND_ADDRESS", e.to_string())
            })?;
        let media_root = PathBuf::from(env("MEDIA_ROOT").unwrap_or_else(|| "./data".into()));
        let secure = env_bool("SECURE_SSL_REDIRECT", false)?;

        let hosts = env_csv("ALLOWED_HOSTS", &["*"]);
        let mut allowed_hosts: Vec<String> = hosts.iter().map(|h| without_port(h).into()).collect();
        for h in ["localhost", "127.0.0.1", "[::1]"] {
            if !allowed_hosts.iter().any(|x| x == h) {
                allowed_hosts.push(h.to_string());
            }
        }
        let mfa_fido2_rp_id = env("MFA_FIDO2_RP_ID").or_else(|| {
            let configured: Vec<&String> = allowed_hosts
                .iter()
                .filter(|h| !matches!(h.as_str(), "localhost" | "127.0.0.1" | "[::1]"))
                .collect();
            // Security keys belong to one name.
            if configured.len() == 1
                && !configured[0].contains('*')
                && !configured[0].starts_with('.')
            {
                Some(configured[0].clone())
            } else {
                None
            }
        });

        Ok(Self {
            secret_key: env("SECRET_KEY").unwrap_or_else(|| SECRET_KEY_PLACEHOLDER.into()),
            debug: env_bool("DEBUG", false)?,
            allow_insecure_defaults: env_bool("AXIOM_ALLOW_INSECURE_DEFAULTS", false)?,
            bind,
            allowed_hosts,
            secure_cookies: secure,
            use_x_forwarded_host: env_bool("USE_X_FORWARDED_HOST", false)?,
            use_x_forwarded_for: env_bool("USE_X_FORWARDED_FOR", false)?,
            database_url,
            database_pool_max: env_number("DATABASE_POOL_MAX", 8)?,
            redis_url: env("REDIS_URL"),
            frontend_dir: PathBuf::from(env("FRONTEND_DIR").unwrap_or_else(|| "./web/dist".into())),
            plugin_dirs: env_csv("PLUGIN_DIRS", &[])
                .into_iter()
                .map(PathBuf::from)
                .collect(),
            media_root: media_root.clone(),
            session_cookie_age: env_secs("SESSION_COOKIE_AGE", 14 * 3600)?,
            mfa_server_name: env("MFA_SERVER_NAME").unwrap_or_else(|| "AXIOM".into()),
            mfa_fido2_rp_id,
            mfa_max_failed_attempts: 30,
            mfa_login_timeout: Duration::from_secs(5 * 60),
            sensitive_operation_timeout: Duration::from_secs(15 * 60),
            pdf_render_script_path: PathBuf::from(
                env("PDF_RENDER_SCRIPT_PATH")
                    .unwrap_or_else(|| "./web/rendering/dist/bundle.js".into()),
            ),
            pdf_render_concurrency: env_number("PDF_RENDER_CONCURRENCY", 2)?,
            disable_websockets: env_bool("DISABLE_WEBSOCKETS", false)?,
            disable_periodic_tasks: env_bool("DISABLE_PERIODIC_TASKS", false)?,
            update_check_url: env_bool("UPDATE_CHECK", true)?
                .then(|| env("UPDATE_CHECK_URL").unwrap_or_else(|| NEWEST_VERSION.into())),
            image: env("AXIOM_IMAGE"),
            encryption_keys_json: env("ENCRYPTION_KEYS"),
            default_encryption_key_id: env("DEFAULT_ENCRYPTION_KEY_ID"),
            encryption_plaintext_fallback: env_bool("ENCRYPTION_PLAINTEXT_FALLBACK", false)?,
            backup_key: env("BACKUP_KEY"),
            spellcheck_url: env("SPELLCHECK_URL"),
            pdf_sidecar_url: env("PDF_SIDECAR_URL")
                .map(|u| u.trim_end_matches('/').to_string())
                .filter(|u| !u.is_empty()),
            chromium_executable: env("CHROMIUM_EXECUTABLE").unwrap_or_else(|| {
                [
                    "/usr/lib/chromium/chromium",
                    "/usr/bin/chromium",
                    "/usr/bin/chromium-browser",
                    "/usr/bin/google-chrome",
                ]
                .iter()
                .find(|p| std::path::Path::new(p).exists())
                .map(|p| p.to_string())
                .unwrap_or_else(|| "/usr/bin/chromium".into())
            }),
            pdf_rendering_time_limit: env_secs("PDF_RENDERING_TIME_LIMIT", 300)?,
            email: EmailSettings {
                host: env("EMAIL_HOST"),
                port: env_number("EMAIL_PORT", 25)?,
                user: env("EMAIL_HOST_USER").unwrap_or_default(),
                password: env("EMAIL_HOST_PASSWORD").unwrap_or_default(),
                use_tls: env_bool("EMAIL_USE_TLS", false)?,
                use_ssl: env_bool("EMAIL_USE_SSL", false)?,
                timeout: env_secs("EMAIL_TIMEOUT", 10)?,
                from: env("DEFAULT_FROM_EMAIL").unwrap_or_default(),
            },
            instance_tags: env("INSTANCE_TAGS")
                .map(|v| {
                    v.split(';')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_else(|| vec!["on-premise".into()]),
            load_configurations_from_db: env_bool("LOAD_CONFIGURATIONS_FROM_DB", true)?,
            upload_randomize_name: env_bool("UPLOAD_RANDOMIZE_NAME", true)?,
            storage: {
                let default_backend = env("DEFAULT_STORAGE")
                    .or_else(|| env("DEFAULT_FILE_STORAGE"))
                    .unwrap_or_else(|| "filesystem".into());
                StorageAreas {
                    images: storage_area(
                        "UPLOADED_IMAGE",
                        &default_backend,
                        &media_root,
                        "uploadedimages",
                    )?,
                    files: storage_area(
                        "UPLOADED_FILE",
                        &default_backend,
                        &media_root,
                        "uploadedfiles",
                    )?,
                    assets: storage_area(
                        "UPLOADED_ASSET",
                        &default_backend,
                        &media_root,
                        "uploadedassets",
                    )?,
                    archived: storage_area(
                        "ARCHIVED_FILE",
                        &default_backend,
                        &media_root,
                        "archivedfiles",
                    )?,
                }
            },
            import_limits: ImportLimits::from_env()?,
        })
    }

    pub fn secret_key_is_placeholder(&self) -> bool {
        self.secret_key == SECRET_KEY_PLACEHOLDER || self.secret_key.len() < 32
    }

    fn has_encryption_keys(&self) -> bool {
        let none = |json: &str| serde_json::from_str::<[(); 0]>(json).is_ok();
        self.encryption_keys_json
            .as_deref()
            .is_some_and(|k| !none(k))
    }

    pub fn allowed_hosts_wildcard(&self) -> bool {
        self.allowed_hosts.iter().any(|h| h == "*")
    }

    /// Host header allowed? Supports exact names and leading-dot wildcards (`.example.com`).
    pub fn host_allowed(&self, host: &str) -> bool {
        // The address of IPv6 has colons of its own: `[::1]:8000`.
        let end = host.find(']').map_or(0, |at| at + 1);
        let end = host[end..].find(':').map_or(host.len(), |at| end + at);
        let host = host[..end].to_ascii_lowercase();
        self.allowed_hosts.iter().any(|h| {
            let h = h.to_ascii_lowercase();
            h == "*" || h == host || (h.starts_with('.') && (host.ends_with(&h) || host == h[1..]))
        })
    }

    /// Operator-facing warnings (printed by `axiom check` and at startup).
    pub fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.secret_key_is_placeholder() {
            out.push("SECRET_KEY is not configured or too short. Set a random value of at least 50 characters.".into());
        }
        if self.allowed_hosts_wildcard() {
            out.push("ALLOWED_HOSTS is a wildcard. Set it to the hostname of this instance to enable origin checks, FIDO2 and forgot-password.".into());
        }
        if !self.secure_cookies {
            out.push("SECURE_SSL_REDIRECT is off: session cookies are not marked Secure. Enable it behind TLS.".into());
        }
        if !self.has_encryption_keys() {
            out.push(
                "ENCRYPTION_KEYS is empty: report data, files and secrets are stored unencrypted. \
                 Create keys with `axiom keygen`."
                    .into(),
            );
        }
        out
    }

    /// Hard errors that stop the server unless `AXIOM_ALLOW_INSECURE_DEFAULTS=1`.
    pub fn fatal_misconfiguration(&self) -> Option<String> {
        if self.allow_insecure_defaults {
            return None;
        }
        if self.secret_key_is_placeholder() {
            return Some("Refusing to start with the placeholder SECRET_KEY. Set SECRET_KEY or AXIOM_ALLOW_INSECURE_DEFAULTS=1 for development.".into());
        }
        if !self.has_encryption_keys() && !self.encryption_plaintext_fallback {
            return Some("ENCRYPTION_KEYS is empty and ENCRYPTION_PLAINTEXT_FALLBACK is off, so no data could be stored. Create keys with `axiom keygen`, or allow unencrypted storage with ENCRYPTION_PLAINTEXT_FALLBACK=true (not recommended).".into());
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{database_address, dotenv_error, without_port};

    #[test]
    fn dotenv_errors_do_not_show_values() {
        let secret = "c2VjcmV0LWtleS1tYXRlcmlhbC0xMjM0NTY3ODkwYWI=";
        let line = format!(r#"ENCRYPTION_KEYS=[{{"id": "k1", "key": "{secret}"}}]"#);
        let msg = dotenv_error(&dotenvy::Error::LineParse(line, 20));
        assert_eq!(msg, "the value of ENCRYPTION_KEYS cannot be parsed");
        let msg = dotenv_error(&dotenvy::Error::LineParse(secret.to_string(), 3));
        assert!(!msg.contains(secret), "{msg}");
    }

    #[test]
    fn database_passwords_may_have_any_character() {
        let url = database_address("me@work", "a/b#c%d@e:f?g", "db", "5432", "my db");
        assert_eq!(
            url,
            "postgres://me%40work:a%2Fb%23c%25d%40e%3Af%3Fg@db:5432/my%20db"
        );
    }

    #[test]
    fn a_port_does_not_belong_to_the_name_of_a_host() {
        assert_eq!(without_port("server.local:8000"), "server.local");
        assert_eq!(without_port("[::1]:8000"), "[::1]");
        for same in ["*", ".example.com", "server.local", "[::1]", "::1"] {
            assert_eq!(without_port(same), same);
        }
    }
}
