//! Periodic task `cleanup_unreferenced_files`: removes uploaded images and files that nothing
//! references any more, once they are older than a grace period (so that an upload is not
//! removed between uploading it and saving the text that uses it).
//!
//! References are `/images/name/<name>` and `/files/name/<name>` in the owner's content:
//! * projects: section and finding data (also values of fields the design no longer has),
//!   kept report values, notes, comments and answers, and every history snapshot of the
//!   project (so older versions keep their images);
//! * personal notebooks: the notes of the user;
//! * templates: the data of every translation.
//!
//! Design assets are never removed here (templates and styles name them freely), nor are
//! uploads that wait for approval through a share link.

use std::collections::{HashMap, HashSet};

use chrono::Utc;
use serde_json::Value;
use uuid::Uuid;

use crate::files::{self, FileKind, Owner, OwnerKind};
use crate::{ApiError, AppContext};

/// Uploads younger than this are never removed.
pub const GRACE_DAYS: i64 = 2;

type Names = HashSet<(FileKind, String)>;

fn collect(texts: &[String]) -> Names {
    texts
        .iter()
        .flat_map(|t| files::referenced_names(t))
        .collect()
}

fn open_json(ctx: &AppContext, sealed: &[u8], out: &mut Vec<String>) -> Result<(), ApiError> {
    let v: Value = ctx.cipher.dec_json(sealed)?;
    files::strings_of(&v, out);
    Ok(())
}

async fn project_references(ctx: &AppContext, pid: Uuid) -> Result<Names, ApiError> {
    let pool = &ctx.db.pool;
    let mut texts = Vec::new();
    for s in axiom_db::sections::list(pool, pid).await? {
        open_json(ctx, &s.data, &mut texts)?;
    }
    for f in axiom_db::findings::list(pool, pid).await? {
        open_json(ctx, &f.data, &mut texts)?;
    }
    if let Some(p) = axiom_db::projects::find_by_id(pool, pid).await?
        && let Some(extra) = &p.extra
    {
        open_json(ctx, extra, &mut texts)?;
    }
    for n in axiom_db::notes::list(pool, axiom_db::notes::NotebookKey::project(pid)).await? {
        texts.push(ctx.cipher.dec_str(&n.body)?);
    }
    let comments = axiom_db::comments::list(pool, pid, None, None).await?;
    let ids: Vec<Uuid> = comments.iter().map(|c| c.id).collect();
    for c in &comments {
        texts.push(ctx.cipher.dec_str(&c.body)?);
    }
    for a in axiom_db::comments::answers(pool, &ids).await? {
        texts.push(ctx.cipher.dec_str(&a.body)?);
    }
    for snapshot in axiom_db::history::project_snapshots(pool, pid).await? {
        // A snapshot that cannot be opened must not make files disappear: give up on this
        // project instead.
        open_json(ctx, &snapshot, &mut texts)?;
    }
    Ok(collect(&texts))
}

async fn user_notes_references(ctx: &AppContext, uid: Uuid) -> Result<Names, ApiError> {
    let mut texts = Vec::new();
    for n in axiom_db::notes::list(&ctx.db.pool, axiom_db::notes::NotebookKey::user(uid)).await? {
        texts.push(ctx.cipher.dec_str(&n.body)?);
    }
    Ok(collect(&texts))
}

async fn template_references(ctx: &AppContext, tid: Uuid) -> Result<Names, ApiError> {
    let mut texts = Vec::new();
    for t in axiom_db::templates::translations(&ctx.db.pool, &[tid]).await? {
        open_json(ctx, &t.data, &mut texts)?;
    }
    Ok(collect(&texts))
}

fn owner_of(kind: &str, id: Uuid) -> Option<Owner> {
    Some(match kind {
        "project" => Owner::project(id),
        "user_notes" => Owner::user_notes(id),
        "template" => Owner::template(id),
        _ => return None,
    })
}

/// Runs the clean-up; returns a short summary.
pub async fn run(ctx: &AppContext) -> Result<String, ApiError> {
    let cutoff = Utc::now() - chrono::Duration::days(GRACE_DAYS);
    let candidates = axiom_db::files::cleanup_candidates(&ctx.db.pool, cutoff).await?;
    let mut by_owner: HashMap<(String, Uuid), Vec<axiom_db::files::FileRow>> = HashMap::new();
    for row in candidates {
        by_owner
            .entry((row.owner_kind.clone(), row.owner_id))
            .or_default()
            .push(row);
    }
    let (mut removed, mut skipped) = (0usize, 0usize);
    for ((kind, id), rows) in by_owner {
        let Some(owner) = owner_of(&kind, id) else {
            continue;
        };
        let names = match owner.kind {
            OwnerKind::Project => project_references(ctx, id).await,
            OwnerKind::UserNotes => user_notes_references(ctx, id).await,
            OwnerKind::Template => template_references(ctx, id).await,
            OwnerKind::Design => continue,
        };
        let names = match names {
            Ok(n) => n,
            Err(e) => {
                tracing::warn!("cleanup_unreferenced_files: {kind} {id} skipped: {e}");
                skipped += 1;
                continue;
            }
        };
        for row in rows {
            let kind = if row.kind == "image" {
                FileKind::Image
            } else {
                FileKind::File
            };
            let name = ctx.cipher.dec_str(&row.name)?;
            if names.contains(&(kind, name)) {
                continue;
            }
            match files::delete(ctx, owner, kind, row.id).await {
                Ok(()) => removed += 1,
                Err(e) if e.status == 404 => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(if skipped > 0 {
        format!("{removed} unreferenced files removed ({skipped} owners skipped)")
    } else {
        format!("{removed} unreferenced files removed")
    })
}
