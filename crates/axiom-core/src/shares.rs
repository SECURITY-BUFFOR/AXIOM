//! Share links: public access to a note and every note below it.
//!
//! A link has an expiry date, an optional password, and is read-only or writable. Anyone with
//! the link reaches only the shared subtree; its root keeps its title and place and cannot be
//! deleted. After [`MAX_PASSWORD_FAILURES`] wrong passwords the link is revoked.
//!
//! Files: a link serves the images and files the subtree referenced when it was created and
//! those uploaded through it. Files referenced later (by anyone) wait for a member's approval
//! (`pending_files`) and are not served until then.
//!
//! Settings: `DISABLE_SHARING` (no new links, existing links stop working),
//! `SHARING_PASSWORD_REQUIRED`, `SHARING_READONLY_REQUIRED`, and for guests
//! `GUEST_USERS_CAN_SHARE_NOTES` (project notes).

use std::collections::{HashMap, HashSet};

use axiom_db::shares::{ShareChange, ShareRow, ShareWrite};
use chrono::{NaiveDate, Utc};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::access::Caller;
use crate::audit::{self, Event, Subject};
use crate::collab;
use crate::file_links::Search;
use crate::files::{self, FileKind, StoredFile};
use crate::notes::{Actor, JsonContext, Note, NoteService, Notebook, Subtree, subtree_ids};
use crate::users::{GuestRule, UserService};
use crate::{ApiError, AppContext};

/// Wrong passwords after which a link is revoked.
pub const MAX_PASSWORD_FAILURES: i32 = 10;

/// Public access through a link: the share, the notebook it belongs to and the reachable
/// notes.
#[derive(Clone, Debug)]
pub struct ShareAccess {
    pub share: ShareRow,
    pub notebook: Notebook,
    pub scope: Subtree,
}

impl ShareAccess {
    pub fn actor(&self) -> Actor<'static> {
        Actor::Share(self.share.id)
    }

    pub fn require_write(&self) -> Result<(), ApiError> {
        if !self.share.writable {
            return Err(ApiError::permission_denied("This link is read-only."));
        }
        if self.notebook.project().is_some_and(|p| p.row.readonly) {
            return Err(ApiError::permission_denied_code(
                "The project is finished (read-only).",
                "project_readonly",
            ));
        }
        Ok(())
    }
}

fn is_active(s: &ShareRow) -> bool {
    !s.revoked
        && s.failed_passwords < MAX_PASSWORD_FAILURES
        && s.expire_date >= Utc::now().date_naive()
}

fn date_field(input: &Map<String, Value>) -> Result<Option<NaiveDate>, ApiError> {
    match input.get("expire_date") {
        None => Ok(None),
        Some(Value::String(s)) => {
            let day = s.get(..10).unwrap_or(s);
            NaiveDate::parse_from_str(day, "%Y-%m-%d")
                .map(Some)
                .map_err(|_| {
                    ApiError::field("expire_date", "Date has wrong format. Use YYYY-MM-DD.")
                })
        }
        Some(Value::Null) => Err(ApiError::field(
            "expire_date",
            "This field may not be null.",
        )),
        Some(_) => Err(ApiError::field(
            "expire_date",
            "Date has wrong format. Use YYYY-MM-DD.",
        )),
    }
}

fn opt_text(input: &Map<String, Value>, key: &str) -> Result<Option<Option<String>>, ApiError> {
    match input.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) if s.is_empty() => Ok(Some(None)),
        Some(Value::String(s)) => Ok(Some(Some(s.clone()))),
        Some(_) => Err(ApiError::field(key, "Not a valid string.")),
    }
}

fn opt_bool(input: &Map<String, Value>, key: &str) -> Result<Option<bool>, ApiError> {
    match input.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(ApiError::field(key, "Must be a valid boolean.")),
    }
}

/// Proof that a client entered the password of a link (kept in its session). Changes when the
/// password changes.
pub fn password_proof(ctx: &AppContext, share_id: Uuid, password: &str) -> String {
    let key = axiom_crypto::hash::hmac_sha3_256(
        ctx.settings.secret_key.as_bytes(),
        b"axiom share password proof",
    );
    axiom_crypto::hash::hmac_sha3_256_hex(&key, format!("{share_id}:{password}").as_bytes())
}

