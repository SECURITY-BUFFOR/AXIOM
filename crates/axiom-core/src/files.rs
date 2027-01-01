//! Uploaded images, files and design assets of an owner (project, personal notebook, design,
//! template).
//!
//! Names are unique per owner and kind; they are stored sealed, and found through a keyed
//! digest. Content lives in the storage area of its kind (encrypted at rest). Copies of a file
//! (project copy, finding from template, …) share the stored content; the content is removed
//! when the last row pointing at it is deleted.

use serde_json::{Map, Value, json};
use uuid::Uuid;

use axiom_db::files::{FileRow, NewFile};
use axiom_db::sqlx::PgConnection;

use crate::file_links::{Renames, Search, link_name};
use crate::import_export::rewrite_refs;
use crate::{ApiError, AppContext, lookup};

pub use crate::file_links::referenced_names;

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

async fn name_digest(ctx: &AppContext, name: &str) -> Result<Vec<u8>, ApiError> {
    let digests = lookup::digests(ctx, lookup::Purpose::FileName).await?;
    Ok(digests.of(name.as_bytes()))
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

pub(crate) fn open(ctx: &AppContext, row: FileRow) -> Result<StoredFile, ApiError> {
    let name = ctx.cipher.dec_str(&row.name)?;
    Ok(StoredFile { row, name })
}

fn storage_error(e: axiom_storage::StorageError) -> ApiError {
    match e {
        axiom_storage::StorageError::NotFound => ApiError::not_found(),
        other => ApiError::internal(other),
    }
}

/// Content that is in the storage already.
struct Content<'a> {
    key: &'a str,
    size: i64,
    uploaded_by: Option<Uuid>,
}

/// Stores content under a free name for the owner (numbering the name when taken).
async fn insert_named(
    ctx: &AppContext,
    conn: &mut PgConnection,
    owner: Owner,
    kind: FileKind,
    wanted: &str,
    content: Content<'_>,
) -> Result<StoredFile, ApiError> {
    for n in 1..1000u32 {
        let name = if n == 1 {
            wanted.to_string()
        } else {
            numbered(wanted, n)
        };
        let sealed = ctx.cipher.enc_str(&name)?;
        let digest = name_digest(ctx, &name).await?;
        let row = axiom_db::files::insert(
            &mut *conn,
            &NewFile {
                id: Uuid::new_v4(),
                owner_kind: owner.kind.as_str(),
                owner_id: owner.id,
                kind: kind.as_str(),
                name: &sealed,
                name_digest: &digest,
                storage_key: content.key,
                size: content.size,
                uploaded_by_id: content.uploaded_by,
            },
        )
        .await?;
        if let Some(row) = row {
            return Ok(StoredFile { row, name });
        }
    }
    Err(ApiError::field("name", "No free file name left."))
}

fn check_size(upload: &Upload) -> Result<(), ApiError> {
    if upload.data.len() <= MAX_UPLOAD_BYTES {
        return Ok(());
    }
    let most = MAX_UPLOAD_BYTES / 1024 / 1024;
    Err(ApiError::field(
        "file",
        format!("The file is larger than {most} MB."),
    ))
}

/// Stores an upload as `kind`. Images are checked and lose what they tell about their origin (and
/// are made smaller when `COMPRESS_IMAGES` is on); a non-image sent as image is refused.
pub async fn upload(
    ctx: &AppContext,
    owner: Owner,
    kind: FileKind,
    mut upload: Upload,
    uploaded_by: Option<Uuid>,
) -> Result<StoredFile, ApiError> {
    check_size(&upload)?;
    let mut extension = None;
    if kind == FileKind::Image {
        let compress = ctx.config.get_bool("COMPRESS_IMAGES");
        let picture = axiom_storage::images::prepare(upload.data, compress)
            .await
            .map_err(|(e, _)| ApiError::field("file", e.to_string()))?;
        upload.data = picture.data;
        extension = Some(picture.extension);
    }
    store(ctx, owner, kind, upload, extension, uploaded_by).await
}

