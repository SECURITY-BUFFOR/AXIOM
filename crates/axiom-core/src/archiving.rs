//! Archiving of finished projects with key splitting (spec S10).
//!
//! Archiving exports the project with notes, comments, fieldwork and every file
//! ([`crate::import_export::projects::project_object`]), encrypts the export with a fresh random
//! AES-256 key (S09 container) and stores it in the "archived" storage area. The key is split
//! with Shamir's scheme into one share per key holder, any `ARCHIVING_THRESHOLD` of which
//! recover it. Key holders are the project members (when `PROJECT_MEMBERS_CAN_ARCHIVE_PROJECTS`
//! is on) and the global archivers, as long as they are active and have an enabled OpenPGP key.
//! Each share is wrapped in a small JSON text (the *key part*: format, archive id, key part id,
//! share in base64) and encrypted to the holder's newest enabled key. The server keeps only the
//! OpenPGP messages and, per key part, `SHA3-256(key part id ‖ share)` to recognise a genuine
//! share later. The project is then removed.
//!
//! Restoring: each holder fetches their OpenPGP message, decrypts it with their private key
//! (outside AXIOM) and submits the text. Submitted shares are kept sealed with the server key
//! until the threshold is reached; then the key is recombined, the archive decrypted and
//! imported (ids kept), the project marked finished again, and the archive deleted. Shares of a
//! restore that makes no progress for [`STALE_RESTORE_DAYS`] days are forgotten (periodic task
//! `reset_stale_archive_restores`).
//!
//! Automatic archiving and deletion (periodic task `auto_archive_and_delete`):
//! * `AUTOMATICALLY_ARCHIVE_PROJECTS_AFTER` days after a project was finished it is archived
//!   (skipped while it lacks enough key holders);
//! * `AUTOMATICALLY_DELETE_PROJECTS_AFTER` days after an archive was made it is deleted; when
//!   automatic archiving is off, finished projects are deleted that many days after they were
//!   finished (with automatic archiving on they are archived instead, never deleted unarchived).

use std::collections::HashMap;

use axiom_crypto::{EncryptionKey, KeyRing};
use axiom_db::archive::{ArchiveRow, KeyPartRow, NewArchive, NewKeyPart};
use axiom_db::projects::ProjectRow;
use axiom_db::public_keys::PublicKeyRow;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::access::Caller;
use crate::audit::{self, Event, Subject};
use crate::collab;
use crate::import_export::projects::Scope;
use crate::import_export::{self, ArchiveWriter, ImportOptions};
use crate::notifications::{self, Message};
use crate::pagination::{Page, PageRequest};
use crate::projects::{Project, ProjectService};
use crate::users::{User, UserService};
use crate::{ApiError, AppContext, events};

/// Format id inside the decrypted key part text.
pub const KEY_PART_FORMAT: &str = "axiom-archive-key-part/v1";
/// A restore whose last released share is older than this is reset.
pub const STALE_RESTORE_DAYS: i64 = 3;
/// Key id written into the archive's container header.
const ARCHIVE_KEY_ID: &str = "archive";

const NOT_GENUINE: &str = "This is not the decrypted key part of this archive. Paste the complete \
     decrypted text of the message for this key part.";

/// Archiving and restoring keep a connection to the database all the time, and the whole project
/// in memory.
static ONE_AT_A_TIME: Semaphore = Semaphore::const_new(1);

fn threshold(ctx: &AppContext) -> usize {
    ctx.config
        .get_u64("ARCHIVING_THRESHOLD")
        .unwrap_or(2)
        .clamp(1, 255) as usize
}

fn days_setting(ctx: &AppContext, id: &str) -> Option<i64> {
    ctx.config
        .get_u64(id)
        .filter(|d| *d > 0)
        .map(|d| d.min(365 * 1000) as i64)
}

fn archive_after_days(ctx: &AppContext) -> Option<i64> {
    days_setting(ctx, "AUTOMATICALLY_ARCHIVE_PROJECTS_AFTER")
}

fn delete_after_days(ctx: &AppContext) -> Option<i64> {
    days_setting(ctx, "AUTOMATICALLY_DELETE_PROJECTS_AFTER")
}

/// When a finished project will be deleted automatically (`delete_date` of the project JSON).
pub fn project_delete_date(ctx: &AppContext, p: &Project) -> Option<NaiveDate> {
    if !p.row.readonly || archive_after_days(ctx).is_some() {
        return None;
    }
    let days = delete_after_days(ctx)?;
    // As in `axiom_db::archive::finished_projects_before`.
    Some((p.row.finished?.max(p.row.created) + Duration::days(days)).date_naive())
}

