//! Restoring a backup: the whole database and every stored file are replaced.
//!
//! Everything that can be checked is checked first. Then the files are stored, whose names
//! disturb nothing, and then the database is replaced in one transaction. Its tables are made
//! anew as they were in the version that made the backup, filled, and brought up to date. So it
//! does not matter which version the backup comes from, unless it is a newer one, and which
//! version used the database before.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use axiom_db::Cipher;
use axiom_db::sqlx::{self, PgConnection, Row};
use serde_json::{Value, json};

use super::container::decrypt_stream;
use super::{FORMAT, SOURCES, WorkDir, db, storage, tables};
use crate::audit::{self, Event};
use crate::{ApiError, AppContext};

fn damaged() -> ApiError {
    ApiError::validation("Backup archive is damaged")
}

/// Area and key of a stored file.
type StoredFile = (String, String);

/// A backup that was decrypted, unpacked and checked.
struct Unpacked {
    folder: WorkDir,
    created: Value,
    schema_version: i64,
    tables: Vec<String>,
    files: Vec<StoredFile>,
}

impl Unpacked {
    fn table(&self, name: &str) -> PathBuf {
        self.folder.path().join(format!("db/{name}.jsonl"))
    }

    fn file(&self, (area, key): &StoredFile) -> PathBuf {
        self.folder.path().join("files").join(area).join(key)
    }
}

fn unpack(path: &Path, key: &str) -> Result<Unpacked, ApiError> {
    let input = File::open(path)
        .map_err(|e| ApiError::validation(format!("Cannot read {}: {e}", path.display())))?;
    let folder = WorkDir::new()?;
    let plain = folder.path().join("backup.tar.gz");
    let mut out = BufWriter::new(File::create(&plain).map_err(ApiError::internal)?);
    decrypt_stream(BufReader::new(input), key, &mut out)?;
    out.flush().map_err(ApiError::internal)?;
    let zipped = BufReader::new(File::open(&plain).map_err(ApiError::internal)?);
    tar::Archive::new(flate2::read::GzDecoder::new(zipped))
        .unpack(folder.path())
        .map_err(|e| ApiError::validation(format!("Cannot unpack the backup: {e}")))?;
    let _ = std::fs::remove_file(&plain);

    let not_ours = || ApiError::validation("Not an AXIOM backup");
    let meta = std::fs::read(folder.path().join("backup.json")).map_err(|_| not_ours())?;
    let meta: Value = serde_json::from_slice(&meta).map_err(|_| not_ours())?;
    if meta["format"] != FORMAT {
        return Err(ApiError::validation("Unsupported backup format"));
    }
    let schema_version = meta["schema_version"].as_i64().ok_or_else(damaged)?;
    if schema_version > axiom_db::newest_migration() {
        let version = meta["axiom_version"].as_str().unwrap_or("of the server");
        return Err(ApiError::validation(format!(
            "This backup comes from a newer version. Install AXIOM {version} or later first."
        )));
    }
    let mut files = Vec::new();
    for area in SOURCES.iter().map(|s| s.area).collect::<BTreeSet<_>>() {
        let root = folder.path().join("files").join(area);
        list(&root, &root, area, &mut files).map_err(ApiError::internal)?;
    }
    Ok(Unpacked {
        created: meta["created"].clone(),
        schema_version,
        tables: serde_json::from_value(meta["tables"].clone()).map_err(|_| damaged())?,
        files,
        folder,
    })
}

/// Keys may contain `/`: the path below the folder of the area is the key.
fn list(root: &Path, folder: &Path, area: &str, found: &mut Vec<StoredFile>) -> io::Result<()> {
    if !folder.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() {
            list(root, &path, area, found)?;
        } else if let Ok(key) = path.strip_prefix(root) {
            found.push((area.to_string(), key.to_string_lossy().into_owned()));
        }
    }
    Ok(())
}

// ---- the encryption keys ----

/// Tries every encryption key that something in the backup is sealed with, once.
struct KeyCheck<'a> {
    cipher: &'a Cipher,
    tried: HashSet<String>,
    unusable: BTreeSet<String>,
}

impl KeyCheck<'_> {
    /// `start` is as much of `sealed` as its header can take.
    fn look_at(&mut self, start: &[u8], sealed: impl FnOnce() -> Option<Vec<u8>>) {
        let id = match axiom_crypto::container::inspect(start) {
            Ok(Some(header)) => header.key_id,
            _ => return,
        };
        if self.tried.insert(id.clone())
            && !sealed().is_some_and(|s| self.cipher.dec_bytes(&s).is_ok())
        {
            self.unusable.insert(id);
        }
    }

    /// Sealed columns are `\x…` in the rows.
    fn look_at_row(&mut self, row: &Value) {
        let texts = row.as_object().into_iter().flatten();
        for digits in texts.filter_map(|(_, v)| v.as_str()?.strip_prefix("\\x")) {
            let bytes = digits.as_bytes();
            let start = &bytes[..bytes.len().min(2 * START)];
            if let Some(start) = from_hex(start) {
                self.look_at(&start, || from_hex(bytes));
            }
        }
    }
}

