//! Uploaded images, files and design assets of an owner (project, personal notebook, design,
//! template).
//!
//! Names are unique per owner and kind; they are stored sealed, and found through a keyed
//! digest. Content lives in the storage area of its kind (encrypted at rest). Copies of a file
//! (project copy, finding from template, …) share the stored content; the content is removed
//! when the last row pointing at it is deleted.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};
use uuid::Uuid;

use axiom_db::files::{FileRow, NewFile};

use crate::{ApiError, AppContext};

/// Largest accepted upload (bytes).
pub const MAX_UPLOAD_BYTES: usize = 100 * 1024 * 1024;

/// What a file belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerKind {
    Project,
    UserNotes,
    Design,
    Template,
}

impl OwnerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            OwnerKind::Project => "project",
            OwnerKind::UserNotes => "user_notes",
            OwnerKind::Design => "design",
            OwnerKind::Template => "template",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Owner {
    pub kind: OwnerKind,
    pub id: Uuid,
}

impl Owner {
    pub fn project(id: Uuid) -> Self {
        Owner {
            kind: OwnerKind::Project,
            id,
        }
    }
    pub fn design(id: Uuid) -> Self {
        Owner {
            kind: OwnerKind::Design,
            id,
        }
    }
    pub fn template(id: Uuid) -> Self {
        Owner {
            kind: OwnerKind::Template,
            id,
        }
    }
    pub fn user_notes(id: Uuid) -> Self {
        Owner {
            kind: OwnerKind::UserNotes,
            id,
        }
    }
}

/// Kind of stored file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileKind {
    Image,
    File,
    Asset,
}

impl FileKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FileKind::Image => "image",
            FileKind::File => "file",
            FileKind::Asset => "asset",
        }
    }

    /// Path prefix used to reference such files from markdown, templates and styles.
    pub fn resource_prefix(self) -> &'static str {
        match self {
            FileKind::Image => "/images/name/",
            FileKind::File => "/files/name/",
            FileKind::Asset => "/assets/name/",
        }
    }

    fn storage(self, ctx: &AppContext) -> &axiom_storage::Storage {
        match self {
            FileKind::Image => &ctx.storages.images,
            FileKind::File => &ctx.storages.files,
            FileKind::Asset => &ctx.storages.assets,
        }
    }

    fn parse(s: &str) -> FileKind {
        match s {
            "image" => FileKind::Image,
            "asset" => FileKind::Asset,
            _ => FileKind::File,
        }
    }
}

/// A stored file with its name opened.
#[derive(Clone, Debug)]
pub struct StoredFile {
    pub row: FileRow,
    pub name: String,
}

impl StoredFile {
    pub fn kind(&self) -> FileKind {
        FileKind::parse(&self.row.kind)
    }

    /// `{id, created, updated, name, resource}`.
    pub fn json(&self) -> Value {
        json!({
            "id": self.row.id,
            "created": self.row.created,
            "updated": self.row.updated,
            "name": self.name,
            "resource": format!("{}{}", self.kind().resource_prefix(), self.name),
        })
    }

    /// Media type from the name.
    pub fn content_type(&self) -> String {
        mime_guess::from_path(&self.name)
            .first_or_octet_stream()
            .essence_str()
            .to_string()
    }
}

/// An upload as received.
#[derive(Clone, Debug, Default)]
pub struct Upload {
    /// Name chosen by the client (`name` form field).
    pub name: Option<String>,
    /// File name of the uploaded part.
    pub filename: Option<String>,
    pub data: Vec<u8>,
}

fn name_digest(ctx: &AppContext, name: &str) -> Vec<u8> {
    static LABEL: &[u8] = b"axiom stored file name";
    let key = axiom_crypto::hash::hmac_sha3_256(ctx.settings.secret_key.as_bytes(), LABEL);
    axiom_crypto::hash::hmac_sha3_256(&key, name.as_bytes())
}

/// A safe file name: last path component, no control characters, at most 200 characters.
pub fn clean_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .trim_start_matches('.')
        .to_string();
    let cleaned: String = cleaned.chars().take(200).collect();
    if cleaned.is_empty() {
        "file".to_string()
    } else {
        cleaned
    }
}

fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

/// `stem-2.ext`, `stem-3.ext`, …
fn numbered(name: &str, n: u32) -> String {
    let (stem, ext) = split_ext(name);
    format!("{stem}-{n}{ext}")
}

const IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "tif", "tiff", "bmp", "ico",
];

fn open(ctx: &AppContext, row: FileRow) -> Result<StoredFile, ApiError> {
    let name = ctx.cipher.dec_str(&row.name)?;
    Ok(StoredFile { row, name })
}

fn storage_error(e: axiom_storage::StorageError) -> ApiError {
    match e {
        axiom_storage::StorageError::NotFound => ApiError::not_found(),
        other => ApiError::internal(other),
    }
}

