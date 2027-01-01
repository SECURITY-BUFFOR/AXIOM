//! Fieldwork: a project's working files (scan output, screenshots, evidence) in folders.
//!
//! Names are sealed like other content; duplicates within a folder are found through a keyed
//! digest of the case-folded name ([`name_digest`], shared with project import).
//! File contents go to the encrypted "files" storage area. Members read; writing needs the
//! right to change project content (not finished, guest rules), as for other content.

use std::collections::HashMap;
use std::io::Write;

use axiom_db::fieldwork::{FieldworkRow, NewItem};
use axiom_storage::Storage;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::access::Caller;
use crate::files::MAX_UPLOAD_BYTES;
use crate::lookup::{Purpose, digests};
use crate::projects::{Project, ProjectService};
use crate::users::User;
use crate::{ApiError, AppContext};

/// Finds duplicate names without opening the sealed ones.
pub(crate) async fn name_digest(ctx: &AppContext, name: &str) -> Result<Vec<u8>, ApiError> {
    let digests = digests(ctx, Purpose::FieldworkName).await?;
    Ok(digests.of_fieldwork(name))
}

pub const FOLDER: &str = "folder";
pub const FILE: &str = "file";

/// Largest length of one name, in characters.
const MAX_NAME_CHARS: usize = 255;

/// An item with its name opened.
pub struct Item {
    pub row: FieldworkRow,
    pub name: String,
}

/// Where to move an item: keep its folder, or a folder (`None`: top level).
#[derive(Clone, Copy, Debug)]
pub enum Target {
    Keep,
    Folder(Option<Uuid>),
}

pub struct FieldworkService;

impl FieldworkService {
    fn open(ctx: &AppContext, row: FieldworkRow) -> Result<Item, ApiError> {
        let name = ctx.cipher.dec_str(&row.name)?;
        Ok(Item { row, name })
    }

