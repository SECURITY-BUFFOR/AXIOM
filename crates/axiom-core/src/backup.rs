//! Full backups and restores (database rows and stored files), encrypted with `BACKUP_KEY`.
//!
//! Plaintext layout: a gzipped tar with `backup.json` (format, creation time, schema version),
//! `db/<table>.jsonl` (one JSON object per row, encrypted columns stay encrypted) and
//! `files/<area>/<key>` (stored objects as kept on disk). Restoring therefore needs the same
//! `ENCRYPTION_KEYS` as the source instance, and the same schema version.
//!
//! Encrypted container: `AXIOMBK1` | 16-byte salt | chunks. The key is PBKDF2-HMAC-SHA256 of
//! `BACKUP_KEY` with the salt. Each chunk is `u32 length | 12-byte nonce | AES-256-GCM ciphertext`
//! of at most 1 MiB plaintext; the associated data binds the chunk number and a final-chunk flag,
//! so reordered, dropped or truncated chunks are detected.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use axiom_db::sqlx::{self, Row};
use futures_util::TryStreamExt;
use rand::RngCore;
use serde_json::{Value, json};
use sha2::Sha256;

use crate::{ApiError, AppContext};

const MAGIC: &[u8] = b"AXIOMBK1";
const CHUNK: usize = 1024 * 1024;
const PBKDF2_ROUNDS: u32 = 210_000;
pub const FORMAT: &str = "axiom-backup/v1";
pub const MIN_KEY_LEN: usize = 20;

fn derive(key: &str, salt: &[u8]) -> Aes256Gcm {
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(key.as_bytes(), salt, PBKDF2_ROUNDS, &mut out);
    let cipher = Aes256Gcm::new_from_slice(&out).expect("32-byte key");
    out.iter_mut().for_each(|b| *b = 0);
    cipher
}

fn aad(counter: u64, last: bool) -> [u8; 9] {
    let mut a = [0u8; 9];
    a[..8].copy_from_slice(&counter.to_be_bytes());
    a[8] = u8::from(last);
    a
}

/// Streaming encryptor; call [`EncryptWriter::finish`] to write the final chunk.
pub struct EncryptWriter<W: Write> {
    inner: W,
    cipher: Aes256Gcm,
    buf: Vec<u8>,
    counter: u64,
}

impl<W: Write> EncryptWriter<W> {
    pub fn new(mut inner: W, key: &str) -> std::io::Result<Self> {
        let mut salt = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut salt);
        inner.write_all(MAGIC)?;
        inner.write_all(&salt)?;
        Ok(Self {
            inner,
            cipher: derive(key, &salt),
            buf: Vec::with_capacity(CHUNK),
            counter: 0,
        })
    }

    fn emit(&mut self, last: bool) -> std::io::Result<()> {
        let mut nonce = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut nonce);
        let ct = self
            .cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &self.buf,
                    aad: &aad(self.counter, last),
                },
            )
            .map_err(|_| std::io::Error::other("encryption failed"))?;
        self.inner
            .write_all(&((ct.len() + 12) as u32).to_be_bytes())?;
        self.inner.write_all(&nonce)?;
        self.inner.write_all(&ct)?;
        self.buf.clear();
        self.counter += 1;
        Ok(())
    }

    pub fn finish(mut self) -> std::io::Result<W> {
        self.emit(true)?;
        self.inner.flush()?;
        Ok(self.inner)
    }
}