fn share_digest(part_id: Uuid, share: &[u8]) -> Vec<u8> {
    let mut msg = Vec::with_capacity(16 + share.len());
    msg.extend_from_slice(part_id.as_bytes());
    msg.extend_from_slice(share);
    axiom_crypto::hash::sha3_256(&msg)
}

/// A user who can receive a key part, with the key it would be encrypted to.
struct Candidate {
    user: User,
    is_member: bool,
    key: Option<PublicKeyRow>,
}

impl Candidate {
    fn allowed(&self, ctx: &AppContext) -> bool {
        self.user.is_active
            && (self.user.is_global_archiver
                || (self.is_member && ctx.config.get_bool("PROJECT_MEMBERS_CAN_ARCHIVE_PROJECTS")))
    }

    fn can_restore(&self, ctx: &AppContext) -> bool {
        self.allowed(ctx) && self.key.is_some()
    }
}

/// Members and global archivers, members first.
async fn candidates(ctx: &AppContext, p: &Project) -> Result<Vec<Candidate>, ApiError> {
    let members = ProjectService::members(ctx, &[p.id()])
        .await?
        .remove(&p.id())
        .unwrap_or_default();
    let mut out: Vec<Candidate> = members
        .into_iter()
        .map(|m| Candidate {
            user: m.user,
            is_member: true,
            key: None,
        })
        .collect();
    let archivers: Vec<Uuid> = axiom_db::archive::global_archivers(&ctx.db.pool)
        .await?
        .into_iter()
        .filter(|id| !out.iter().any(|c| c.user.id == *id))
        .collect();
    for user in UserService::get_many(ctx, &archivers).await? {
        out.push(Candidate {
            user,
            is_member: false,
            key: None,
        });
    }
    for c in &mut out {
        // The newest one that still works: keys expire after they were registered.
        let mut keys = axiom_db::public_keys::list_for_user(&ctx.db.pool, c.user.id).await?;
        keys.sort_by_key(|k| std::cmp::Reverse((k.created, k.id)));
        c.key = keys
            .into_iter()
            .find(|k| k.enabled && axiom_crypto::openpgp::is_usable(&k.armored));
    }
    Ok(out)
}

/// Archiving is allowed for superusers (admin mode), global archivers and, when the setting
/// allows it, members.
fn may_archive(ctx: &AppContext, caller: &Caller, candidates: &[Candidate]) -> bool {
    caller.is_admin()
        || caller.user.is_global_archiver
        || (ctx.config.get_bool("PROJECT_MEMBERS_CAN_ARCHIVE_PROJECTS")
            && candidates
                .iter()
                .any(|c| c.is_member && c.user.id == caller.id()))
}

/// `GET …/archive-check/`: who would hold key parts and whether the project can be archived.
pub async fn check(ctx: &AppContext, caller: &Caller, project_id: Uuid) -> Result<Value, ApiError> {
    let p = ProjectService::get_visible(ctx, caller, project_id).await?;
    let candidates = candidates(ctx, &p).await?;
    let threshold = threshold(ctx);
    let users: Vec<Value> = candidates
        .iter()
        .map(|c| {
            let mut v = c.user.short_json();
            let o = v.as_object_mut().expect("short_json is an object");
            o.insert("is_project_member".into(), json!(c.is_member));
            o.insert(
                "is_global_archiver".into(),
                json!(c.user.is_global_archiver),
            );
            o.insert("can_restore".into(), json!(c.can_restore(ctx)));
            v
        })
        .collect();
    let permission = may_archive(ctx, caller, &candidates);
    let finished = p.row.readonly;
    let holders = candidates.iter().filter(|c| c.can_restore(ctx)).count();
    let enough = holders >= threshold;
    Ok(json!({
        "threshold": threshold,
        "users": users,
        "can_archive": permission && finished && enough,
        "reasons": {
            "permission": permission,
            "finished": finished,
            "enough_key_holders": enough,
        },
    }))
}

