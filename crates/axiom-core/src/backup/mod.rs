//! Full backups and restores: database rows and stored files, encrypted with `BACKUP_KEY`.
//!
//! Inside is a gzipped tar with `backup.json` (format, time, version of AXIOM and of the schema),
//! `db/<table>.jsonl` (one JSON object per row; sealed columns stay sealed) and
//! `files/<area>/<key>` (stored files as they are in the storage). So a restore needs the same
//! `ENCRYPTION_KEYS`. Around it is the encrypted [`container`].

mod container;
mod restore;

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use axiom_db::sqlx::{self, PgConnection};
use axiom_storage::StorageError;
use futures_util::TryStreamExt;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::audit::{self, Event};
use crate::{ApiError, AppContext};

pub use container::EncryptWriter;
pub use restore::restore;

pub const FORMAT: &str = "axiom-backup/v1";
pub const MIN_KEY_LEN: usize = 20;

fn db(e: sqlx::Error) -> ApiError {
    axiom_db::DbError::from(e).into()
}

pub fn check_key(ctx: &AppContext, given: Option<&str>) -> Result<String, ApiError> {
    let Some(configured) = ctx
        .settings
        .backup_key
        .clone()
        .filter(|k| k.len() >= MIN_KEY_LEN)
    else {
        return Err(ApiError::validation(format!(
            "BACKUP_KEY is not configured (at least {MIN_KEY_LEN} characters)."
        )));
    };
    if let Some(g) = given
        && !axiom_crypto::hash::constant_time_eq(g.as_bytes(), configured.as_bytes())
    {
        return Err(ApiError::validation("Invalid backup key"));
    }
    Ok(configured)
}

// ---- a private place for files in the making ----

const WORK_PREFIX: &str = "axiom-backup-";

/// A temporary folder that nobody else on the machine can read. It goes away with this value,
/// also when whoever asked for the backup does not wait for it.
pub struct WorkDir(PathBuf);

impl WorkDir {
    pub fn new() -> Result<Self, ApiError> {
        let temporary = std::env::temp_dir();
        remove_abandoned(&temporary);
        let path = temporary.join(format!(
            "{WORK_PREFIX}{}",
            axiom_crypto::hash::random_hex(8)
        ));
        let mut folder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
        folder.create(&path).map_err(ApiError::internal)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            tracing::error!("{} not removed: {e}", self.0.display());
        }
    }
}

/// What a crash left behind more than a day ago: its content is readable.
fn remove_abandoned(temporary: &Path) {
    let day = Duration::from_secs(86_400);
    for entry in std::fs::read_dir(temporary).into_iter().flatten().flatten() {
        let ours = entry.file_name().to_string_lossy().starts_with(WORK_PREFIX);
        let age = entry.metadata().and_then(|m| m.modified()).map(|t| {
            SystemTime::now()
                .duration_since(t)
                .unwrap_or(Duration::ZERO)
        });
        if ours && age.is_ok_and(|age| age > day) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

// ---- making a backup ----

/// Where the database mentions stored files.
#[derive(Clone, Copy)]
struct Source {
    area: &'static str,
    table: &'static str,
    condition: &'static str,
}

const fn source(area: &'static str, table: &'static str, condition: &'static str) -> Source {
    Source {
        area,
        table,
        condition,
    }
}

const SOURCES: [Source; 5] = [
    source("images", "stored_files", "kind = 'image'"),
    source("files", "stored_files", "kind = 'file'"),
    source("assets", "stored_files", "kind = 'asset'"),
    source("files", "fieldwork_items", "storage_key IS NOT NULL"),
    source("archived", "archived_projects", "true"),
];

impl Source {
    async fn keys(&self, conn: &mut PgConnection) -> Result<Vec<String>, ApiError> {
        sqlx::query_scalar(&format!(
            "SELECT DISTINCT storage_key FROM {} WHERE {}",
            self.table, self.condition
        ))
        .fetch_all(conn)
        .await
        .map_err(db)
    }

    async fn still_has(&self, ctx: &AppContext, key: &str) -> Result<bool, ApiError> {
        sqlx::query_scalar(&format!(
            "SELECT EXISTS (SELECT 1 FROM {} WHERE storage_key = $1)",
            self.table
        ))
        .bind(key)
        .fetch_one(&ctx.db.pool)
        .await
        .map_err(db)
    }
}

fn storage<'a>(ctx: &'a AppContext, area: &str) -> &'a axiom_storage::Storage {
    match area {
        "images" => &ctx.storages.images,
        "files" => &ctx.storages.files,
        "assets" => &ctx.storages.assets,
        _ => &ctx.storages.archived,
    }
}