impl<W: Write> Write for EncryptWriter<W> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let mut rest = data;
        while !rest.is_empty() {
            let take = (CHUNK - self.buf.len()).min(rest.len());
            self.buf.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if self.buf.len() == CHUNK {
                self.emit(false)?;
            }
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Decrypt a whole backup stream into `out`.
pub fn decrypt_stream(
    mut input: impl Read,
    key: &str,
    mut out: impl Write,
) -> Result<(), ApiError> {
    let bad = || ApiError::validation("Invalid backup file or wrong BACKUP_KEY");
    let mut header = [0u8; 24];
    input.read_exact(&mut header).map_err(|_| bad())?;
    if &header[..8] != MAGIC {
        return Err(bad());
    }
    let cipher = derive(key, &header[8..]);
    let mut counter = 0u64;
    loop {
        let mut len = [0u8; 4];
        input.read_exact(&mut len).map_err(|_| bad())?;
        let len = u32::from_be_bytes(len) as usize;
        if !(12 + 16..=CHUNK + 12 + 16).contains(&len) {
            return Err(bad());
        }
        let mut chunk = vec![0u8; len];
        input.read_exact(&mut chunk).map_err(|_| bad())?;
        let (nonce, ct) = chunk.split_at(12);
        // A chunk is the last one exactly when it decrypts with the final flag.
        let (plain, last) = match cipher.decrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: ct,
                aad: &aad(counter, false),
            },
        ) {
            Ok(p) => (p, false),
            Err(_) => (
                cipher
                    .decrypt(
                        Nonce::from_slice(nonce),
                        Payload {
                            msg: ct,
                            aad: &aad(counter, true),
                        },
                    )
                    .map_err(|_| bad())?,
                true,
            ),
        };
        out.write_all(&plain).map_err(ApiError::internal)?;
        counter += 1;
        if last {
            return Ok(());
        }
    }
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

async fn tables(ctx: &AppContext) -> Result<Vec<String>, ApiError> {
    Ok(sqlx::query_scalar::<_, String>(
        "SELECT table_name::text FROM information_schema.tables WHERE table_schema = 'public' AND table_type = 'BASE TABLE' AND table_name <> '_sqlx_migrations' ORDER BY table_name",
    )
    .fetch_all(&ctx.db.pool)
    .await
    .map_err(axiom_db::DbError::from)?)
}

async fn schema_version(ctx: &AppContext) -> Result<i64, ApiError> {
    Ok(sqlx::query_scalar::<_, Option<i64>>(
        "SELECT max(version) FROM _sqlx_migrations WHERE success",
    )
    .fetch_one(&ctx.db.pool)
    .await
    .map_err(axiom_db::DbError::from)?
    .unwrap_or(0))
}

/// `(area, table, column, condition)` of every stored object.
const FILE_SOURCES: &[(&str, &str, &str, &str)] = &[
    ("images", "stored_files", "storage_key", "kind = 'image'"),
    ("files", "stored_files", "storage_key", "kind = 'file'"),
    ("assets", "stored_files", "storage_key", "kind = 'asset'"),
    ("files", "fieldwork_items", "storage_key", "TRUE"),
    ("archived", "archived_projects", "storage_key", "TRUE"),
];

fn storage<'a>(ctx: &'a AppContext, area: &str) -> &'a axiom_storage::Storage {
    match area {
        "images" => &ctx.storages.images,
        "files" => &ctx.storages.files,
        "assets" => &ctx.storages.assets,
        _ => &ctx.storages.archived,
    }
}

fn tmp_dir() -> Result<PathBuf, ApiError> {
    let d = std::env::temp_dir().join(format!(
        "axiom-backup-{}",
        axiom_crypto::hash::random_hex(8)
    ));
    std::fs::create_dir_all(&d).map_err(ApiError::internal)?;
    Ok(d)
}

/// Write an encrypted backup to `out_path` and log it (`by`: the user, `None` for the command
/// line). Returns the number of rows and files.
pub async fn create(
    ctx: &AppContext,
    out_path: &Path,
    by: Option<uuid::Uuid>,
) -> Result<(usize, usize), ApiError> {
    let key = check_key(ctx, None)?;
    let work = tmp_dir()?;
    let result = create_in(ctx, &key, &work, out_path).await;
    let _ = std::fs::remove_dir_all(&work);
    if let Ok((rows, files)) = &result {
        axiom_db::backups::insert(&ctx.db.pool, "backup", by).await?;
        let details = json!({"rows": rows, "files": files, "command_line": by.is_none()});
        crate::audit::record_by_id(ctx, crate::audit::Event::BackupCreated, by, None, details)
            .await;
    }
    result
}

/// `{configured, last_backup}` for the backup page.
pub async fn status(ctx: &AppContext) -> Result<Value, ApiError> {
    let configured = ctx
        .settings
        .backup_key
        .as_ref()
        .is_some_and(|k| k.len() >= MIN_KEY_LEN);
    Ok(json!({
        "configured": configured,
        "last_backup": axiom_db::backups::latest(&ctx.db.pool, "backup").await?,
    }))
}