/// Stores an upload that was checked. `extension` is the one of a picture's content.
async fn store(
    ctx: &AppContext,
    owner: Owner,
    kind: FileKind,
    upload: Upload,
    extension: Option<&str>,
    uploaded_by: Option<Uuid>,
) -> Result<StoredFile, ApiError> {
    let explicit = upload
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut name = clean_name(explicit.or(upload.filename.as_deref()).unwrap_or(""));
    // Texts link to it. Designs name their assets freely, and imports bring both together.
    if kind != FileKind::Asset {
        name = link_name(&name);
    }
    if let Some(extension) = extension {
        let (stem, ext) = split_ext(&name);
        let ext = ext.trim_start_matches('.').to_ascii_lowercase();
        let became_png = extension == "png" && matches!(ext.as_str(), "tif" | "tiff");
        if became_png || !IMAGE_EXTENSIONS.contains(&ext.as_str()) {
            let stem = if stem.is_empty() { "image" } else { stem };
            name = format!("{stem}.{extension}");
        }
    }
    // Random suffix unless the client chose the name (assets are referenced by their name).
    if kind != FileKind::Asset && explicit.is_none() && ctx.settings.upload_randomize_name {
        let (stem, ext) = split_ext(&name);
        name = format!("{stem}-{}{ext}", axiom_crypto::hash::random_hex(4));
    }
    let key = axiom_storage::Storage::new_key();
    kind.storage(ctx)
        .put(&key, &upload.data)
        .await
        .map_err(storage_error)?;
    let content = Content {
        key: &key,
        size: upload.data.len() as i64,
        uploaded_by,
    };
    let inserted = match ctx.db.pool.acquire().await {
        Ok(mut conn) => insert_named(ctx, &mut conn, owner, kind, &name, content).await,
        Err(e) => Err(axiom_db::DbError::from(e).into()),
    };
    match inserted {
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
    mut upload: Upload,
    uploaded_by: Option<Uuid>,
) -> Result<StoredFile, ApiError> {
    check_size(&upload)?;
    let compress = ctx.config.get_bool("COMPRESS_IMAGES");
    let (kind, extension);
    (kind, extension, upload.data) =
        match axiom_storage::images::prepare(upload.data, compress).await {
            Ok(picture) => (FileKind::Image, Some(picture.extension), picture.data),
            Err((_, data)) => (FileKind::File, None, data),
        };
    store(ctx, owner, kind, upload, extension, uploaded_by).await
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
        &name_digest(ctx, name).await?,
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
        if let Err(e) = delete_unused(ctx, row).await {
            tracing::warn!(
                "could not delete stored content {}: {}",
                row.storage_key,
                e.message()
            );
        }
    }
}

/// Deletes the content of a deleted file, unless a copy still has it.
async fn delete_unused(ctx: &AppContext, row: &FileRow) -> Result<(), ApiError> {
    let mut tx = ctx.db.pool.begin().await.map_err(axiom_db::DbError::from)?;
    // Nobody makes a copy until it is gone.
    axiom_db::files::lock_content(&mut tx, &row.storage_key).await?;
    if !axiom_db::files::storage_key_in_use(&mut *tx, &row.storage_key).await? {
        FileKind::parse(&row.kind)
            .storage(ctx)
            .delete(&row.storage_key)
            .await
            .map_err(storage_error)?;
    }
    Ok(())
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

/// Gives the files to another owner as well; the copies share the content. A file of another
/// content that has the name already keeps it: the copy gets a numbered name.
async fn share_with(
    ctx: &AppContext,
    files: Vec<StoredFile>,
    to: Owner,
) -> Result<Renames, ApiError> {
    let mut names = Vec::new();
    for file in files {
        let (row, kind) = (&file.row, file.kind());
        let digest = name_digest(ctx, &file.name).await?;
        let mut tx = ctx.db.pool.begin().await.map_err(axiom_db::DbError::from)?;
        axiom_db::files::lock_content(&mut tx, &row.storage_key).await?;
        if !axiom_db::files::storage_key_in_use(&mut *tx, &row.storage_key).await? {
            continue; // Deleted since it was listed.
        }
        let (owner, k) = (to.kind.as_str(), kind.as_str());
        let there = axiom_db::files::by_digest(&mut *tx, owner, to.id, k, &digest).await?;
        if there.is_some_and(|t| t.storage_key == row.storage_key) {
            continue;
        }
        let content = Content {
            key: &row.storage_key,
            size: row.size,
            uploaded_by: row.uploaded_by_id,
        };
        let copy = insert_named(ctx, &mut tx, to, kind, &file.name, content).await?;
        tx.commit().await.map_err(axiom_db::DbError::from)?;
        names.push(((kind, file.name), (kind, copy.name)));
    }
    Ok(Renames::new(names))
}

/// Copies every file of `from` to `to`, which is new.
pub async fn copy_all(ctx: &AppContext, from: Owner, to: Owner) -> Result<(), ApiError> {
    let rows = axiom_db::files::list(&ctx.db.pool, from.kind.as_str(), from.id, None).await?;
    let files = rows
        .into_iter()
        .map(|row| open(ctx, row))
        .collect::<Result<_, _>>()?;
    share_with(ctx, files, to).await?;
    Ok(())
}

/// The images and files of `owner` that the texts link to.
pub async fn referenced(
    ctx: &AppContext,
    owner: Owner,
    texts: &[&str],
) -> Result<Vec<StoredFile>, ApiError> {
    if !texts.iter().any(|t| t.contains("/name/")) {
        return Ok(Vec::new());
    }
    let mut files = list(ctx, owner, FileKind::Image).await?;
    files.extend(list(ctx, owner, FileKind::File).await?);
    let mut search = Search::new(files);
    for t in texts {
        search.read(t);
    }
    Ok(search.found())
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

/// Copies the images and files that `data` links to from `from` to `to`. The links follow when
/// a copy gets another name.
pub async fn copy_referenced(
    ctx: &AppContext,
    from: Owner,
    to: Owner,
    data: &mut Map<String, Value>,
) -> Result<(), ApiError> {
    let mut texts = Vec::new();
    data.values().for_each(|v| strings_of(v, &mut texts));
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let files = referenced(ctx, from, &texts).await?;
    let renames = share_with(ctx, files, to).await?;
    data.values_mut().for_each(|v| rewrite_refs(v, &renames));
    Ok(())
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
}