/// `POST …/archive/`: archives a finished project and removes it.
pub async fn archive(
    ctx: &AppContext,
    caller: &Caller,
    project_id: Uuid,
) -> Result<Value, ApiError> {
    let p = ProjectService::get_visible(ctx, caller, project_id).await?;
    let candidates = candidates(ctx, &p).await?;
    if !may_archive(ctx, caller, &candidates) {
        return Err(ApiError::denied());
    }
    if !p.row.readonly {
        return Err(ApiError::validation(
            "Only finished projects can be archived. Mark the project as finished first.",
        ));
    }
    let row = archive_project(ctx, Some(&caller.user), &p, candidates).await?;
    archive_json(ctx, row).await
}

/// Archives `p` for its key holders and removes the project (`actor` `None`: automatic).
async fn archive_project(
    ctx: &AppContext,
    actor: Option<&User>,
    p: &Project,
    candidates: Vec<Candidate>,
) -> Result<ArchiveRow, ApiError> {
    let _turn = ONE_AT_A_TIME.acquire().await.map_err(ApiError::internal)?;
    // No other server archives it at the same time; the project must still exist once it holds.
    let mut lock = ctx.db.pool.begin().await.map_err(axiom_db::DbError::from)?;
    if !axiom_db::archive::try_lock_project(&mut lock, p.id()).await? {
        return Err(ApiError::conflict("The project is being archived already."));
    }
    let p = &ProjectService::load(ctx, p.id()).await?;
    let row = archive_locked(ctx, actor, p, candidates).await?;
    lock.commit().await.map_err(axiom_db::DbError::from)?;
    Ok(row)
}

/// Opens the stored archive as a restore does: once the project is gone, nothing else is left.
async fn check_stored(
    ctx: &AppContext,
    storage_key: &str,
    export: Zeroizing<Vec<u8>>,
    shares: &[Vec<u8>],
) -> Result<(), ApiError> {
    let read = open_stored(ctx, storage_key, shares).await;
    if !read.is_ok_and(|r| r.as_slice() == export.as_slice()) {
        return Err(ApiError::internal("the stored archive cannot be read back"));
    }
    crate::tarball::open(export, crate::tarball::Limits::none()).await?;
    Ok(())
}

async fn remove_stored(ctx: &AppContext, storage_key: &str) {
    if let Err(e) = ctx.storages.archived.delete(storage_key).await {
        tracing::warn!("stored archive {storage_key} not removed: {e}");
    }
}

/// Removes a finished project, unless it was reopened or changed since `p` was loaded.
async fn remove_unchanged(ctx: &AppContext, p: &Project) -> Result<bool, ApiError> {
    let batch = collab::begin(ctx, p.id()).await?;
    let now = ProjectService::load(ctx, p.id()).await?;
    let same = |r: &ProjectRow| (r.readonly, r.finished, r.updated);
    if !now.row.readonly || same(&now.row) != same(&p.row) {
        return Ok(false);
    }
    ProjectService::remove(ctx, &now).await?;
    drop(batch);
    Ok(true)
}