async fn create_in(
    ctx: &AppContext,
    key: &str,
    work: &Path,
    out_path: &Path,
) -> Result<(usize, usize), ApiError> {
    let tables = tables(ctx).await?;
    let mut rows_total = 0;
    // Dump rows inside one repeatable-read snapshot so the backup is consistent.
    let mut tx = ctx.db.pool.begin().await.map_err(axiom_db::DbError::from)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await
        .map_err(axiom_db::DbError::from)?;
    for t in &tables {
        let path = work.join(format!("{t}.jsonl"));
        let mut f =
            std::io::BufWriter::new(std::fs::File::create(&path).map_err(ApiError::internal)?);
        let sql = format!("SELECT row_to_json(t)::text FROM \"{t}\" t");
        let mut stream = sqlx::query_scalar::<_, String>(&sql).fetch(&mut *tx);
        while let Some(line) = stream.try_next().await.map_err(axiom_db::DbError::from)? {
            f.write_all(line.as_bytes()).map_err(ApiError::internal)?;
            f.write_all(b"\n").map_err(ApiError::internal)?;
            rows_total += 1;
        }
        f.flush().map_err(ApiError::internal)?;
    }
    let mut file_keys: Vec<(String, String)> = Vec::new();
    for (area, table, col, condition) in FILE_SOURCES {
        let keys: Vec<String> = sqlx::query_scalar(&format!(
            "SELECT DISTINCT \"{col}\" FROM \"{table}\" WHERE \"{col}\" IS NOT NULL AND {condition}"
        ))
        .fetch_all(&mut *tx)
        .await
        .map_err(axiom_db::DbError::from)?;
        file_keys.extend(keys.into_iter().map(|k| (area.to_string(), k)));
    }
    let version = schema_version(ctx).await?;
    tx.commit().await.map_err(axiom_db::DbError::from)?;

    let out = std::fs::File::create(out_path).map_err(ApiError::internal)?;
    let enc = EncryptWriter::new(std::io::BufWriter::new(out), key).map_err(ApiError::internal)?;
    let gz = flate2::write::GzEncoder::new(enc, flate2::Compression::default());
    let mut tar = tar::Builder::new(gz);
    let meta = json!({
        "format": FORMAT,
        "created": chrono::Utc::now(),
        "axiom_version": env!("CARGO_PKG_VERSION"),
        "schema_version": version,
        "tables": tables,
    });
    append_bytes(
        &mut tar,
        "backup.json",
        &serde_json::to_vec_pretty(&meta).map_err(ApiError::internal)?,
    )?;
    for t in &tables {
        tar.append_path_with_name(work.join(format!("{t}.jsonl")), format!("db/{t}.jsonl"))
            .map_err(ApiError::internal)?;
    }
    let mut files = 0;
    for (area, key) in &file_keys {
        match storage(ctx, area).get_raw(key).await {
            Ok(bytes) => {
                append_bytes(&mut tar, &format!("files/{area}/{key}"), &bytes)?;
                files += 1;
            }
            Err(e) => tracing::warn!("backup: stored object {area}/{key} missing: {e}"),
        }
    }
    let gz = tar.into_inner().map_err(ApiError::internal)?;
    let enc = gz.finish().map_err(ApiError::internal)?;
    enc.finish().map_err(ApiError::internal)?;
    Ok((rows_total, files))
}

fn append_bytes<W: Write>(
    tar: &mut tar::Builder<W>,
    name: &str,
    data: &[u8],
) -> Result<(), ApiError> {
    let mut h = tar::Header::new_gnu();
    h.set_size(data.len() as u64);
    h.set_mode(0o600);
    h.set_mtime(chrono::Utc::now().timestamp() as u64);
    h.set_cksum();
    tar.append_data(&mut h, name, data)
        .map_err(ApiError::internal)
}

/// Restore an encrypted backup into this instance, replacing all data.
pub async fn restore(ctx: &AppContext, backup_path: &Path, key: &str) -> Result<Value, ApiError> {
    let work = tmp_dir()?;
    let result = restore_in(ctx, backup_path, key, &work).await;
    let _ = std::fs::remove_dir_all(&work);
    if let Ok(summary) = &result {
        // Written into the restored database, so the log shows when its content came back.
        crate::audit::record(
            ctx,
            crate::audit::Event::BackupRestored,
            None,
            None,
            summary.clone(),
        )
        .await;
    }
    result
}