/// Writes an audit entry about a share link (no secrets: only whether a password is set).
async fn audit_share(
    ctx: &AppContext,
    event: Event,
    actor: Option<&crate::users::User>,
    s: &ShareRow,
    note_title: &str,
    nb: Option<&Notebook>,
    extra: Value,
) {
    let notebook = match nb {
        Some(Notebook::Project(p)) => json!({"project": {"id": p.id(), "name": p.name}}),
        Some(Notebook::User(uid)) => json!({"personal_notes_of": uid}),
        None => Value::Null,
    };
    let mut details = json!({
        "note": {"id": s.note_id, "title": note_title},
        "notebook": notebook,
        "expire_date": s.expire_date,
        "password_protected": s.password.is_some(),
        "writable": s.writable,
    });
    if let (Value::Object(d), Value::Object(e)) = (&mut details, extra) {
        d.extend(e);
    }
    let subject = Subject::share(s.id, note_title);
    audit::record(ctx, event, actor, Some(subject), details).await;
}

/// After notes were written or moved: files that they and the notes below them reference and
/// that a link covering them does not serve yet wait for approval.
pub async fn after_notes_change(
    ctx: &AppContext,
    nb: &Notebook,
    changed: &[Uuid],
) -> Result<(), ApiError> {
    let key = nb.key();
    let shares =
        axiom_db::shares::active_in_notebook(&ctx.db.pool, key.project_id, key.owner_id).await?;
    if shares.is_empty() {
        return Ok(());
    }
    let pairs = axiom_db::notes::tree(&ctx.db.pool, key).await?;
    let changed: HashSet<Uuid> = changed
        .iter()
        .flat_map(|id| subtree_ids(&pairs, *id))
        .collect();
    for s in shares {
        let below = subtree_ids(&pairs, s.note_id);
        let notes: Vec<Uuid> = below.intersection(&changed).copied().collect();
        if notes.is_empty() {
            continue;
        }
        let ids = files_in(ctx, nb, &notes).await?;
        axiom_db::shares::add_files(&ctx.db.pool, s.id, &ids, "pending").await?;
    }
    Ok(())
}

/// Ids of the stored files that these notes reference.
async fn files_in(ctx: &AppContext, nb: &Notebook, notes: &[Uuid]) -> Result<Vec<Uuid>, ApiError> {
    let texts = axiom_db::notes::bodies(&ctx.db.pool, notes)
        .await?
        .iter()
        .map(|b| ctx.cipher.dec_str(b))
        .collect::<Result<Vec<_>, _>>()?;
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let files = files::referenced(ctx, nb.files_owner(), &texts).await?;
    Ok(files.into_iter().map(|f| f.row.id).collect())
}

async fn files_by_id(
    ctx: &AppContext,
    nb: &Notebook,
) -> Result<HashMap<Uuid, StoredFile>, ApiError> {
    let mut out = HashMap::new();
    for kind in [FileKind::Image, FileKind::File] {
        for f in files::list(ctx, nb.files_owner(), kind).await? {
            out.insert(f.row.id, f);
        }
    }
    Ok(out)
}

/// Validated settings of a link: expiry, password, comment, writable, revoked.
type Settings = (NaiveDate, Option<String>, Option<String>, bool, bool);

pub struct ShareService;

impl ShareService {
    fn check_sharing_allowed(
        ctx: &AppContext,
        caller: &Caller,
        nb: &Notebook,
    ) -> Result<(), ApiError> {
        if ctx.config.get_bool("DISABLE_SHARING") {
            return Err(ApiError::permission_denied("Sharing is disabled."));
        }
        if nb.project().is_some() {
            caller.require_guest_rule(ctx, GuestRule::ShareNotes)?;
        }
        Ok(())
    }

