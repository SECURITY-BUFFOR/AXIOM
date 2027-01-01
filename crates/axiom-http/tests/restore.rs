//! Backups in the situations they are made for: another server, another version, other keys, and
//! storage that fails.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test restore -- --include-ignored`.

mod common;

use std::io::Write;
use std::path::PathBuf;

use axiom_config::Settings;
use axiom_core::{AppContext, backup, files};
use axiom_crypto::EncryptionKey;
use axiom_db::sqlx;
use common::*;
use http::{Method, StatusCode};
use serde_json::{Value, json};

const BACKUP_KEY: &str = "a-backup-key-of-sufficient-length";

fn with_keys(s: &mut Settings, keys: &[&EncryptionKey]) {
    let list: Vec<Value> = keys.iter().map(|k| k.to_config_json()).collect();
    s.encryption_keys_json = Some(Value::Array(list).to_string());
    s.default_encryption_key_id = Some(keys[0].id.clone());
    s.encryption_plaintext_fallback = false;
}

/// A server of its own that can make backups.
async fn server(change: impl FnOnce(&mut Settings)) -> Option<AppContext> {
    own_context(|s| {
        s.backup_key = Some(BACKUP_KEY.into());
        change(s);
    })
    .await
}

/// A file that goes away with the test.
struct File(PathBuf);