    /// One path segment: control characters and path separators removed, not "." or "..".
    pub fn clean_name(name: &str) -> Result<String, ApiError> {
        let cleaned: String = name
            .chars()
            .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
            .collect();
        let cleaned = cleaned.trim();
        if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
            return Err(ApiError::field("name", "Enter a name."));
        }
        if cleaned.chars().count() > MAX_NAME_CHARS {
            return Err(ApiError::field(
                "name",
                format!("Names can have at most {MAX_NAME_CHARS} characters."),
            ));
        }
        Ok(cleaned.to_string())
    }

    fn item_json(item: &Item, users: &HashMap<Uuid, User>) -> Value {
        json!({
            "id": item.row.id,
            "created": item.row.created,
            "updated": item.row.updated,
            "parent": item.row.parent_id,
            "kind": item.row.kind,
            "name": item.name,
            "size": item.row.size,
            "created_by": item.row.created_by_id.and_then(|u| users.get(&u)).map(User::short_json),
        })
    }

    async fn items_json(ctx: &AppContext, items: &[Item]) -> Result<Vec<Value>, ApiError> {
        let ids: Vec<Uuid> = items.iter().filter_map(|i| i.row.created_by_id).collect();
        let users = ProjectService::load_users(ctx, &ids).await?;
        Ok(items.iter().map(|i| Self::item_json(i, &users)).collect())
    }

    async fn one_json(ctx: &AppContext, item: Item) -> Result<Value, ApiError> {
        Ok(Self::items_json(ctx, &[item]).await?.remove(0))
    }

    /// Every item of a visible project (folders and files, flat; `parent` links them).
    pub async fn list(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
    ) -> Result<Vec<Value>, ApiError> {
        let project = ProjectService::get_visible(ctx, caller, project_id).await?;
        let items = axiom_db::fieldwork::list(&ctx.db.pool, project.id())
            .await?
            .into_iter()
            .map(|r| Self::open(ctx, r))
            .collect::<Result<Vec<_>, _>>()?;
        Self::items_json(ctx, &items).await
    }

    async fn get(ctx: &AppContext, project: &Project, id: Uuid) -> Result<Item, ApiError> {
        let row = axiom_db::fieldwork::get(&ctx.db.pool, project.id(), id)
            .await?
            .ok_or_else(ApiError::not_found)?;
        Self::open(ctx, row)
    }

    /// The target folder exists in this project.
    async fn check_folder(
        ctx: &AppContext,
        project: &Project,
        parent: Option<Uuid>,
    ) -> Result<(), ApiError> {
        if let Some(p) = parent {
            let row = axiom_db::fieldwork::get(&ctx.db.pool, project.id(), p).await?;
            if row.as_ref().is_none_or(|r| r.kind != FOLDER) {
                return Err(ApiError::field(
                    "parent",
                    "The target folder does not exist.",
                ));
            }
        }
        Ok(())
    }

    async fn taken(
        ctx: &AppContext,
        project: &Project,
        parent: Option<Uuid>,
        name: &str,
        except: Option<Uuid>,
    ) -> Result<bool, ApiError> {
        Ok(axiom_db::fieldwork::name_exists(
            &ctx.db.pool,
            project.id(),
            parent,
            &name_digest(ctx, name).await?,
            except,
        )
        .await?)
    }

    pub async fn create_folder(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        parent: Option<Uuid>,
        name: &str,
    ) -> Result<Value, ApiError> {
        ProjectService::get_writable(ctx, caller, project_id).await?;
        let (project, _batch) = ProjectService::begin_change(ctx, project_id).await?;
        let name = Self::clean_name(name)?;
        Self::check_folder(ctx, &project, parent).await?;
        if Self::taken(ctx, &project, parent, &name, None).await? {
            return Err(ApiError::field(
                "name",
                format!("“{name}” already exists in this folder."),
            ));
        }
        let row = axiom_db::fieldwork::insert(
            &ctx.db.pool,
            &NewItem {
                project_id: project.id(),
                parent_id: parent,
                kind: FOLDER,
                name: &ctx.cipher.enc_str(&name)?,
                name_hash: &name_digest(ctx, &name).await?,
                file: None,
                size: 0,
                created_by_id: Some(caller.id()),
            },
        )
        .await?;
        Self::one_json(ctx, Item { row, name }).await
    }

    /// `report (2).pdf` style names until one is free in the folder.
    async fn free_name(
        ctx: &AppContext,
        project: &Project,
        parent: Option<Uuid>,
        name: &str,
    ) -> Result<String, ApiError> {
        let (stem, ext) = match name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() && e.len() <= 10 => (s.to_string(), format!(".{e}")),
            _ => (name.to_string(), String::new()),
        };
        let mut candidate = name.to_string();
        let mut n = 2;
        while Self::taken(ctx, project, parent, &candidate, None).await? {
            candidate = format!("{stem} ({n}){ext}");
            n += 1;
        }
        Ok(candidate)
    }

    /// Stores an uploaded file in a folder; a taken name gets a number (`scan (2).xml`).
    pub async fn upload(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        parent: Option<Uuid>,
        name: &str,
        data: Vec<u8>,
    ) -> Result<Value, ApiError> {
        ProjectService::get_writable(ctx, caller, project_id).await?;
        if data.len() > MAX_UPLOAD_BYTES {
            return Err(ApiError::field("file", "The file is too large."));
        }
        let name = Self::clean_name(name)?;
        // Nobody waits for the project while the content is written.
        let key = Storage::new_key();
        ctx.storages
            .files
            .put(&key, &data)
            .await
            .map_err(ApiError::internal)?;
        let size = data.len() as i64;
        match Self::insert_file(ctx, caller, project_id, parent, &name, &key, size).await {
            Ok(item) => Self::one_json(ctx, item).await,
            Err(e) => {
                Self::free_storage(ctx, &[key]).await;
                Err(e)
            }
        }
    }

    async fn insert_file(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        parent: Option<Uuid>,
        name: &str,
        key: &str,
        size: i64,
    ) -> Result<Item, ApiError> {
        let (project, _batch) = ProjectService::begin_change(ctx, project_id).await?;
        Self::check_folder(ctx, &project, parent).await?;
        let name = Self::free_name(ctx, &project, parent, name).await?;
        let row = axiom_db::fieldwork::insert(
            &ctx.db.pool,
            &NewItem {
                project_id: project.id(),
                parent_id: parent,
                kind: FILE,
                name: &ctx.cipher.enc_str(&name)?,
                name_hash: &name_digest(ctx, &name).await?,
                file: Some(key),
                size,
                created_by_id: Some(caller.id()),
            },
        )
        .await?;
        Ok(Item { row, name })
    }

    /// Renames and/or moves an item.
    pub async fn update(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        id: Uuid,
        name: Option<&str>,
        target: Target,
    ) -> Result<Value, ApiError> {
        ProjectService::get_writable(ctx, caller, project_id).await?;
        let (project, _batch) = ProjectService::begin_change(ctx, project_id).await?;
        let item = Self::get(ctx, &project, id).await?;
        let name = match name {
            Some(n) => Self::clean_name(n)?,
            None => item.name.clone(),
        };
        let parent = match target {
            Target::Keep => item.row.parent_id,
            Target::Folder(p) => p,
        };
        if parent != item.row.parent_id {
            Self::check_folder(ctx, &project, parent).await?;
            if let Some(p) = parent {
                let below = axiom_db::fieldwork::subtree(&ctx.db.pool, project.id(), id).await?;
                if below.iter().any(|r| r.id == p) {
                    return Err(ApiError::field(
                        "parent",
                        "A folder cannot be moved into itself or one of its subfolders.",
                    ));
                }
            }
        }
        if Self::taken(ctx, &project, parent, &name, Some(id)).await? {
            return Err(ApiError::field(
                "name",
                format!("“{name}” already exists in that folder."),
            ));
        }
        let row = axiom_db::fieldwork::update(
            &ctx.db.pool,
            project.id(),
            id,
            parent,
            &ctx.cipher.enc_str(&name)?,
            &name_digest(ctx, &name).await?,
        )
        .await?
        .ok_or_else(ApiError::not_found)?;
        Self::one_json(ctx, Item { row, name }).await
    }

    /// Deletes an item (folders with their contents).
    pub async fn delete(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        id: Uuid,
    ) -> Result<(), ApiError> {
        ProjectService::get_writable(ctx, caller, project_id).await?;
        let (project, _batch) = ProjectService::begin_change(ctx, project_id).await?;
        Self::get(ctx, &project, id).await?;
        let keys = axiom_db::fieldwork::delete(&ctx.db.pool, project.id(), id).await?;
        Self::free_storage(ctx, &keys).await;
        Ok(())
    }

    async fn free_storage(ctx: &AppContext, keys: &[String]) {
        for k in keys {
            if let Err(e) = ctx.storages.files.delete(k).await {
                tracing::warn!("could not delete fieldwork object {k}: {e}");
            }
        }
    }

    /// Removes the stored files of a project that is being deleted (call before deleting the
    /// project: the rows go with it).
    pub async fn delete_project_files(ctx: &AppContext, project_id: Uuid) -> Result<(), ApiError> {
        let keys = axiom_db::fieldwork::file_keys(&ctx.db.pool, project_id).await?;
        Self::free_storage(ctx, &keys).await;
        Ok(())
    }

    /// A file's name and content.
    pub async fn download(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        id: Uuid,
    ) -> Result<(String, Vec<u8>), ApiError> {
        let project = ProjectService::get_visible(ctx, caller, project_id).await?;
        let item = Self::get(ctx, &project, id).await?;
        let key = item
            .row
            .storage_key
            .as_deref()
            .ok_or_else(|| ApiError::validation("Folders are downloaded as an archive."))?;
        let data = ctx.storages.files.get(key).await.map_err(|e| match e {
            axiom_storage::StorageError::NotFound => ApiError::not_found(),
            other => ApiError::internal(other),
        })?;
        Ok((item.name, data))
    }

    /// A folder (everything with `None`) as `.tar.gz`; entries are `<folder>/<path>`
    /// (`fieldwork/<path>` for everything).
    pub async fn archive(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        folder: Option<Uuid>,
    ) -> Result<(String, Vec<u8>), ApiError> {
        let project = ProjectService::get_visible(ctx, caller, project_id).await?;
        let rows = match folder {
            Some(id) => {
                let rows = axiom_db::fieldwork::subtree(&ctx.db.pool, project.id(), id).await?;
                if rows.first().is_none_or(|r| r.kind != FOLDER) {
                    return Err(ApiError::not_found());
                }
                rows
            }
            None => axiom_db::fieldwork::list(&ctx.db.pool, project.id()).await?,
        };
        let items: Vec<Item> = rows
            .into_iter()
            .map(|r| Self::open(ctx, r))
            .collect::<Result<_, _>>()?;
        let by_id: HashMap<Uuid, &Item> = items.iter().map(|i| (i.row.id, i)).collect();
        let root_name = match folder {
            Some(id) => by_id
                .get(&id)
                .map(|i| i.name.clone())
                .ok_or_else(ApiError::not_found)?,
            None => "fieldwork".to_string(),
        };
        let path_of = |item: &Item| {
            let mut parts = vec![item.name.clone()];
            let mut cur = item.row.parent_id;
            while let Some(p) = cur {
                // Older versions could move two folders into each other.
                if Some(p) == folder || parts.len() > items.len() {
                    break;
                }
                match by_id.get(&p) {
                    Some(parent) => {
                        parts.push(parent.name.clone());
                        cur = parent.row.parent_id;
                    }
                    None => break,
                }
            }
            parts.reverse();
            parts.join("/")
        };
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut tar = tar::Builder::new(gz);
        for item in &items {
            if Some(item.row.id) == folder {
                continue;
            }
            let path = format!("{root_name}/{}", path_of(item));
            let mut header = tar::Header::new_gnu();
            header.set_mtime(item.row.updated.timestamp().max(0) as u64);
            if item.row.kind == FOLDER {
                header.set_entry_type(tar::EntryType::Directory);
                header.set_mode(0o755);
                header.set_size(0);
                tar.append_data(&mut header, format!("{path}/"), std::io::empty())
                    .map_err(ApiError::internal)?;
            } else if let Some(key) = &item.row.storage_key {
                let data = ctx
                    .storages
                    .files
                    .get(key)
                    .await
                    .map_err(ApiError::internal)?;
                header.set_mode(0o644);
                header.set_size(data.len() as u64);
                tar.append_data(&mut header, &path, data.as_slice())
                    .map_err(ApiError::internal)?;
            }
        }
        let mut gz = tar.into_inner().map_err(ApiError::internal)?;
        gz.flush().map_err(ApiError::internal)?;
        Ok((
            format!("{root_name}.tar.gz"),
            gz.finish().map_err(ApiError::internal)?,
        ))
    }
}