    async fn json_many(
        ctx: &AppContext,
        nb: &Notebook,
        rows: &[ShareRow],
    ) -> Result<Vec<Value>, ApiError> {
        let ids: Vec<Uuid> = rows.iter().map(|s| s.id).collect();
        let entries = axiom_db::shares::files(&ctx.db.pool, &ids).await?;
        let stored = if entries.iter().any(|e| e.status == "pending") {
            files_by_id(ctx, nb).await?
        } else {
            HashMap::new()
        };
        let users: Vec<Uuid> = rows.iter().filter_map(|s| s.created_by_id).collect();
        let users: HashMap<Uuid, Value> = UserService::get_many(ctx, &users)
            .await?
            .into_iter()
            .map(|u| (u.id, u.short_json()))
            .collect();
        let mut out = Vec::with_capacity(rows.len());
        for s in rows {
            let pending: Vec<&StoredFile> = entries
                .iter()
                .filter(|e| e.share_id == s.id && e.status == "pending")
                .filter_map(|e| stored.get(&e.file_id))
                .collect();
            let password = s
                .password
                .as_ref()
                .map(|p| ctx.cipher.dec_str(p))
                .transpose()?;
            let comment = s
                .comment
                .as_ref()
                .map(|c| ctx.cipher.dec_str(c))
                .transpose()?;
            out.push(json!({
                "id": s.id,
                "created": s.created,
                "updated": s.updated,
                "note": s.note_id,
                "shared_by": s.created_by_id.and_then(|u| users.get(&u).cloned()),
                "expire_date": s.expire_date,
                "is_revoked": s.revoked,
                "is_active": is_active(s),
                "password": password,
                "permissions_write": s.writable,
                "comment": comment,
                "pending_file_ids": pending.iter().map(|f| f.row.id).collect::<Vec<_>>(),
                "pending_files": pending.iter().map(|f| f.json()).collect::<Vec<_>>(),
            }));
        }
        Ok(out)
    }

    async fn json(ctx: &AppContext, nb: &Notebook, row: &ShareRow) -> Result<Value, ApiError> {
        Ok(Self::json_many(ctx, nb, std::slice::from_ref(row))
            .await?
            .remove(0))
    }

    async fn load(
        ctx: &AppContext,
        nb: &Notebook,
        note_id: Uuid,
        id: Uuid,
    ) -> Result<ShareRow, ApiError> {
        NoteService::load(ctx, nb, note_id).await?;
        let s = axiom_db::shares::get(&ctx.db.pool, id)
            .await?
            .filter(|s| s.note_id == note_id)
            .ok_or_else(ApiError::not_found)?;
        Ok(s)
    }

    pub async fn list(
        ctx: &AppContext,
        nb: &Notebook,
        note_id: Uuid,
    ) -> Result<Vec<Value>, ApiError> {
        NoteService::load(ctx, nb, note_id).await?;
        let rows = axiom_db::shares::for_note(&ctx.db.pool, note_id).await?;
        Self::json_many(ctx, nb, &rows).await
    }

    pub async fn get(
        ctx: &AppContext,
        nb: &Notebook,
        note_id: Uuid,
        id: Uuid,
    ) -> Result<Value, ApiError> {
        let s = Self::load(ctx, nb, note_id, id).await?;
        Self::json(ctx, nb, &s).await
    }

    /// Validated settings from a request, on top of `base` (an existing link).
    fn settings(
        ctx: &AppContext,
        input: &Map<String, Value>,
        base: Option<&ShareRow>,
        base_password: Option<String>,
        base_comment: Option<String>,
    ) -> Result<Settings, ApiError> {
        let expire = match date_field(input)? {
            Some(d) => {
                if base.is_none_or(|b| b.expire_date != d) && d < Utc::now().date_naive() {
                    return Err(ApiError::field(
                        "expire_date",
                        "The date must not be in the past.",
                    ));
                }
                d
            }
            None => match base {
                Some(b) => b.expire_date,
                None => return Err(ApiError::field("expire_date", "This field is required.")),
            },
        };
        let password = opt_text(input, "password")?.unwrap_or(base_password);
        if ctx.config.get_bool("SHARING_PASSWORD_REQUIRED") && password.is_none() {
            return Err(ApiError::field(
                "password",
                "A password is required for shared links.",
            ));
        }
        if password.as_ref().is_some_and(|p| p.chars().count() > 255) {
            return Err(ApiError::field("password", "At most 255 characters."));
        }
        let comment = opt_text(input, "comment")?.unwrap_or(base_comment);
        let writable =
            opt_bool(input, "permissions_write")?.unwrap_or(base.is_some_and(|b| b.writable));
        if writable && ctx.config.get_bool("SHARING_READONLY_REQUIRED") {
            return Err(ApiError::field(
                "permissions_write",
                "Shared links must be read-only.",
            ));
        }
        let revoked = opt_bool(input, "is_revoked")?.unwrap_or(base.is_some_and(|b| b.revoked));
        Ok((expire, password, comment, writable, revoked))
    }