async fn tables(conn: &mut PgConnection) -> Result<Vec<String>, ApiError> {
    sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables WHERE table_schema = 'public' \
         AND table_type = 'BASE TABLE' AND table_name <> '_sqlx_migrations' ORDER BY table_name",
    )
    .fetch_all(conn)
    .await
    .map_err(db)
}

/// The rows of a backup, waiting to be packed, and which files belong to them.
struct Dump {
    folder: WorkDir,
    meta: Vec<u8>,
    tables: Vec<String>,
    files: Vec<(Source, String)>,
    rows: usize,
}

/// Reads all rows in one snapshot, so the backup fits together.
async fn dump(ctx: &AppContext) -> Result<Dump, ApiError> {
    let folder = WorkDir::new()?;
    let mut tx = ctx.db.pool.begin().await.map_err(db)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    let tables = tables(&mut tx).await?;
    let mut rows = 0;
    for t in &tables {
        let path = folder.path().join(format!("{t}.jsonl"));
        let mut out = BufWriter::new(File::create(&path).map_err(ApiError::internal)?);
        let sql = format!("SELECT row_to_json(t)::text FROM \"{t}\" t");
        let mut lines = sqlx::query_scalar::<_, String>(&sql).fetch(&mut *tx);
        while let Some(line) = lines.try_next().await.map_err(db)? {
            writeln!(out, "{line}").map_err(ApiError::internal)?;
            rows += 1;
        }
        out.flush().map_err(ApiError::internal)?;
    }
    let mut files = Vec::new();
    for source in SOURCES {
        let keys = source.keys(&mut tx).await?;
        files.extend(keys.into_iter().map(|key| (source, key)));
    }
    let schema: Option<i64> =
        sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations WHERE success")
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
    tx.commit().await.map_err(db)?;
    let meta = json!({
        "format": FORMAT,
        "created": chrono::Utc::now(),
        "axiom_version": env!("CARGO_PKG_VERSION"),
        "schema_version": schema.unwrap_or(0),
        "tables": tables,
    });
    Ok(Dump {
        folder,
        meta: serde_json::to_vec_pretty(&meta).map_err(ApiError::internal)?,
        tables,
        files,
        rows,
    })
}

fn append(tar: &mut tar::Builder<impl Write>, name: &str, data: &[u8]) -> io::Result<()> {
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o600);
    header.set_mtime(chrono::Utc::now().timestamp() as u64);
    tar.append_data(&mut header, name, data)
}

/// Compresses and encrypts everything; the files come through the channel.
fn pack(
    dump: &Dump,
    mut files: mpsc::Receiver<(String, impl AsRef<[u8]>)>,
    out: File,
    key: &str,
) -> io::Result<()> {
    let encrypted = EncryptWriter::new(BufWriter::new(out), key)?;
    let zipped = flate2::write::GzEncoder::new(encrypted, flate2::Compression::default());
    let mut tar = tar::Builder::new(zipped);
    append(&mut tar, "backup.json", &dump.meta)?;
    for t in &dump.tables {
        let name = format!("{t}.jsonl");
        tar.append_path_with_name(dump.folder.path().join(&name), format!("db/{name}"))?;
    }
    while let Some((name, content)) = files.blocking_recv() {
        append(&mut tar, &name, content.as_ref())?;
    }
    let out = tar.into_inner()?.finish()?.finish()?;
    out.into_inner().map_err(io::Error::from)?.sync_all()
}

/// What a backup contains.
#[derive(Clone, Copy, Debug, Default)]
pub struct Made {
    pub rows: usize,
    pub files: usize,
    /// Files that the database mentions and the storage does not have.
    pub missing: usize,
}

async fn write(ctx: &AppContext, out: File, key: String) -> Result<Made, ApiError> {
    let mut dump = dump(ctx).await?;
    let files = std::mem::take(&mut dump.files);
    let mut made = Made {
        rows: dump.rows,
        ..Made::default()
    };
    let (send, receive) = mpsc::channel(2);
    // Compressing and encrypting takes a while and must not hold up the server.
    let packing = tokio::task::spawn_blocking(move || pack(&dump, receive, out, &key));
    for (source, key) in files {
        let content = match storage(ctx, source.area).get_raw(&key).await {
            Ok(content) => content,
            Err(StorageError::NotFound) => {
                // It may have been deleted since the rows were read.
                if source.still_has(ctx, &key).await? {
                    tracing::error!("backup: {}/{key} is not in the storage", source.area);
                    made.missing += 1;
                }
                continue;
            }
            Err(e) => return Err(ApiError::internal(e)),
        };
        let name = format!("files/{}/{key}", source.area);
        if send.send((name, content)).await.is_err() {
            break; // Packing failed; the reason comes below.
        }
        made.files += 1;
    }
    drop(send);
    packing
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?;
    Ok(made)
}