/// Enough of a sealed value to see which key it needs.
const START: usize = 4096;

fn from_hex(digits: &[u8]) -> Option<Vec<u8>> {
    let digit = |c: u8| char::from(c).to_digit(16);
    digits
        .chunks(2)
        .map(|c| Some((digit(c[0])? * 16 + digit(*c.get(1)?)?) as u8))
        .collect()
}

/// Everything in the backup can be read with the keys of this server.
fn check_encryption_keys(cipher: &Cipher, unpacked: &Unpacked) -> Result<(), ApiError> {
    let mut check = KeyCheck {
        cipher,
        tried: HashSet::new(),
        unusable: BTreeSet::new(),
    };
    for table in &unpacked.tables {
        let mut rows = Rows::open(&unpacked.table(table))?;
        loop {
            let some = rows.next()?;
            if some.is_empty() {
                break;
            }
            some.iter().for_each(|row| check.look_at_row(row));
        }
    }
    for file in &unpacked.files {
        let path = unpacked.file(file);
        let mut start = Vec::new();
        File::open(&path)
            .and_then(|f| f.take(START as u64).read_to_end(&mut start))
            .map_err(ApiError::internal)?;
        check.look_at(&start, || std::fs::read(&path).ok());
    }
    if check.unusable.is_empty() {
        return Ok(());
    }
    let ids: Vec<String> = check.unusable.into_iter().collect();
    Err(ApiError::validation(format!(
        "This backup was made with other encryption keys, and nothing was changed. Put the \
         ENCRYPTION_KEYS of the old server into app.env first. Missing or different here: {}",
        ids.join(", ")
    )))
}

// ---- replacing everything ----

/// Replaces all data of this installation by a backup. When anything fails, the old data stays.
pub async fn restore(ctx: &AppContext, path: &Path, key: &str) -> Result<Value, ApiError> {
    let (path, key, cipher) = (path.to_path_buf(), key.to_string(), ctx.cipher.clone());
    let unpacked = tokio::task::spawn_blocking(move || {
        let unpacked = unpack(&path, &key)?;
        check_encryption_keys(&cipher, &unpacked)?;
        Ok::<_, ApiError>(unpacked)
    })
    .await
    .map_err(ApiError::internal)??;

    let mut added = Vec::new();
    let loaded = match store_files(ctx, &unpacked, &mut added).await {
        Ok(()) => load(ctx, &unpacked).await,
        Err(e) => Err(e),
    };
    let loaded = match loaded {
        Ok(loaded) => loaded,
        Err(e) => {
            remove_files(ctx, &added).await;
            return Err(e);
        }
    };
    remove_files(ctx, &loaded.gone).await;
    ctx.lookup.forget().await;
    let summary = json!({
        "rows": loaded.rows,
        "files": unpacked.files.len(),
        "missing_files": loaded.missing,
        "created": unpacked.created,
    });
    axiom_db::backups::insert(&ctx.db.pool, "restore", None, loaded.missing as i32).await?;
    // Written into the restored database, so the log shows when its content came back.
    audit::record(ctx, Event::BackupRestored, None, None, summary.clone()).await;
    Ok(summary)
}

/// Stores the files and notes which ones are new.
async fn store_files(
    ctx: &AppContext,
    unpacked: &Unpacked,
    added: &mut Vec<StoredFile>,
) -> Result<(), ApiError> {
    for file in &unpacked.files {
        let content = tokio::fs::read(unpacked.file(file))
            .await
            .map_err(ApiError::internal)?;
        let (storage, key) = (storage(ctx, &file.0), &file.1);
        if !storage.exists(key).await.map_err(ApiError::internal)? {
            added.push(file.clone());
        }
        storage
            .put_raw(key, content.into())
            .await
            .map_err(ApiError::internal)?;
    }
    Ok(())
}

async fn remove_files(ctx: &AppContext, files: &[StoredFile]) {
    for (area, key) in files {
        if let Err(e) = storage(ctx, area).delete(key).await {
            tracing::warn!("restore: {area}/{key} not removed: {e}");
        }
    }
}

struct Loaded {
    rows: usize,
    /// Files that the restored data mentions and nobody has.
    missing: usize,
    /// Files of the replaced data.
    gone: Vec<StoredFile>,
}