    /// New link to a note; the files its subtree references are served from the start.
    pub async fn create(
        ctx: &AppContext,
        caller: &Caller,
        nb: &Notebook,
        note_id: Uuid,
        input: &Map<String, Value>,
    ) -> Result<Value, ApiError> {
        Self::check_sharing_allowed(ctx, caller, nb)?;
        let notes = NoteService::load_all(ctx, nb).await?;
        if !notes.iter().any(|n| n.id() == note_id) {
            return Err(ApiError::not_found());
        }
        let (expire, password, comment, writable, revoked) =
            Self::settings(ctx, input, None, None, None)?;
        let password = password.map(|p| ctx.cipher.enc_str(&p)).transpose()?;
        let comment = comment.map(|c| ctx.cipher.enc_str(&c)).transpose()?;
        let row = axiom_db::shares::insert(
            &ctx.db.pool,
            Uuid::new_v4(),
            note_id,
            Some(caller.id()),
            &ShareWrite {
                expire_date: expire,
                password: password.as_deref(),
                comment: comment.as_deref(),
                writable,
                revoked,
            },
        )
        .await?;
        let pairs: Vec<(Uuid, Option<Uuid>)> =
            notes.iter().map(|n| (n.id(), n.row.parent_id)).collect();
        let ids = subtree_ids(&pairs, note_id);
        let shared: Vec<Uuid> = ids.into_iter().collect();
        let allowed = files_in(ctx, nb, &shared).await?;
        axiom_db::shares::add_files(&ctx.db.pool, row.id, &allowed, "allowed").await?;
        let title = notes
            .iter()
            .find(|n| n.id() == note_id)
            .map(|n| n.title.clone())
            .unwrap_or_default();
        let event = if row.revoked {
            Event::ShareLinkRevoked
        } else {
            Event::ShareLinkCreated
        };
        audit_share(
            ctx,
            event,
            Some(&caller.user),
            &row,
            &title,
            Some(nb),
            json!({}),
        )
        .await;
        Self::json(ctx, nb, &row).await
    }

    /// Whether a change does nothing but close the link.
    pub fn only_revokes(input: &Map<String, Value>) -> bool {
        input.len() == 1 && input.get("is_revoked") == Some(&Value::Bool(true))
    }

    /// Changes expiry, password, permissions, comment or revocation.
    pub async fn update(
        ctx: &AppContext,
        caller: &Caller,
        nb: &Notebook,
        note_id: Uuid,
        id: Uuid,
        input: &Map<String, Value>,
    ) -> Result<Value, ApiError> {
        let s = Self::load(ctx, nb, note_id, id).await?;
        // Revoking is possible in finished projects and when sharing is switched off; anything
        // else follows the sharing rules.
        if !Self::only_revokes(input) {
            Self::check_sharing_allowed(ctx, caller, nb)?;
        } else if nb.project().is_some() {
            caller.require_guest_rule(ctx, GuestRule::EditProjects)?;
        }
        let old_password = s
            .password
            .as_ref()
            .map(|p| ctx.cipher.dec_str(p))
            .transpose()?;
        let old_comment = s
            .comment
            .as_ref()
            .map(|c| ctx.cipher.dec_str(c))
            .transpose()?;
        let (expire, password, comment, writable, revoked) =
            Self::settings(ctx, input, Some(&s), old_password, old_comment)?;
        let password = password.map(|p| ctx.cipher.enc_str(&p)).transpose()?;
        let comment = comment.map(|c| ctx.cipher.enc_str(&c)).transpose()?;
        let sent = |key: &str| input.contains_key(key);
        let row = axiom_db::shares::update(
            &ctx.db.pool,
            id,
            &ShareChange {
                expire_date: sent("expire_date").then_some(expire),
                password: sent("password").then_some(password.as_deref()),
                comment: sent("comment").then_some(comment.as_deref()),
                writable: sent("permissions_write").then_some(writable),
                revoked: sent("is_revoked").then_some(revoked),
            },
        )
        .await?
        .ok_or_else(ApiError::not_found)?;
        // Whoever reads there now may have lost the access.
        collab::signal_recheck(ctx, nb.stream()).await;
        let mut changed: Vec<&str> = Vec::new();
        if row.expire_date != s.expire_date {
            changed.push("expire_date");
        }
        if row.password != s.password {
            changed.push("password");
        }
        if row.comment != s.comment {
            changed.push("comment");
        }
        if row.writable != s.writable {
            changed.push("writable");
        }
        if row.revoked != s.revoked {
            changed.push("is_revoked");
        }
        if !changed.is_empty() {
            let event = if row.revoked && !s.revoked {
                Event::ShareLinkRevoked
            } else {
                Event::ShareLinkUpdated
            };
            let title = NoteService::load(ctx, nb, note_id)
                .await
                .map(|n| n.title)
                .unwrap_or_default();
            let extra = json!({"changed": changed});
            audit_share(
                ctx,
                event,
                Some(&caller.user),
                &row,
                &title,
                Some(nb),
                extra,
            )
            .await;
        }
        Self::json(ctx, nb, &row).await
    }