/// The new file while it is not complete.
struct Part(PathBuf);

impl Drop for Part {
    fn drop(&mut self) {
        // Nothing is there any more when it got its final name.
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Writes an encrypted backup to `out_path` and logs it (`by`: the user, `None` for the command
/// line). A file that is there already is only replaced by a complete backup.
pub async fn create(ctx: &AppContext, out_path: &Path, by: Option<Uuid>) -> Result<Made, ApiError> {
    let key = check_key(ctx, None)?;
    let mut name = out_path.as_os_str().to_owned();
    name.push(".part");
    let part = Part(name.into());
    let mut options = File::options();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let out = options.open(&part.0).map_err(|e| {
        ApiError::validation(format!("Cannot write to {}: {e}", out_path.display()))
    })?;
    let made = write(ctx, out, key).await?;
    std::fs::rename(&part.0, out_path).map_err(ApiError::internal)?;

    axiom_db::backups::insert(&ctx.db.pool, "backup", by, made.missing as i32).await?;
    let details = json!({
        "rows": made.rows,
        "files": made.files,
        "missing_files": made.missing,
        "command_line": by.is_none(),
    });
    audit::record_by_id(ctx, Event::BackupCreated, by, None, details).await;
    if made.missing > 0 {
        let text = format!(
            "The last backup is incomplete: {} of {} stored files are not in the storage. The \
             server's log names them; an older backup may still have them.",
            made.missing,
            made.missing + made.files
        );
        let title = "Stored files are missing";
        tell_superusers(ctx, "files_missing", title, text, 1).await?;
    }
    Ok(made)
}

/// `{configured, last_backup, missing_files}` for the backup page.
pub async fn status(ctx: &AppContext) -> Result<Value, ApiError> {
    let configured = check_key(ctx, None).is_ok();
    let last = axiom_db::backups::latest(&ctx.db.pool, "backup").await?;
    Ok(json!({
        "configured": configured,
        "last_backup": last.as_ref().map(|b| b.created),
        "missing_files": last.map_or(0, |b| b.missing_files),
    }))
}

/// Notifies every active superuser, with a link to the backup page. Returns how many.
async fn tell_superusers(
    ctx: &AppContext,
    kind: &str,
    title: &str,
    text: String,
    visible_days: i64,
) -> Result<usize, ApiError> {
    let ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM users WHERE is_superuser AND is_active")
            .fetch_all(&ctx.db.pool)
            .await
            .map_err(db)?;
    crate::notifications::notify(
        ctx,
        &ids,
        kind,
        None,
        Some(chrono::Utc::now() + chrono::Duration::days(visible_days)),
        &crate::notifications::Message {
            title: title.into(),
            text,
            link_url: Some("/admin/backup".into()),
        },
    )
    .await;
    Ok(ids.len())
}

/// A backup older than this many days is "missing".
pub const BACKUP_MISSING_DAYS: i64 = 30;
/// The reminder is repeated (and stays visible) this often while backups are missing.
pub const BACKUP_REMINDER_DAYS: i64 = 7;

/// Remind superusers when no backup was made for 30 days (only when backups are configured).
pub async fn notify_if_missing(ctx: &AppContext) -> Result<String, ApiError> {
    if ctx.settings.backup_key.is_none() {
        return Ok("backups not configured".into());
    }
    let last = axiom_db::backups::latest(&ctx.db.pool, "backup").await?;
    let oldest = chrono::Utc::now() - chrono::Duration::days(BACKUP_MISSING_DAYS);
    if last.is_some_and(|b| b.created > oldest) {
        return Ok("recent backup exists".into());
    }
    let text = format!("No backup was created in the last {BACKUP_MISSING_DAYS} days.");
    let title = "No recent backup";
    let told = tell_superusers(ctx, "backup_missing", title, text, BACKUP_REMINDER_DAYS).await?;
    Ok(format!("{told} superusers notified"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn files_in_the_making_are_private_and_go_away() {
        use std::os::unix::fs::PermissionsExt;
        let folder = WorkDir::new().unwrap();
        let path = folder.path().to_path_buf();
        std::fs::write(path.join("users.jsonl"), b"{}").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        drop(folder);
        assert!(!path.exists());
    }
}