async fn stored_files(
    conn: &mut PgConnection,
    tables: &[String],
) -> Result<HashSet<StoredFile>, ApiError> {
    let mut all = HashSet::new();
    for source in SOURCES {
        if tables.iter().any(|t| t == source.table) {
            let keys = source.keys(conn).await?;
            all.extend(keys.into_iter().map(|key| (source.area.to_string(), key)));
        }
    }
    Ok(all)
}

async fn load(ctx: &AppContext, unpacked: &Unpacked) -> Result<Loaded, ApiError> {
    let mut tx = ctx.db.pool.begin().await.map_err(db)?;
    let before = tables(&mut tx).await?;
    let old_files = stored_files(&mut tx, &before).await?;
    drop_tables(&mut tx).await?;
    axiom_db::migrate_on(&mut tx, unpacked.schema_version).await?;
    let rows = load_tables(&mut tx, unpacked).await?;
    axiom_db::migrate_on(&mut tx, i64::MAX).await?;
    let now = tables(&mut tx).await?;
    let new_files = stored_files(&mut tx, &now).await?;
    tx.commit().await.map_err(db)?;

    let there: HashSet<&StoredFile> = unpacked.files.iter().collect();
    Ok(Loaded {
        rows,
        missing: new_files.iter().filter(|f| !there.contains(f)).count(),
        gone: old_files.difference(&new_files).cloned().collect(),
    })
}