async fn archive_locked(
    ctx: &AppContext,
    actor: Option<&User>,
    p: &Project,
    candidates: Vec<Candidate>,
) -> Result<ArchiveRow, ApiError> {
    let threshold = threshold(ctx);
    let notify_members: Vec<Uuid> = candidates
        .iter()
        .filter(|c| c.is_member)
        .map(|c| c.user.id)
        .collect();
    let holders: Vec<(User, PublicKeyRow)> = candidates
        .into_iter()
        .filter(|c| c.can_restore(ctx))
        .filter_map(|c| c.key.map(|k| (c.user, k)))
        .collect();
    if holders.len() < threshold {
        return Err(ApiError::validation(format!(
            "Archiving needs at least {threshold} users with an OpenPGP key who may restore the \
             project; {} have one.",
            holders.len()
        )));
    }

    // Export with everything, encrypted with a key that exists only as shares afterwards.
    let mut writer = ArchiveWriter::start();
    let object =
        import_export::projects::project_object(ctx, &mut writer, p, Scope::Archive).await?;
    writer.add_json(p.id(), object).await;
    let export = Zeroizing::new(writer.finish().await?);
    let key = EncryptionKey::generate(ARCHIVE_KEY_ID);
    let sealed =
        axiom_crypto::container::encrypt_with_key(&key, &export).map_err(ApiError::internal)?;
    let shares = Zeroizing::new(
        axiom_crypto::shamir::split(key.key.as_ref(), threshold, holders.len())
            .map_err(ApiError::internal)?,
    );
    drop(key);

    let archive_id = Uuid::new_v4();
    let mut parts: Vec<(Uuid, String, Vec<u8>, &User, &PublicKeyRow)> = Vec::new();
    for ((user, pk), share) in holders.iter().zip(shares.iter()) {
        let part_id = Uuid::new_v4();
        let text = Zeroizing::new(
            json!({
                "format": KEY_PART_FORMAT,
                "archive": archive_id,
                "key_part": part_id,
                "share": B64.encode(share),
            })
            .to_string(),
        );
        let message =
            axiom_crypto::openpgp::encrypt(&pk.armored, text.as_bytes()).map_err(|e| {
                ApiError::validation(format!(
                    "The OpenPGP key “{}” of {} cannot be used: {e}",
                    pk.name, user.username
                ))
            })?;
        parts.push((part_id, message, share_digest(part_id, share), user, pk));
    }

    let storage_key = axiom_storage::Storage::new_key();
    ctx.storages
        .archived
        .put(&storage_key, &sealed)
        .await
        .map_err(ApiError::internal)?;
    if let Err(e) = check_stored(ctx, &storage_key, export, &shares[..threshold]).await {
        remove_stored(ctx, &storage_key).await;
        return Err(e);
    }
    let new_parts: Vec<NewKeyPart> = parts
        .iter()
        .map(|(id, message, digest, user, pk)| NewKeyPart {
            id: *id,
            user_id: user.id,
            public_key_id: pk.id,
            to_holder: message,
            share_digest: digest,
        })
        .collect();
    let stored = axiom_db::archive::insert(
        &ctx.db.pool,
        &NewArchive {
            id: archive_id,
            name: &ctx.cipher.enc_str(&p.name)?,
            tags: &p.row.tags,
            threshold: threshold as i32,
            storage_key: &storage_key,
        },
        &new_parts,
    )
    .await;
    let row = match stored {
        Ok(r) => r,
        Err(e) => {
            remove_stored(ctx, &storage_key).await;
            return Err(e.into());
        }
    };
    if !remove_unchanged(ctx, p).await? {
        axiom_db::archive::delete(&ctx.db.pool, row.id).await?;
        remove_stored(ctx, &storage_key).await;
        return Err(ApiError::conflict(
            "The project was changed while it was being archived. It is still there.",
        ));
    }

    let mut notify: Vec<Uuid> = notify_members;
    for (u, _) in &holders {
        if !notify.contains(&u.id) {
            notify.push(u.id);
        }
    }
    notify.retain(|u| Some(*u) != actor.map(|a| a.id));
    let by = match actor {
        Some(a) => format!("{} archived the project.", a.name()),
        None => "The project was archived automatically.".to_string(),
    };
    notifications::notify(
        ctx,
        &notify,
        "archived",
        Some(p.id()),
        None,
        &Message {
            title: format!("{} was archived", p.name),
            text: format!(
                "{by} Restoring it needs {threshold} of its {} key holders.",
                holders.len()
            ),
            link_url: Some("/projects/archived".into()),
        },
    )
    .await;
    audit::record(
        ctx,
        Event::ProjectArchived,
        actor,
        Some(Subject::project(p.id(), &p.name)),
        json!({"archive": archive_id, "threshold": threshold,
               "key_holders": holders.iter().map(|(u, _)| u.id).collect::<Vec<_>>()}),
    )
    .await;
    events::emit(
        ctx,
        "project.archived",
        Some(p.id()),
        None,
        actor.map(|a| a.id),
        json!({"archive": archive_id}),
    );
    Ok(row)
}

// ---- reading archives ----

/// Archives the caller can see: those they hold a key part of; superusers (admin mode) see all.
fn viewer(caller: &Caller) -> Option<Uuid> {
    (!caller.is_admin()).then(|| caller.id())
}