    /// `{file_ids}`: pending files the link may serve from now on.
    pub async fn approve_pending_files(
        ctx: &AppContext,
        caller: &Caller,
        nb: &Notebook,
        note_id: Uuid,
        id: Uuid,
        input: &Map<String, Value>,
    ) -> Result<Value, ApiError> {
        Self::check_sharing_allowed(ctx, caller, nb)?;
        let s = Self::load(ctx, nb, note_id, id).await?;
        let ids: Vec<Uuid> = match input.get("file_ids") {
            Some(Value::Array(a)) => a
                .iter()
                .map(|v| {
                    v.as_str()
                        .and_then(|s| Uuid::parse_str(s).ok())
                        .ok_or_else(|| ApiError::field("file_ids", "Not a valid id."))
                })
                .collect::<Result<_, _>>()?,
            _ => return Err(ApiError::field("file_ids", "Expected a list of file ids.")),
        };
        let pending: HashSet<Uuid> = axiom_db::shares::files(&ctx.db.pool, &[s.id])
            .await?
            .into_iter()
            .filter(|f| f.status == "pending")
            .map(|f| f.file_id)
            .collect();
        let approve: Vec<Uuid> = ids.into_iter().filter(|i| pending.contains(i)).collect();
        if !approve.is_empty() {
            axiom_db::shares::allow_files(&ctx.db.pool, s.id, &approve).await?;
            let title = NoteService::load(ctx, nb, note_id).await?.title;
            let extra = json!({"released_files": approve});
            let (event, actor) = (Event::ShareLinkUpdated, Some(&caller.user));
            audit_share(ctx, event, actor, &s, &title, Some(nb), extra).await;
        }
        Self::json(ctx, nb, &s).await
    }

    // ---- public side ----

    /// An active link (404 for unknown, revoked or expired links and while sharing is off).
    async fn active(ctx: &AppContext, id: Uuid) -> Result<ShareRow, ApiError> {
        if ctx.config.get_bool("DISABLE_SHARING") {
            return Err(ApiError::not_found());
        }
        axiom_db::shares::get(&ctx.db.pool, id)
            .await?
            .filter(is_active)
            .ok_or_else(ApiError::not_found)
    }

    fn password_of(ctx: &AppContext, s: &ShareRow) -> Result<Option<String>, ApiError> {
        Ok(s.password
            .as_ref()
            .map(|p| ctx.cipher.dec_str(p))
            .transpose()?)
    }

    fn verified(ctx: &AppContext, s: &ShareRow, proof: Option<&str>) -> Result<bool, ApiError> {
        Ok(match Self::password_of(ctx, s)? {
            None => true,
            Some(pw) => proof.is_some_and(|p| {
                axiom_crypto::hash::constant_time_eq(
                    p.as_bytes(),
                    password_proof(ctx, s.id, &pw).as_bytes(),
                )
            }),
        })
    }