/// Stores content under a free name for the owner (numbering the name when taken).
async fn insert_named(
    ctx: &AppContext,
    owner: Owner,
    kind: FileKind,
    wanted: &str,
    storage_key: &str,
    size: i64,
    uploaded_by: Option<Uuid>,
) -> Result<StoredFile, ApiError> {
    for n in 1..1000u32 {
        let name = if n == 1 {
            wanted.to_string()
        } else {
            numbered(wanted, n)
        };
        let sealed = ctx.cipher.enc_str(&name)?;
        let digest = name_digest(ctx, &name);
        let row = axiom_db::files::insert(
            &ctx.db.pool,
            &NewFile {
                id: Uuid::new_v4(),
                owner_kind: owner.kind.as_str(),
                owner_id: owner.id,
                kind: kind.as_str(),
                name: &sealed,
                name_digest: &digest,
                storage_key,
                size,
                uploaded_by_id: uploaded_by,
                share_id: None,
            },
        )
        .await?;
        if let Some(row) = row {
            return Ok(StoredFile { row, name });
        }
    }
    Err(ApiError::field("name", "No free file name left."))
}

/// Stores an upload as `kind`. Images are validated (and compressed when `COMPRESS_IMAGES` is
/// on); a non-image sent as image is refused.
pub async fn upload(
    ctx: &AppContext,
    owner: Owner,
    kind: FileKind,
    upload: Upload,
    uploaded_by: Option<Uuid>,
) -> Result<StoredFile, ApiError> {
    if upload.data.len() > MAX_UPLOAD_BYTES {
        return Err(ApiError::field(
            "file",
            format!(
                "The file is larger than {} MB.",
                MAX_UPLOAD_BYTES / 1024 / 1024
            ),
        ));
    }
    let explicit = upload
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut name = clean_name(explicit.or(upload.filename.as_deref()).unwrap_or(""));
    let mut data = upload.data;
    if kind == FileKind::Image {
        let compress = ctx.config.get_bool("COMPRESS_IMAGES");
        let checked = axiom_storage::images::validate_and_process(&data, compress)
            .map_err(|e| ApiError::field("file", e.to_string()))?;
        if let Some(bytes) = checked.bytes {
            data = bytes;
        }
        let (stem, ext) = split_ext(&name);
        let ext = ext.trim_start_matches('.').to_ascii_lowercase();
        if !IMAGE_EXTENSIONS.contains(&ext.as_str()) {
            name = format!(
                "{}.{}",
                if stem.is_empty() { "image" } else { stem },
                checked.extension
            );
        }
    }
    // Random suffix unless the client chose the name (assets are referenced by their name).
    if kind != FileKind::Asset && explicit.is_none() && ctx.settings.upload_randomize_name {
        let (stem, ext) = split_ext(&name);
        name = format!("{stem}-{}{ext}", axiom_crypto::hash::random_hex(4));
    }
    let key = axiom_storage::Storage::new_key();
    kind.storage(ctx)
        .put(&key, &data)
        .await
        .map_err(storage_error)?;
    match insert_named(
        ctx,
        owner,
        kind,
        &name,
        &key,
        data.len() as i64,
        uploaded_by,
    )
    .await
    {
        Ok(f) => Ok(f),
        Err(e) => {
            let _ = kind.storage(ctx).delete(&key).await;
            Err(e)
        }
    }
}

/// Stores an upload as an image when it is one, otherwise as a file (`…/upload/`).
pub async fn upload_auto(
    ctx: &AppContext,
    owner: Owner,
    upload: Upload,
    uploaded_by: Option<Uuid>,
) -> Result<StoredFile, ApiError> {
    let is_image = axiom_storage::images::validate_and_process(&upload.data, false).is_ok();
    let kind = if is_image {
        FileKind::Image
    } else {
        FileKind::File
    };
    self::upload(ctx, owner, kind, upload, uploaded_by).await
}

pub async fn list(
    ctx: &AppContext,
    owner: Owner,
    kind: FileKind,
) -> Result<Vec<StoredFile>, ApiError> {
    axiom_db::files::list(
        &ctx.db.pool,
        owner.kind.as_str(),
        owner.id,
        Some(kind.as_str()),
    )
    .await?
    .into_iter()
    .map(|r| open(ctx, r))
    .collect()
}

pub async fn get(
    ctx: &AppContext,
    owner: Owner,
    kind: FileKind,
    id: Uuid,
) -> Result<StoredFile, ApiError> {
    let row = axiom_db::files::get(
        &ctx.db.pool,
        owner.kind.as_str(),
        owner.id,
        kind.as_str(),
        id,
    )
    .await?
    .ok_or_else(ApiError::not_found)?;
    open(ctx, row)
}

pub async fn get_by_name(
    ctx: &AppContext,
    owner: Owner,
    kind: FileKind,
    name: &str,
) -> Result<StoredFile, ApiError> {
    let row = axiom_db::files::by_digest(
        &ctx.db.pool,
        owner.kind.as_str(),
        owner.id,
        kind.as_str(),
        &name_digest(ctx, name),
    )
    .await?
    .ok_or_else(ApiError::not_found)?;
    open(ctx, row)
}