async fn load_visible(
    ctx: &AppContext,
    caller: &Caller,
    id: Uuid,
) -> Result<(ArchiveRow, Vec<KeyPartRow>), ApiError> {
    let row = axiom_db::archive::get(&ctx.db.pool, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let parts = axiom_db::archive::parts(&ctx.db.pool, &[id]).await?;
    if !caller.is_admin() && !parts.iter().any(|k| k.user_id == caller.id()) {
        return Err(ApiError::not_found());
    }
    Ok((row, parts))
}

fn part_json(k: &KeyPartRow, users: &HashMap<Uuid, User>) -> Value {
    json!({
        "id": k.id,
        "created": k.created,
        "updated": k.released.unwrap_or(k.created),
        "user": users.get(&k.user_id).map(User::short_json),
        "is_decrypted": k.released.is_some(),
        "decrypted_at": k.released,
    })
}

fn inactivity_date(parts: &[KeyPartRow]) -> Option<DateTime<Utc>> {
    parts
        .iter()
        .filter_map(|k| k.released)
        .max()
        .map(|t| t + Duration::days(STALE_RESTORE_DAYS))
}

fn archive_value(
    ctx: &AppContext,
    row: &ArchiveRow,
    parts: &[KeyPartRow],
    users: &HashMap<Uuid, User>,
) -> Result<Value, ApiError> {
    let delete_date =
        delete_after_days(ctx).map(|d| (row.created + Duration::days(d)).date_naive());
    Ok(json!({
        "id": row.id,
        "created": row.created,
        "updated": row.updated,
        "name": ctx.cipher.dec_str(&row.name)?,
        "tags": row.tags,
        "threshold": row.threshold,
        "key_parts": parts.iter().map(|k| part_json(k, users)).collect::<Vec<_>>(),
        "reencrypt_key_parts_after_inactivity_date": inactivity_date(parts),
        "delete_date": delete_date,
    }))
}

async fn archive_json(ctx: &AppContext, row: ArchiveRow) -> Result<Value, ApiError> {
    let parts = axiom_db::archive::parts(&ctx.db.pool, &[row.id]).await?;
    let users =
        ProjectService::load_users(ctx, &parts.iter().map(|k| k.user_id).collect::<Vec<_>>())
            .await?;
    archive_value(ctx, &row, &parts, &users)
}

/// `GET /archivedprojects/`: newest first; `search` matches name and tags.
pub async fn list(
    ctx: &AppContext,
    caller: &Caller,
    search: Option<&str>,
    page: PageRequest,
) -> Result<Page<Value>, ApiError> {
    let rows = axiom_db::archive::list(&ctx.db.pool, viewer(caller)).await?;
    let mut named = Vec::with_capacity(rows.len());
    for r in rows {
        let name = ctx.cipher.dec_str(&r.name)?;
        named.push((r, name));
    }
    if let Some(needle) = search.map(str::trim).filter(|s| !s.is_empty()) {
        let needle = needle.to_lowercase();
        named.retain(|(r, name)| {
            name.to_lowercase().contains(&needle)
                || r.tags.iter().any(|t| t.to_lowercase().contains(&needle))
        });
    }
    let page = page.slice(named.into_iter().map(|(r, _)| r).collect::<Vec<_>>());
    let ids: Vec<Uuid> = page.items.iter().map(|r| r.id).collect();
    let parts = axiom_db::archive::parts(&ctx.db.pool, &ids).await?;
    let users =
        ProjectService::load_users(ctx, &parts.iter().map(|k| k.user_id).collect::<Vec<_>>())
            .await?;
    let mut by_archive: HashMap<Uuid, Vec<KeyPartRow>> = HashMap::new();
    for k in parts {
        by_archive.entry(k.archive_id).or_default().push(k);
    }
    let mut items = Vec::with_capacity(page.items.len());
    for r in &page.items {
        let parts = by_archive.remove(&r.id).unwrap_or_default();
        items.push(archive_value(ctx, r, &parts, &users)?);
    }
    Ok(Page {
        items,
        next: page.next,
        previous: page.previous,
    })
}

pub async fn get(ctx: &AppContext, caller: &Caller, id: Uuid) -> Result<Value, ApiError> {
    let (row, _) = load_visible(ctx, caller, id).await?;
    archive_json(ctx, row).await
}

pub async fn tags(ctx: &AppContext, caller: &Caller) -> Result<Vec<String>, ApiError> {
    Ok(axiom_db::archive::tags(&ctx.db.pool, viewer(caller)).await?)
}

pub async fn key_parts(
    ctx: &AppContext,
    caller: &Caller,
    id: Uuid,
) -> Result<Vec<Value>, ApiError> {
    let (_, parts) = load_visible(ctx, caller, id).await?;
    let users =
        ProjectService::load_users(ctx, &parts.iter().map(|k| k.user_id).collect::<Vec<_>>())
            .await?;
    Ok(parts.iter().map(|k| part_json(k, &users)).collect())
}

pub async fn key_part(
    ctx: &AppContext,
    caller: &Caller,
    id: Uuid,
    part_id: Uuid,
) -> Result<Value, ApiError> {
    let (_, parts) = load_visible(ctx, caller, id).await?;
    let part = parts
        .iter()
        .find(|k| k.id == part_id)
        .ok_or_else(ApiError::not_found)?;
    let users = ProjectService::load_users(ctx, &[part.user_id]).await?;
    Ok(part_json(part, &users))
}

/// A key part of a visible archive that belongs to the caller (403 for other holders' parts).
async fn own_part(
    ctx: &AppContext,
    caller: &Caller,
    id: Uuid,
    part_id: Uuid,
) -> Result<KeyPartRow, ApiError> {
    let (_, parts) = load_visible(ctx, caller, id).await?;
    let part = parts
        .into_iter()
        .find(|k| k.id == part_id)
        .ok_or_else(ApiError::not_found)?;
    if part.user_id != caller.id() {
        return Err(ApiError::permission_denied(
            "Only the holder of a key part can release it.",
        ));
    }
    Ok(part)
}

/// `GET …/keyparts/<id>/public-key-encrypted-data/`: the OpenPGP message for the holder.
pub async fn encrypted_data(
    ctx: &AppContext,
    caller: &Caller,
    id: Uuid,
    part_id: Uuid,
) -> Result<Vec<Value>, ApiError> {
    let part = own_part(ctx, caller, id, part_id).await?;
    let key = axiom_db::public_keys::get(&ctx.db.pool, part.user_id, part.public_key_id).await?;
    Ok(vec![json!({
        "id": part.id,
        "created": part.created,
        "updated": part.created,
        "public_key": key.as_ref().map(crate::public_keys::key_json),
        "encrypted_data": part.to_holder,
    })])
}

/// The share inside a decrypted key part text, if it is genuine for this key part.
fn parse_released(text: &str, archive_id: Uuid, part: &KeyPartRow) -> Option<Zeroizing<Vec<u8>>> {
    let v: Value = serde_json::from_str(text.trim()).ok()?;
    let same_id = |key: &str, id: Uuid| {
        v.get(key)
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok())
            == Some(id)
    };
    if v.get("format").and_then(Value::as_str) != Some(KEY_PART_FORMAT)
        || !same_id("archive", archive_id)
        || !same_id("key_part", part.id)
    {
        return None;
    }
    let share = Zeroizing::new(B64.decode(v.get("share")?.as_str()?).ok()?);
    axiom_crypto::hash::constant_time_eq(&share_digest(part.id, &share), &part.share_digest)
        .then_some(share)
}