    fn info_json(s: &ShareRow, verified: bool) -> Value {
        json!({
            "id": s.id,
            "expire_date": s.expire_date,
            "permissions_write": s.writable,
            "password_required": s.password.is_some(),
            "password_verified": verified,
            "note_id": s.note_id,
        })
    }

    /// `GET /api/public/shareinfos/<id>/`.
    pub async fn public_info(
        ctx: &AppContext,
        id: Uuid,
        proof: Option<&str>,
    ) -> Result<Value, ApiError> {
        let s = Self::active(ctx, id).await?;
        let verified = Self::verified(ctx, &s, proof)?;
        Ok(Self::info_json(&s, verified))
    }

    /// Checks the password; returns the info and the proof to keep in the session. Repeated
    /// failures revoke the link.
    pub async fn authenticate(
        ctx: &AppContext,
        id: Uuid,
        password: &str,
    ) -> Result<(Value, Option<String>), ApiError> {
        let s = Self::active(ctx, id).await?;
        let Some(expected) = Self::password_of(ctx, &s)? else {
            return Ok((Self::info_json(&s, true), None));
        };
        let failures = axiom_db::shares::count_password(&ctx.db.pool, s.id, MAX_PASSWORD_FAILURES)
            .await?
            .ok_or_else(ApiError::not_found)?;
        if !axiom_crypto::hash::constant_time_eq(password.as_bytes(), expected.as_bytes()) {
            if failures >= MAX_PASSWORD_FAILURES {
                axiom_db::shares::revoke(&ctx.db.pool, s.id).await?;
                if let Some(root) = axiom_db::notes::find(&ctx.db.pool, s.note_id).await? {
                    let notebook = root.project_id.or(root.owner_id).unwrap_or_default();
                    collab::signal_recheck(ctx, notebook).await;
                }
                tracing::warn!(
                    "share link {} revoked after {failures} wrong passwords",
                    s.id
                );
                let extra = json!({"failed_passwords": failures});
                audit_share(ctx, Event::ShareLinkLocked, None, &s, "", None, extra).await;
            }
            return Err(ApiError::field("password", "Invalid password."));
        }
        axiom_db::shares::clear_failures(&ctx.db.pool, s.id).await?;
        let proof = password_proof(ctx, s.id, &expected);
        Ok((Self::info_json(&s, true), Some(proof)))
    }

    /// Access to the shared notes (403 until the password was entered).
    pub async fn access(
        ctx: &AppContext,
        id: Uuid,
        proof: Option<&str>,
    ) -> Result<ShareAccess, ApiError> {
        let s = Self::active(ctx, id).await?;
        if !Self::verified(ctx, &s, proof)? {
            return Err(ApiError::permission_denied_code(
                "Enter the password of this link first.",
                "password_required",
            ));
        }
        let root = axiom_db::notes::find(&ctx.db.pool, s.note_id)
            .await?
            .ok_or_else(ApiError::not_found)?;
        let notebook = NoteService::notebook_of(ctx, &root).await?;
        let rows = axiom_db::notes::list(&ctx.db.pool, notebook.key()).await?;
        let pairs: Vec<(Uuid, Option<Uuid>)> = rows.iter().map(|r| (r.id, r.parent_id)).collect();
        let ids = subtree_ids(&pairs, s.note_id);
        Ok(ShareAccess {
            scope: Subtree {
                root: s.note_id,
                ids,
            },
            share: s,
            notebook,
        })
    }

    fn public_context(a: &ShareAccess) -> JsonContext {
        JsonContext {
            public_root: Some(a.scope.root),
            ..Default::default()
        }
    }

    pub async fn public_list(ctx: &AppContext, a: &ShareAccess) -> Result<Vec<Value>, ApiError> {
        let notes: Vec<Note> = NoteService::load_all(ctx, &a.notebook)
            .await?
            .into_iter()
            .filter(|n| a.scope.ids.contains(&n.id()))
            .collect();
        let jc = Self::public_context(a);
        Ok(crate::notes::tree_order(notes)
            .iter()
            .map(|n| jc.json(n))
            .collect())
    }

    async fn public_note(ctx: &AppContext, a: &ShareAccess, id: Uuid) -> Result<Note, ApiError> {
        if !a.scope.ids.contains(&id) {
            return Err(ApiError::not_found());
        }
        NoteService::load(ctx, &a.notebook, id).await
    }