/// Table name as text, without quoting (for matching `regclass::text`).
fn bare(name: &str) -> String {
    name.trim_matches('"').to_string()
}

async fn restore_in(
    ctx: &AppContext,
    backup_path: &Path,
    key: &str,
    work: &Path,
) -> Result<Value, ApiError> {
    // Decrypt and unpack.
    let plain = work.join("backup.tar.gz");
    {
        let input =
            std::io::BufReader::new(std::fs::File::open(backup_path).map_err(ApiError::internal)?);
        let out =
            std::io::BufWriter::new(std::fs::File::create(&plain).map_err(ApiError::internal)?);
        decrypt_stream(input, key, out)?;
    }
    let dir = work.join("unpacked");
    tar::Archive::new(flate2::read::GzDecoder::new(
        std::fs::File::open(&plain).map_err(ApiError::internal)?,
    ))
    .unpack(&dir)
    .map_err(|_| ApiError::validation("Backup archive is damaged"))?;
    let meta: Value = serde_json::from_slice(
        &std::fs::read(dir.join("backup.json"))
            .map_err(|_| ApiError::validation("Not an AXIOM backup"))?,
    )
    .map_err(|_| ApiError::validation("Not an AXIOM backup"))?;
    if meta["format"] != FORMAT {
        return Err(ApiError::validation("Unsupported backup format"));
    }
    ctx.db.migrate().await?;
    let current = schema_version(ctx).await?;
    if meta["schema_version"].as_i64() != Some(current) {
        return Err(ApiError::validation(format!(
            "Backup schema version {} does not match this instance ({current}); restore with the AXIOM version that created it.",
            meta["schema_version"]
        )));
    }
    let backup_tables: Vec<String> = meta["tables"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t.as_str().map(str::to_string))
        .collect();
    let local: HashSet<String> = tables(ctx).await?.into_iter().collect();
    let tables: Vec<String> = backup_tables
        .into_iter()
        .filter(|t| local.contains(t))
        .collect();

    // Foreign keys: NOT NULL ones order the inserts; nullable ones are filled in afterwards, which
    // also resolves self references and cycles between tables.
    let fks = sqlx::query(
        "SELECT c.conrelid::regclass::text AS tbl, a.attname::text AS col, c.confrelid::regclass::text AS ref, a.attnotnull AS notnull
         FROM pg_constraint c JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = ANY(c.conkey)
         WHERE c.contype = 'f' AND c.connamespace = 'public'::regnamespace",
    )
    .fetch_all(&ctx.db.pool)
    .await
    .map_err(axiom_db::DbError::from)?;
    // Insert order follows foreign keys. References that cannot be ordered (self references and
    // cycles between tables) must be nullable; they are inserted empty and filled in afterwards.
    let mut edges: Vec<(String, String, String, bool)> = Vec::new();
    for r in &fks {
        edges.push((
            bare(&r.get::<String, _>("tbl")),
            r.get("col"),
            bare(&r.get::<String, _>("ref")),
            r.get("notnull"),
        ));
    }
    let mut deferred: HashMap<String, Vec<String>> = HashMap::new();
    let mut active: Vec<(String, String, String, bool)> = Vec::new();
    for e in edges {
        if e.0 == e.2 {
            deferred.entry(e.0.clone()).or_default().push(e.1.clone());
        } else if tables.contains(&e.0) && tables.contains(&e.2) {
            active.push(e);
        }
    }
    let mut order: Vec<String> = Vec::new();
    let mut remaining: Vec<String> = tables.clone();
    while !remaining.is_empty() {
        let before = remaining.len();
        let ready: Vec<String> = remaining
            .iter()
            .filter(|t| {
                active
                    .iter()
                    .filter(|e| &e.0 == *t)
                    .all(|e| order.contains(&e.2))
            })
            .cloned()
            .collect();
        for t in &ready {
            order.push(t.clone());
        }
        remaining.retain(|t| !ready.contains(t));
        if remaining.len() == before {
            // A cycle: break it at a nullable reference between two waiting tables.
            let Some(pos) = active
                .iter()
                .position(|e| !e.3 && remaining.contains(&e.0) && remaining.contains(&e.2))
            else {
                return Err(ApiError::internal(format!(
                    "cannot order tables for restore: {remaining:?}"
                )));
            };
            let e = active.remove(pos);
            deferred.entry(e.0).or_default().push(e.1);
        }
    }

    let mut tx = ctx.db.pool.begin().await.map_err(axiom_db::DbError::from)?;
    for t in &tables {
        sqlx::query(&format!("ALTER TABLE \"{t}\" DISABLE TRIGGER USER"))
            .execute(&mut *tx)
            .await
            .map_err(axiom_db::DbError::from)?;
    }
    let list = tables
        .iter()
        .map(|t| format!("\"{t}\""))
        .collect::<Vec<_>>()
        .join(", ");
    sqlx::query(&format!("TRUNCATE {list} CASCADE"))
        .execute(&mut *tx)
        .await
        .map_err(axiom_db::DbError::from)?;
    let mut rows = 0usize;
    for t in &order {
        let cols = deferred.get(t).cloned().unwrap_or_default();
        let path = dir.join(format!("db/{t}.jsonl"));
        let Ok(f) = std::fs::File::open(&path) else {
            continue;
        };
        let mut batch: Vec<Value> = Vec::new();
        for line in BufReader::new(f).lines() {
            let line = line.map_err(ApiError::internal)?;
            if line.trim().is_empty() {
                continue;
            }
            let mut v: Value = serde_json::from_str(&line)
                .map_err(|_| ApiError::validation("Backup archive is damaged"))?;
            if !cols.is_empty()
                && let Some(o) = v.as_object_mut()
            {
                for c in &cols {
                    o.insert(c.clone(), Value::Null);
                }
            }
            batch.push(v);
            if batch.len() >= 500 {
                insert_batch(&mut tx, t, &batch).await?;
                rows += batch.len();
                batch.clear();
            }
        }
        if !batch.is_empty() {
            insert_batch(&mut tx, t, &batch).await?;
            rows += batch.len();
        }
    }
    // Second pass, once every table is loaded: references that were left empty above.
    for t in &order {
        let Some(cols) = deferred.get(t) else {
            continue;
        };
        let Ok(f) = std::fs::File::open(dir.join(format!("db/{t}.jsonl"))) else {
            continue;
        };
        let set = cols
            .iter()
            .map(|c| format!("\"{c}\" = r.\"{c}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let mut batch: Vec<Value> = Vec::new();
        let lines: Vec<String> = BufReader::new(f)
            .lines()
            .collect::<Result<_, _>>()
            .map_err(ApiError::internal)?;
        for (i, line) in lines.iter().enumerate() {
            if !line.trim().is_empty() {
                batch.push(
                    serde_json::from_str(line)
                        .map_err(|_| ApiError::validation("Backup archive is damaged"))?,
                );
            }
            if batch.len() >= 500 || (i + 1 == lines.len() && !batch.is_empty()) {
                sqlx::query(&format!("UPDATE \"{t}\" SET {set} FROM jsonb_populate_recordset(NULL::\"{t}\", $1::jsonb) r WHERE \"{t}\".id = r.id"))
                    .bind(Value::Array(std::mem::take(&mut batch)))
                    .execute(&mut *tx)
                    .await
                    .map_err(axiom_db::DbError::from)?;
            }
        }
    }
    // Sequences behind serial columns continue after the restored ids.
    let seqs = sqlx::query(
        "SELECT s.relname::text AS seq, t.relname::text AS tbl, a.attname::text AS col FROM pg_class s
         JOIN pg_depend d ON d.objid = s.oid JOIN pg_class t ON t.oid = d.refobjid
         JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = d.refobjsubid
         WHERE s.relkind = 'S' AND s.relnamespace = 'public'::regnamespace",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(axiom_db::DbError::from)?;
    for s in seqs {
        let (seq, tbl, col): (String, String, String) = (s.get("seq"), s.get("tbl"), s.get("col"));
        sqlx::query(&format!("SELECT setval('\"{seq}\"', COALESCE((SELECT max(\"{col}\") FROM \"{tbl}\"), 0) + 1, false)"))
            .execute(&mut *tx)
            .await
            .map_err(axiom_db::DbError::from)?;
    }
    // Deferred foreign keys (a project and its design copy) are checked now: tables with
    // pending checks cannot be altered.
    sqlx::query("SET CONSTRAINTS ALL IMMEDIATE")
        .execute(&mut *tx)
        .await
        .map_err(axiom_db::DbError::from)?;
    for t in &tables {
        sqlx::query(&format!("ALTER TABLE \"{t}\" ENABLE TRIGGER USER"))
            .execute(&mut *tx)
            .await
            .map_err(axiom_db::DbError::from)?;
    }
    tx.commit().await.map_err(axiom_db::DbError::from)?;

    // Stored objects.
    let mut files = 0;
    let files_dir = dir.join("files");
    for area in ["images", "files", "assets", "archived"] {
        let root = files_dir.join(area);
        // Keys may contain `/` (sharded names): walk the tree, the relative path is the key.
        let mut stack = vec![root.clone()];
        while let Some(d) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&d) else {
                continue;
            };
            for e in entries.flatten() {
                let path = e.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let key = path
                    .strip_prefix(&root)
                    .map_err(ApiError::internal)?
                    .to_string_lossy()
                    .replace('\\', "/");
                let data = std::fs::read(&path).map_err(ApiError::internal)?;
                storage(ctx, area)
                    .put_raw(&key, data.into())
                    .await
                    .map_err(ApiError::internal)?;
                files += 1;
            }
        }
    }
    axiom_db::backups::insert(&ctx.db.pool, "restore", None).await?;
    Ok(json!({"rows": rows, "files": files, "created": meta["created"]}))
}

async fn insert_batch(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    table: &str,
    rows: &[Value],
) -> Result<(), ApiError> {
    sqlx::query(&format!("INSERT INTO \"{table}\" SELECT * FROM jsonb_populate_recordset(NULL::\"{table}\", $1::jsonb)"))
        .bind(Value::Array(rows.to_vec()))
        .execute(&mut **tx)
        .await
        .map_err(axiom_db::DbError::from)?;
    Ok(())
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
    if last.is_some_and(|d| d > chrono::Utc::now() - chrono::Duration::days(BACKUP_MISSING_DAYS)) {
        return Ok("recent backup exists".into());
    }
    let ids: Vec<uuid::Uuid> =
        sqlx::query_scalar("SELECT id FROM users WHERE is_superuser AND is_active")
            .fetch_all(&ctx.db.pool)
            .await
            .map_err(axiom_db::DbError::from)?;
    crate::notifications::notify(
        ctx,
        &ids,
        "backup_missing",
        None,
        Some(chrono::Utc::now() + chrono::Duration::days(BACKUP_REMINDER_DAYS)),
        &crate::notifications::Message {
            title: "No recent backup".into(),
            text: format!("No backup was created in the last {BACKUP_MISSING_DAYS} days."),
            link_url: Some("/admin/backup".into()),
        },
    )
    .await?;
    Ok(format!("{} superusers notified", ids.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunked_encryption_roundtrip_and_tamper_detection() {
        let data: Vec<u8> = (0..(CHUNK * 2 + 123)).map(|i| (i % 251) as u8).collect();
        let mut w = EncryptWriter::new(Vec::new(), "a-backup-key-of-sufficient-length").unwrap();
        w.write_all(&data).unwrap();
        let enc = w.finish().unwrap();
        let mut out = Vec::new();
        decrypt_stream(&enc[..], "a-backup-key-of-sufficient-length", &mut out).unwrap();
        assert_eq!(out, data);
        assert!(decrypt_stream(&enc[..], "wrong-key-wrong-key-wrong", &mut Vec::new()).is_err());
        // Truncation (dropping the final chunk) is detected.
        let first_len = u32::from_be_bytes(enc[24..28].try_into().unwrap()) as usize;
        assert!(
            decrypt_stream(
                &enc[..24 + 4 + first_len],
                "a-backup-key-of-sufficient-length",
                &mut Vec::new()
            )
            .is_err()
        );
        let mut flipped = enc.clone();
        let last = flipped.len() - 1;
        flipped[last] ^= 1;
        assert!(
            decrypt_stream(
                &flipped[..],
                "a-backup-key-of-sufficient-length",
                &mut Vec::new()
            )
            .is_err()
        );
    }
}