/// `POST …/keyparts/<id>/decrypt/ {data}`: releases the caller's share; restores the project
/// once enough shares are released.
pub async fn release(
    ctx: &AppContext,
    caller: &Caller,
    id: Uuid,
    part_id: Uuid,
    data: &str,
) -> Result<Value, ApiError> {
    let part = own_part(ctx, caller, id, part_id).await?;
    let share =
        parse_released(data, id, &part).ok_or_else(|| ApiError::field("data", NOT_GENUINE))?;
    let sealed = ctx.cipher.enc_bytes(&share)?;

    let _turn = ONE_AT_A_TIME.acquire().await.map_err(ApiError::internal)?;
    // Serialise releases of one archive: the row stays locked until the restore is done.
    let mut tx = ctx.db.pool.begin().await.map_err(axiom_db::DbError::from)?;
    let row = axiom_db::archive::lock(&mut tx, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let first = row.restore_started.is_none();
    axiom_db::archive::release(&mut tx, id, part_id, &sealed).await?;
    let parts = axiom_db::archive::parts(&mut *tx, &[id]).await?;
    let released: Vec<&KeyPartRow> = parts
        .iter()
        .filter(|k| k.released_share.is_some())
        .collect();
    let name = ctx.cipher.dec_str(&row.name)?;
    if released.len() < row.threshold.max(1) as usize {
        tx.commit().await.map_err(axiom_db::DbError::from)?;
        if first {
            let others: Vec<Uuid> = parts
                .iter()
                .map(|k| k.user_id)
                .filter(|u| *u != caller.id())
                .collect();
            notifications::notify(
                ctx,
                &others,
                "archive_restore",
                None,
                None,
                &Message {
                    title: format!("Restore of {name} started"),
                    text: format!(
                        "{} released their key part. {} key parts are needed to restore the \
                         project.",
                        caller.user.name(),
                        row.threshold
                    ),
                    link_url: Some("/projects/archived".into()),
                },
            )
            .await;
        }
        return Ok(json!({"status": "key-part-decrypted", "project_id": null}));
    }

    let mut shares: Vec<Vec<u8>> = Vec::with_capacity(released.len());
    for k in &released {
        let s = k.released_share.as_deref().expect("filtered above");
        shares.push(ctx.cipher.dec_bytes(s)?);
    }
    let shares = Zeroizing::new(shares);
    let project = restore(ctx, caller, &row, &shares).await?;
    axiom_db::archive::delete(&mut *tx, id).await?;
    tx.commit().await.map_err(axiom_db::DbError::from)?;
    if let Err(e) = ctx.storages.archived.delete(&row.storage_key).await {
        tracing::warn!("restored archive {id}: stored file not removed: {e}");
    }

    let holders: Vec<Uuid> = parts
        .iter()
        .map(|k| k.user_id)
        .filter(|u| *u != caller.id())
        .collect();
    notifications::notify(
        ctx,
        &holders,
        "restored",
        Some(project.id()),
        None,
        &Message {
            title: format!("{} was restored", project.name),
            text: format!(
                "{} completed the restore of the archived project.",
                caller.user.name()
            ),
            link_url: Some(project.link("")),
        },
    )
    .await;
    audit::record(
        ctx,
        Event::ProjectRestored,
        Some(&caller.user),
        Some(Subject::project(project.id(), &project.name)),
        json!({"archive": id}),
    )
    .await;
    Ok(json!({"status": "project-restored", "project_id": project.id()}))
}

/// Decrypts a stored archive with the recombined key.
async fn open_stored(
    ctx: &AppContext,
    storage_key: &str,
    shares: &[Vec<u8>],
) -> Result<Zeroizing<Vec<u8>>, ApiError> {
    let broken = || {
        ApiError::validation(
            "The released key parts do not open this archive. Ask the key holders to release \
             their parts again.",
        )
    };
    let key_bytes = Zeroizing::new(axiom_crypto::shamir::combine(shares).map_err(|_| broken())?);
    let key: [u8; 32] = key_bytes.as_slice().try_into().map_err(|_| broken())?;
    let ring = KeyRing::default().with_key(EncryptionKey::new(ARCHIVE_KEY_ID, key), false);
    let sealed = ctx
        .storages
        .archived
        .get(storage_key)
        .await
        .map_err(ApiError::internal)?;
    let export = axiom_crypto::container::decrypt(&ring, &sealed).map_err(|_| broken())?;
    Ok(Zeroizing::new(export))
}

/// Decrypts an archive with the recombined key and imports it as a finished project.
async fn restore(
    ctx: &AppContext,
    caller: &Caller,
    row: &ArchiveRow,
    shares: &[Vec<u8>],
) -> Result<Project, ApiError> {
    let export = open_stored(ctx, &row.storage_key, shares).await?;
    let mut created = import_export::projects::import(
        ctx,
        caller,
        export,
        &ImportOptions {
            keep_ids: true,
            restore: true,
        },
    )
    .await?;
    created
        .pop()
        .ok_or_else(|| ApiError::internal("the archive has no project"))
}

// ---- periodic tasks ----

/// `reset_stale_archive_restores`: forget released shares of restores that stalled.
pub async fn reset_stale_restores(ctx: &AppContext) -> Result<String, ApiError> {
    let reset = axiom_db::archive::reset_stale(
        &ctx.db.pool,
        Utc::now() - Duration::days(STALE_RESTORE_DAYS),
    )
    .await?;
    Ok(format!("{} stalled archive restores reset", reset.len()))
}

/// `auto_archive_and_delete`: automatic archiving and deletion per the settings.
pub async fn auto_archive_and_delete(ctx: &AppContext) -> Result<String, ApiError> {
    let now = Utc::now();
    let (mut archived, mut skipped, mut deleted, mut archives_deleted) = (0, 0, 0, 0);
    if let Some(days) = archive_after_days(ctx) {
        for pid in
            axiom_db::archive::finished_projects_before(&ctx.db.pool, now - Duration::days(days))
                .await?
        {
            let Ok(p) = ProjectService::load(ctx, pid).await else {
                continue;
            };
            let candidates = candidates(ctx, &p).await?;
            match archive_project(ctx, None, &p, candidates).await {
                Ok(_) => archived += 1,
                Err(e) => {
                    skipped += 1;
                    tracing::info!(
                        "automatic archiving of project {pid} skipped: {}",
                        e.message()
                    );
                }
            }
        }
    }
    if let Some(days) = delete_after_days(ctx) {
        let before = now - Duration::days(days);
        if archive_after_days(ctx).is_none() {
            for pid in axiom_db::archive::finished_projects_before(&ctx.db.pool, before).await? {
                let Ok(p) = ProjectService::load(ctx, pid).await else {
                    continue;
                };
                let members = ProjectService::member_ids(ctx, pid).await?;
                if !remove_unchanged(ctx, &p).await? {
                    continue;
                }
                audit::record(
                    ctx,
                    Event::ProjectDeleted,
                    None,
                    Some(Subject::project(pid, &p.name)),
                    json!({"automatic": true, "days_after_finish": days}),
                )
                .await;
                notifications::notify(
                    ctx,
                    &members,
                    "deleted",
                    Some(pid),
                    None,
                    &Message {
                        title: format!("{} was deleted", p.name),
                        text: format!(
                            "The project was deleted automatically {days} days after it was \
                             finished."
                        ),
                        link_url: None,
                    },
                )
                .await;
                events::emit(ctx, "project.deleted", Some(pid), None, None, json!({}));
                deleted += 1;
            }
        }
        for row in axiom_db::archive::created_before(&ctx.db.pool, before).await? {
            let parts = axiom_db::archive::parts(&ctx.db.pool, &[row.id]).await?;
            if axiom_db::archive::delete(&ctx.db.pool, row.id).await? {
                if let Err(e) = ctx.storages.archived.delete(&row.storage_key).await {
                    tracing::warn!("archive {}: stored file not removed: {e}", row.id);
                }
                let name = ctx.cipher.dec_str(&row.name).unwrap_or_default();
                notifications::notify(
                    ctx,
                    &parts.iter().map(|k| k.user_id).collect::<Vec<_>>(),
                    "deleted",
                    None,
                    None,
                    &Message {
                        title: format!("Archive of {name} was deleted"),
                        text: format!(
                            "The archived project was deleted automatically {days} days after \
                             it was archived."
                        ),
                        link_url: None,
                    },
                )
                .await;
                archives_deleted += 1;
            }
        }
    }
    Ok(format!(
        "{archived} projects archived ({skipped} skipped), {deleted} finished projects and \
         {archives_deleted} archives deleted"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(id: Uuid, share: &[u8]) -> KeyPartRow {
        KeyPartRow {
            id,
            created: Utc::now(),
            archive_id: Uuid::nil(),
            user_id: Uuid::nil(),
            public_key_id: Uuid::nil(),
            to_holder: String::new(),
            released: None,
            released_share: None,
            share_digest: share_digest(id, share),
        }
    }

    #[test]
    fn released_text_must_match_the_key_part() {
        let (archive, pid) = (Uuid::new_v4(), Uuid::new_v4());
        let share = vec![1u8, 2, 3, 4];
        let k = part(pid, &share);
        let text = json!({"format": KEY_PART_FORMAT, "archive": archive, "key_part": pid,
                          "share": B64.encode(&share)})
        .to_string();
        assert_eq!(
            parse_released(&format!("\n{text}\n"), archive, &k).as_deref(),
            Some(&share)
        );
        // Another archive, another part, a changed share, or something else entirely.
        assert!(parse_released(&text, Uuid::new_v4(), &k).is_none());
        assert!(parse_released(&text, archive, &part(Uuid::new_v4(), &share)).is_none());
        let forged = json!({"format": KEY_PART_FORMAT, "archive": archive, "key_part": pid,
                            "share": B64.encode([1u8, 2, 3, 5])})
        .to_string();
        assert!(parse_released(&forged, archive, &k).is_none());
        assert!(parse_released("{\"key\": \"forged\"}", archive, &k).is_none());
    }

    #[test]
    fn shares_and_container_round_trip() {
        let key = EncryptionKey::generate(ARCHIVE_KEY_ID);
        let sealed = axiom_crypto::container::encrypt_with_key(&key, b"export").unwrap();
        let shares = axiom_crypto::shamir::split(key.key.as_ref(), 2, 3).unwrap();
        let k: [u8; 32] = axiom_crypto::shamir::combine(&shares[1..])
            .unwrap()
            .try_into()
            .unwrap();
        let ring = KeyRing::default().with_key(EncryptionKey::new(ARCHIVE_KEY_ID, k), false);
        assert_eq!(
            axiom_crypto::container::decrypt(&ring, &sealed).unwrap(),
            b"export"
        );
    }
}