    pub async fn public_get(
        ctx: &AppContext,
        a: &ShareAccess,
        id: Uuid,
    ) -> Result<Value, ApiError> {
        let n = Self::public_note(ctx, a, id).await?;
        Ok(Self::public_context(a).json(&n))
    }

    pub async fn public_drawing(
        ctx: &AppContext,
        a: &ShareAccess,
        id: Uuid,
    ) -> Result<Value, ApiError> {
        Self::public_note(ctx, a, id)
            .await?
            .drawing(ctx)?
            .ok_or_else(ApiError::not_found)
    }

    pub async fn public_create(
        ctx: &AppContext,
        a: &ShareAccess,
        input: &Map<String, Value>,
    ) -> Result<Value, ApiError> {
        a.require_write()?;
        let n = NoteService::create(ctx, &a.notebook, &a.actor(), input, Some(&a.scope)).await?;
        Ok(Self::public_context(a).json(&n))
    }

    pub async fn public_update(
        ctx: &AppContext,
        a: &ShareAccess,
        id: Uuid,
        input: &Map<String, Value>,
    ) -> Result<Value, ApiError> {
        a.require_write()?;
        Self::public_note(ctx, a, id).await?;
        let mut input = input.clone();
        input.remove("assignee");
        let n =
            NoteService::update(ctx, &a.notebook, &a.actor(), id, &input, Some(&a.scope)).await?;
        Ok(Self::public_context(a).json(&n))
    }

    pub async fn public_delete(
        ctx: &AppContext,
        a: &ShareAccess,
        id: Uuid,
    ) -> Result<(), ApiError> {
        a.require_write()?;
        if a.scope.root == id {
            return Err(ApiError::permission_denied(
                "The shared note cannot be deleted.",
            ));
        }
        Self::public_note(ctx, a, id).await?;
        NoteService::delete(ctx, &a.notebook, &a.actor(), id, Some(&a.scope)).await
    }

    /// An image or file by name, if the link may serve it.
    pub async fn public_file(
        ctx: &AppContext,
        a: &ShareAccess,
        kind: FileKind,
        name: &str,
    ) -> Result<(StoredFile, Vec<u8>), ApiError> {
        let f = files::get_by_name(ctx, a.notebook.files_owner(), kind, name).await?;
        if !axiom_db::shares::file_allowed(&ctx.db.pool, a.share.id, f.row.id).await?
            || !Self::in_use(ctx, a, &f).await?
        {
            return Err(ApiError::not_found());
        }
        let data = files::content(ctx, &f).await?;
        Ok((f, data))
    }

    /// A file is shared with the notes that show it: a note can have been moved away. What a
    /// visitor has just uploaded comes before the text that names it.
    async fn in_use(ctx: &AppContext, a: &ShareAccess, f: &StoredFile) -> Result<bool, ApiError> {
        let just_uploaded = Utc::now() - f.row.created < chrono::Duration::hours(1);
        if f.row.uploaded_by_id.is_none() && just_uploaded {
            return Ok(true);
        }
        let notes: Vec<Uuid> = a.scope.ids.iter().copied().collect();
        let mut search = Search::new(vec![f.clone()]);
        for body in axiom_db::notes::bodies(&ctx.db.pool, &notes).await? {
            search.read(&ctx.cipher.dec_str(&body)?);
        }
        Ok(search.is_done())
    }

    /// Upload through a writable link (served by the link at once).
    pub async fn public_upload(
        ctx: &AppContext,
        a: &ShareAccess,
        kind: Option<FileKind>,
        upload: files::Upload,
    ) -> Result<Value, ApiError> {
        a.require_write()?;
        let owner = a.notebook.files_owner();
        let f = match kind {
            Some(k) => files::upload(ctx, owner, k, upload, None).await?,
            None => files::upload_auto(ctx, owner, upload, None).await?,
        };
        axiom_db::shares::allow_files(&ctx.db.pool, a.share.id, &[f.row.id]).await?;
        if let Some(p) = a.notebook.project() {
            axiom_db::projects::touch(&ctx.db.pool, p.id()).await?;
        }
        Ok(f.json())
    }
}