/// Removes every table, except those of extensions of PostgreSQL.
async fn drop_tables(conn: &mut PgConnection) -> Result<(), ApiError> {
    let all: Option<String> = sqlx::query_scalar(
        "SELECT string_agg(format('%I', c.relname), ', ') FROM pg_class c \
         WHERE c.relkind IN ('r', 'p') AND c.relnamespace = 'public'::regnamespace \
         AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = c.oid AND d.deptype = 'e')",
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(db)?;
    if let Some(all) = all {
        sqlx::query(&format!("DROP TABLE {all} CASCADE"))
            .execute(conn)
            .await
            .map_err(db)?;
    }
    Ok(())
}

/// A column that refers to another table.
struct Reference {
    table: String,
    column: String,
    to: String,
    required: bool,
}

/// Columns by table.
type Columns = HashMap<String, Vec<String>>;

/// Order in which tables can be filled, and the columns that must stay empty at first because
/// tables refer to each other in a circle (or to themselves).
fn load_order(
    tables: &[String],
    references: Vec<Reference>,
) -> Result<(Vec<String>, Columns), ApiError> {
    let mut later = Columns::new();
    let (own, mut open): (Vec<_>, Vec<_>) = references.into_iter().partition(|r| r.table == r.to);
    for r in own {
        later.entry(r.table).or_default().push(r.column);
    }
    let mut order: Vec<String> = Vec::new();
    let mut waiting: Vec<String> = tables.to_vec();
    while !waiting.is_empty() {
        let (blocked, ready): (Vec<_>, Vec<_>) = waiting
            .into_iter()
            .partition(|t| open.iter().any(|r| r.table == *t && !order.contains(&r.to)));
        if ready.is_empty() {
            let optional = open
                .iter()
                .position(|r| !r.required && blocked.contains(&r.table) && blocked.contains(&r.to));
            let Some(at) = optional else {
                return Err(ApiError::internal(format!(
                    "no order to restore these tables: {blocked:?}"
                )));
            };
            let r = open.remove(at);
            later.entry(r.table).or_default().push(r.column);
        }
        order.extend(ready);
        waiting = blocked;
    }
    Ok((order, later))
}

async fn references(conn: &mut PgConnection) -> Result<Vec<Reference>, ApiError> {
    let rows = sqlx::query(
        "SELECT t.relname::text AS tbl, a.attname::text AS col, r.relname::text AS ref, \
                a.attnotnull AS required \
         FROM pg_constraint c JOIN pg_class t ON t.oid = c.conrelid \
         JOIN pg_class r ON r.oid = c.confrelid \
         JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = ANY(c.conkey) \
         WHERE c.contype = 'f' AND c.connamespace = 'public'::regnamespace",
    )
    .fetch_all(conn)
    .await
    .map_err(db)?;
    Ok(rows
        .iter()
        .map(|r| Reference {
            table: r.get("tbl"),
            column: r.get("col"),
            to: r.get("ref"),
            required: r.get("required"),
        })
        .collect())
}

/// Reads the rows of one table in portions.
struct Rows(io::Lines<BufReader<File>>);

/// PostgreSQL takes at most 256 MB in one value.
const PORTION: usize = 8 * 1024 * 1024;

impl Rows {
    fn open(path: &Path) -> Result<Self, ApiError> {
        let file = File::open(path).map_err(|_| damaged())?;
        Ok(Self(BufReader::new(file).lines()))
    }

    /// The next rows, at most 500 or about 8 MB; empty at the end.
    fn next(&mut self) -> Result<Vec<Value>, ApiError> {
        let (mut rows, mut size) = (Vec::new(), 0);
        while rows.len() < 500 && size < PORTION {
            let Some(line) = self.0.next() else { break };
            let line = line.map_err(|_| damaged())?;
            size += line.len();
            rows.push(serde_json::from_str(&line).map_err(|_| damaged())?);
        }
        Ok(rows)
    }
}

async fn load_tables(conn: &mut PgConnection, unpacked: &Unpacked) -> Result<usize, ApiError> {
    let here = tables(conn).await?;
    for unknown in unpacked.tables.iter().filter(|t| !here.contains(t)) {
        tracing::warn!("restore: the table {unknown} is not one of AXIOM's and is left out");
    }
    let (order, later) = load_order(&here, references(conn).await?)?;
    let order: Vec<&String> = order
        .iter()
        .filter(|t| unpacked.tables.contains(t))
        .collect();
    let mut count = 0;
    for &t in &order {
        let mut rows = Rows::open(&unpacked.table(t))?;
        let empty = later.get(t).cloned().unwrap_or_default();
        // Rows that a migration wrote are in the backup, too.
        sqlx::query(&format!("DELETE FROM \"{t}\""))
            .execute(&mut *conn)
            .await
            .map_err(db)?;
        let sql = format!(
            "INSERT INTO \"{t}\" SELECT * FROM jsonb_populate_recordset(NULL::\"{t}\", $1::jsonb)"
        );
        loop {
            let mut batch = rows.next()?;
            if batch.is_empty() {
                break;
            }
            count += batch.len();
            for row in batch.iter_mut().filter_map(Value::as_object_mut) {
                for column in &empty {
                    row.insert(column.clone(), Value::Null);
                }
            }
            send(conn, &sql, batch).await?;
        }
    }
    // Every table is filled: now the references that were left empty.
    for &t in &order {
        let Some(columns) = later.get(t) else {
            continue;
        };
        let set: Vec<String> = columns
            .iter()
            .map(|c| format!("\"{c}\" = r.\"{c}\""))
            .collect();
        let sql = format!(
            "UPDATE \"{t}\" SET {} FROM jsonb_populate_recordset(NULL::\"{t}\", $1::jsonb) r \
             WHERE \"{t}\".id = r.id",
            set.join(", ")
        );
        let mut rows = Rows::open(&unpacked.table(t))?;
        loop {
            let batch = rows.next()?;
            if batch.is_empty() {
                break;
            }
            send(conn, &sql, batch).await?;
        }
    }
    go_on_counting(conn).await?;
    // Tables whose references are still to be checked cannot be altered by a migration.
    sqlx::query("SET CONSTRAINTS ALL IMMEDIATE")
        .execute(conn)
        .await
        .map_err(db)?;
    Ok(count)
}

async fn send(conn: &mut PgConnection, sql: &str, rows: Vec<Value>) -> Result<(), ApiError> {
    sqlx::query(sql)
        .bind(Value::Array(rows))
        .execute(conn)
        .await
        .map_err(db)?;
    Ok(())
}

/// Numbers that the database gives by itself go on after the highest one of the backup.
async fn go_on_counting(conn: &mut PgConnection) -> Result<(), ApiError> {
    let counted: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT s.relname::text, t.relname::text, a.attname::text FROM pg_class s \
         JOIN pg_depend d ON d.objid = s.oid JOIN pg_class t ON t.oid = d.refobjid \
         JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = d.refobjsubid \
         WHERE s.relkind = 'S' AND s.relnamespace = 'public'::regnamespace",
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(db)?;
    for (sequence, table, column) in counted {
        sqlx::query(&format!(
            "SELECT setval('\"{sequence}\"', \
             COALESCE((SELECT max(\"{column}\") FROM \"{table}\"), 0) + 1, false)"
        ))
        .execute(&mut *conn)
        .await
        .map_err(db)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_rows_are_sent_in_small_portions() {
        let folder = WorkDir::new().unwrap();
        let path = folder.path().join("history_entries.jsonl");
        let mut out = BufWriter::new(File::create(&path).unwrap());
        let large = "x".repeat(PORTION / 3 + 1);
        for row in 0..4 {
            writeln!(out, "{}", json!({"id": row, "data": large})).unwrap();
        }
        for row in 4..604 {
            writeln!(out, "{}", json!({"id": row, "data": ""})).unwrap();
        }
        out.flush().unwrap();
        let mut rows = Rows::open(&path).unwrap();
        let sizes: Vec<usize> = std::iter::from_fn(|| Some(rows.next().unwrap().len()))
            .take_while(|n| *n > 0)
            .collect();
        assert_eq!(sizes, [3, 500, 101]);
    }
}