impl File {
    fn new() -> Self {
        let name = format!(
            "axiom-restore-{}.axiom-backup",
            axiom_crypto::hash::random_hex(8)
        );
        Self(std::env::temp_dir().join(name))
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn backup_of(ctx: &AppContext) -> File {
    let file = File::new();
    backup::create(ctx, &file.0, None).await.unwrap();
    file
}

async fn count(ctx: &AppContext, sql: &str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(&ctx.db.pool)
        .await
        .unwrap()
}

/// A project with a picture and a word to look for; returns its id and the picture's name.
async fn project_with_picture(ctx: &AppContext, word: &str) -> (String, String) {
    let mut admin = admin_mode(ctx).await;
    let project = new_project(&mut admin, "Kept").await;
    let picture = upload_picture(&mut admin, &project, "scan.png").await;
    let (status, _) = admin
        .post(
            &format!("/api/v1/pentestprojects/{project}/notes/"),
            json!({"title": word}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    (project, picture)
}

/// The picture opens and the search finds the word.
async fn is_found(ctx: &AppContext, project: &str, picture: &str, word: &str) {
    let mut admin = admin_mode(ctx).await;
    let path = format!("/api/v1/pentestprojects/{project}/images/name/{picture}");
    let (status, _, _) = admin.raw(Method::GET, &path, None).await;
    assert_eq!(status, StatusCode::OK, "the picture");
    let (_, found) = admin
        .get(&format!("/api/v1/pentestprojects/?search={word}"))
        .await;
    assert_eq!(found["results"][0]["id"], project, "{found}");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn pictures_and_the_search_survive_another_secret_key() {
    let key = EncryptionKey::generate("shared");
    let Some(old) = server(|s| with_keys(s, &[&key])).await else {
        return;
    };
    let (project, picture) = project_with_picture(&old, "zanzibar").await;
    is_found(&old, &project, &picture, "zanzibar").await;

    // The same server after somebody changed SECRET_KEY.
    let settings = Settings::clone(&old.settings);
    let changed = server(|s| {
        *s = settings;
        s.secret_key = "another-secret-key-of-the-same-server-with-enough-characters-1".into();
    })
    .await
    .unwrap();
    is_found(&changed, &project, &picture, "zanzibar").await;

    // A new server.
    let file = backup_of(&old).await;
    let new = server(|s| {
        with_keys(s, &[&key]);
        s.secret_key = "the-secret-key-of-another-server-with-enough-characters-12345".into();
    })
    .await
    .unwrap();
    backup::restore(&new, &file.0, BACKUP_KEY).await.unwrap();
    is_found(&new, &project, &picture, "zanzibar").await;
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_backup_of_other_encryption_keys_changes_nothing() {
    let (old_key, new_key) = (
        EncryptionKey::generate("old-server"),
        EncryptionKey::generate("new-server"),
    );
    let Some(old) = server(|s| with_keys(s, &[&old_key])).await else {
        return;
    };
    project_with_picture(&old, "zanzibar").await;
    let file = backup_of(&old).await;

    let new = server(|s| with_keys(s, &[&new_key])).await.unwrap();
    let (project, picture) = project_with_picture(&new, "tasmania").await;
    let refused = backup::restore(&new, &file.0, BACKUP_KEY).await;
    let message = refused.expect_err("other keys").message().to_string();
    assert!(message.contains("old-server"), "{message}");
    is_found(&new, &project, &picture, "tasmania").await;

    // A key with the right name and another content is not the right key.
    let same_name = EncryptionKey::generate("old-server");
    let new = server(|s| with_keys(s, &[&new_key, &same_name]))
        .await
        .unwrap();
    assert!(backup::restore(&new, &file.0, BACKUP_KEY).await.is_err());
    assert_eq!(count(&new, "SELECT count(*) FROM projects").await, 0);
}

/// Writes a backup as an older version made it.
fn write_backup(file: &File, meta: Value, contents: &[(&str, &[u8])]) {
    let out = std::fs::File::create(&file.0).unwrap();
    let sealed = backup::EncryptWriter::new(out, BACKUP_KEY).unwrap();
    let zipped = flate2::write::GzEncoder::new(sealed, flate2::Compression::fast());
    let mut tar = tar::Builder::new(zipped);
    let meta = meta.to_string();
    for (name, content) in [("backup.json", meta.as_bytes())].iter().chain(contents) {
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o600);
        tar.append_data(&mut header, name, *content).unwrap();
    }
    let sealed = tar.into_inner().unwrap().finish().unwrap();
    sealed.finish().unwrap().flush().unwrap();
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_backup_of_an_older_version_is_brought_up_to_date() {
    let Some(ctx) = server(|_| {}).await else {
        return;
    };
    let user = uuid::Uuid::new_v4();
    let file = File::new();
    let meta = json!({
        "format": backup::FORMAT,
        "created": "2026-12-30T10:00:00Z",
        "axiom_version": "1.1.0",
        "schema_version": 20261230000100_i64,
        "tables": ["sessions", "stored_files", "users"],
    });
    let line = |row: Value| format!("{row}\n").into_bytes();
    let users = line(json!({
        "id": user, "created": "2026-12-01T10:00:00Z", "updated": "2026-12-01T10:00:00Z",
        "username": "from-before", "color": "#64b5f6", "is_active": true, "is_superuser": true,
        "is_project_admin": false, "is_user_manager": false, "is_designer": false,
        "is_template_editor": false, "is_guest": false, "is_system_user": false,
        "is_global_archiver": false, "must_change_password": false, "local_login_allowed": true,
        "mfa_failures": 0,
    }));
    // This column is gone since the end of 2026.
    let sessions = line(json!({
        "id": uuid::Uuid::new_v4(), "lookup": "\\x01", "sealed_key": "\\x02", "payload": "\\x03",
        "user_id": user, "created": "2026-12-29T10:00:00Z", "expires": "2026-12-31T10:00:00Z",
    }));
    let stored = line(json!({
        "id": uuid::Uuid::new_v4(), "created": "2026-12-01T10:00:00Z",
        "updated": "2026-12-01T10:00:00Z", "owner_kind": "user_notes", "owner_id": user,
        "kind": "image", "name": format!("\\x{}", hex(b"badge.png")), "name_digest": "\\x0102",
        "storage_key": "ab/badge", "size": 3,
    }));
    write_backup(
        &file,
        meta,
        &[
            ("db/sessions.jsonl", &sessions),
            ("db/stored_files.jsonl", &stored),
            ("db/users.jsonl", &users),
            ("files/images/ab/badge", b"PNG"),
        ],
    );

    let summary = backup::restore(&ctx, &file.0, BACKUP_KEY).await.unwrap();
    assert_eq!(summary["rows"], 3);
    assert!(ctx.db.migrations_applied().await.unwrap());
    let owner = files::Owner::user_notes(user);
    let badge = files::get_by_name(&ctx, owner, files::FileKind::Image, "badge.png")
        .await
        .expect("found by its name");
    assert_eq!(files::content(&ctx, &badge).await.unwrap(), b"PNG");
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

const FUTURE: &str = "INSERT INTO _sqlx_migrations \
    (version, description, success, checksum, execution_time) \
    VALUES (99990101000000, 'from the future', true, '\\x00', 0)";

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn after_a_bad_update_the_version_before_can_restore_its_backup() {
    let Some(ctx) = server(|_| {}).await else {
        return;
    };
    let (project, picture) = project_with_picture(&ctx, "zanzibar").await;
    let file = backup_of(&ctx).await;
    // What a newer version left behind.
    for sql in [
        FUTURE,
        "CREATE TABLE later (id int PRIMARY KEY, user_id uuid REFERENCES users (id))",
        "ALTER TABLE users ADD COLUMN later text",
    ] {
        sqlx::query(sql).execute(&ctx.db.pool).await.unwrap();
    }
    let before = Settings::clone(&ctx.settings);
    backup::restore(&ctx, &file.0, BACKUP_KEY).await.unwrap();
    ctx.db.migrate().await.expect("the server starts again");
    // As after a restart.
    let ctx = server(|s| *s = before).await.unwrap();
    is_found(&ctx, &project, &picture, "zanzibar").await;
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_backup_of_a_newer_version_says_which_one() {
    let Some(ctx) = server(|_| {}).await else {
        return;
    };
    let file = File::new();
    let meta = json!({
        "format": backup::FORMAT,
        "created": "2099-12-30T10:00:00Z",
        "axiom_version": "7.8.9",
        "schema_version": 99990101000000_i64,
        "tables": [],
    });
    write_backup(&file, meta, &[]);
    let refused = backup::restore(&ctx, &file.0, BACKUP_KEY).await;
    let message = refused.expect_err("too new").message().to_string();
    assert!(message.contains("7.8.9"), "{message}");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn when_the_files_cannot_be_stored_the_data_stays() {
    let Some(old) = server(|_| {}).await else {
        return;
    };
    let (kept, _) = project_with_picture(&old, "zanzibar").await;
    let file = backup_of(&old).await;

    let new = server(|_| {}).await.unwrap();
    let (project, _) = project_with_picture(&new, "tasmania").await;
    // Where the folder for the pictures should be is something else.
    let images = &new.settings.storage.images.location;
    std::fs::remove_dir_all(images).unwrap();
    std::fs::write(images, b"").unwrap();
    assert!(backup::restore(&new, &file.0, BACKUP_KEY).await.is_err());
    let ids: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT id FROM projects")
        .fetch_all(&new.db.pool)
        .await
        .unwrap();
    assert_eq!(ids, [id_of(&project)]);

    // With room for them it works, and what belonged to the data before is gone.
    std::fs::remove_file(images).unwrap();
    std::fs::create_dir_all(images).unwrap();
    let left = new.storages.files.clone();
    left.put("left-over", b"x").await.unwrap();
    sqlx::query(
        "INSERT INTO stored_files (id, owner_kind, owner_id, kind, name, name_digest, storage_key) \
         VALUES (gen_random_uuid(), 'project', $1, 'file', 'x', 'x', 'left-over')",
    )
    .bind(id_of(&project))
    .execute(&new.db.pool)
    .await
    .unwrap();
    backup::restore(&new, &file.0, BACKUP_KEY).await.unwrap();
    assert!(left.get("left-over").await.is_err());
    let restored: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT id FROM projects")
        .fetch_all(&new.db.pool)
        .await
        .unwrap();
    assert_eq!(restored, [id_of(&kept)]);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_backup_without_all_files_is_no_success() {
    let Some(ctx) = server(|_| {}).await else {
        return;
    };
    project_with_picture(&ctx, "zanzibar").await;
    let mut admin = admin_mode(&ctx).await;
    let key: String = sqlx::query_scalar("SELECT storage_key FROM stored_files")
        .fetch_one(&ctx.db.pool)
        .await
        .unwrap();
    let images = PathBuf::from(&ctx.settings.storage.images.location);
    let folder = images.join(&key).parent().unwrap().to_path_buf();

    // Gone: the backup is made and says what is missing.
    std::fs::remove_file(images.join(&key)).unwrap();
    backup_of(&ctx).await;
    let (_, status) = admin.get("/api/v1/utils/backup/").await;
    assert_eq!(status["missing_files"], 1, "{status}");
    let told = "SELECT count(*) FROM notifications WHERE kind = 'files_missing'";
    assert!(count(&ctx, told).await > 0);

    // Not readable: there is no backup, not even half of one.
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::write(&folder, b"").unwrap();
    let made = count(&ctx, "SELECT count(*) FROM backup_log").await;
    let file = File::new();
    std::fs::write(&file.0, b"the one from yesterday").unwrap();
    assert!(backup::create(&ctx, &file.0, None).await.is_err());
    assert_eq!(count(&ctx, "SELECT count(*) FROM backup_log").await, made);
    assert_eq!(std::fs::read(&file.0).unwrap(), b"the one from yesterday");
}