/// The content of a stored file.
pub async fn content(ctx: &AppContext, file: &StoredFile) -> Result<Vec<u8>, ApiError> {
    file.kind()
        .storage(ctx)
        .get(&file.row.storage_key)
        .await
        .map_err(storage_error)
}

async fn release_content(ctx: &AppContext, rows: &[FileRow]) {
    for row in rows {
        match axiom_db::files::storage_key_in_use(&ctx.db.pool, &row.storage_key).await {
            Ok(false) => {
                if let Err(e) = FileKind::parse(&row.kind)
                    .storage(ctx)
                    .delete(&row.storage_key)
                    .await
                {
                    tracing::warn!("could not delete stored content {}: {e}", row.storage_key);
                }
            }
            Ok(true) => {}
            Err(e) => tracing::warn!("could not check stored content use: {e}"),
        }
    }
}

pub async fn delete(
    ctx: &AppContext,
    owner: Owner,
    kind: FileKind,
    id: Uuid,
) -> Result<(), ApiError> {
    let file = get(ctx, owner, kind, id).await?;
    if let Some(row) = axiom_db::files::delete(&ctx.db.pool, file.row.id).await? {
        release_content(ctx, &[row]).await;
    }
    Ok(())
}

/// Removes every file of an owner (the owner is being deleted).
pub async fn delete_owner(ctx: &AppContext, owner: Owner) -> Result<(), ApiError> {
    let rows = axiom_db::files::delete_owner(&ctx.db.pool, owner.kind.as_str(), owner.id).await?;
    release_content(ctx, &rows).await;
    Ok(())
}

async fn copy_rows(ctx: &AppContext, rows: Vec<FileRow>, to: Owner) -> Result<(), ApiError> {
    for row in rows {
        let file = open(ctx, row)?;
        let kind = file.kind();
        // Same name in the target: keep the existing file (references stay valid).
        if axiom_db::files::by_digest(
            &ctx.db.pool,
            to.kind.as_str(),
            to.id,
            kind.as_str(),
            &name_digest(ctx, &file.name),
        )
        .await?
        .is_some()
        {
            continue;
        }
        insert_named(
            ctx,
            to,
            kind,
            &file.name,
            &file.row.storage_key,
            file.row.size,
            file.row.uploaded_by_id,
        )
        .await?;
    }
    Ok(())
}

/// Copies every file of `from` to `to` (content shared).
pub async fn copy_all(ctx: &AppContext, from: Owner, to: Owner) -> Result<(), ApiError> {
    let rows = axiom_db::files::list(&ctx.db.pool, from.kind.as_str(), from.id, None).await?;
    copy_rows(ctx, rows, to).await
}

static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"/(images|files)/name/([^\s)"'<>?#]+)"#).expect("reference pattern")
});

/// Names of images and files referenced from text (`/images/name/…`, `/files/name/…`).
pub fn referenced_names(text: &str) -> Vec<(FileKind, String)> {
    REFERENCE
        .captures_iter(text)
        .map(|c| {
            let kind = if &c[1] == "images" {
                FileKind::Image
            } else {
                FileKind::File
            };
            let name = urlencoding::decode(&c[2])
                .map(|s| s.into_owned())
                .unwrap_or_else(|_| c[2].to_string());
            (kind, name)
        })
        .collect()
}

/// Every string inside a JSON value.
pub fn strings_of(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|x| strings_of(x, out)),
        Value::Object(m) => m.values().for_each(|x| strings_of(x, out)),
        _ => {}
    }
}

/// Copies the images and files that `data` references from `from` to `to`.
pub async fn copy_referenced(
    ctx: &AppContext,
    from: Owner,
    to: Owner,
    data: &Value,
) -> Result<(), ApiError> {
    let mut texts = Vec::new();
    strings_of(data, &mut texts);
    let mut wanted: Vec<(FileKind, String)> =
        texts.iter().flat_map(|t| referenced_names(t)).collect();
    wanted.sort_by(|a, b| a.1.cmp(&b.1));
    wanted.dedup();
    let mut rows = Vec::new();
    for (kind, name) in wanted {
        if let Some(row) = axiom_db::files::by_digest(
            &ctx.db.pool,
            from.kind.as_str(),
            from.id,
            kind.as_str(),
            &name_digest(ctx, &name),
        )
        .await?
        {
            rows.push(row);
        }
    }
    copy_rows(ctx, rows, to).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_cleaned_and_numbered() {
        assert_eq!(clean_name("../../etc/passwd"), "passwd");
        assert_eq!(clean_name("C:\\x\\shot.png"), "shot.png");
        assert_eq!(clean_name("  "), "file");
        assert_eq!(clean_name(".hidden"), "hidden");
        assert_eq!(numbered("shot.png", 2), "shot-2.png");
        assert_eq!(numbered("README", 3), "README-3");
    }

    #[test]
    fn references_are_found() {
        let r = referenced_names("![a](/images/name/a%20b.png) and [f](/files/name/x.txt \"t\")");
        assert_eq!(
            r,
            vec![
                (FileKind::Image, "a b.png".to_string()),
                (FileKind::File, "x.txt".to_string())
            ]
        );
    }
}
