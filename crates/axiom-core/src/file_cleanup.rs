//! Periodic task `cleanup_unreferenced_files`: removes uploaded images and files that nothing
//! references any more, once they are older than a grace period (so that an upload is not
//! removed between uploading it and saving the text that uses it).
//!
//! References are `/images/name/<name>` and `/files/name/<name>` in the owner's content:
//! * projects: section and finding data (also values of fields the design no longer has),
//!   kept report values, notes, comments and answers, and every history snapshot of the
//!   project (so older versions keep their images);
//! * personal notebooks: the notes of the user;
//! * templates: the data of every translation, and the history of the template.
//!
//! Design assets are never removed here (templates and styles name them freely), nor are
//! uploads that wait for approval through a share link.

use std::collections::HashMap;

use axiom_db::history::{ObjectKey, Timeline};
use chrono::Utc;
use serde_json::Value;
use uuid::Uuid;

use crate::file_links::Search;
use crate::files::{self, Owner, OwnerKind, StoredFile};
use crate::history::HistoryObject;
use crate::{ApiError, AppContext};

/// Uploads younger than this are never removed.
pub const GRACE_DAYS: i64 = 2;

/// Reads every text of an owner until each file is found.
struct Reader<'a> {
    ctx: &'a AppContext,
    search: Search,
}

impl Reader<'_> {
    fn json(&mut self, sealed: &[u8]) -> Result<(), ApiError> {
        let v: Value = self.ctx.cipher.dec_json(sealed)?;
        let mut texts = Vec::new();
        files::strings_of(&v, &mut texts);
        texts.iter().for_each(|t| self.search.read(t));
        Ok(())
    }

    fn text(&mut self, sealed: &[u8]) -> Result<(), ApiError> {
        self.search.read(&self.ctx.cipher.dec_str(sealed)?);
        Ok(())
    }

    async fn project(&mut self, pid: Uuid) -> Result<(), ApiError> {
        let pool = &self.ctx.db.pool;
        for s in axiom_db::sections::list(pool, pid).await? {
            self.json(&s.data)?;
        }
        for f in axiom_db::findings::list(pool, pid).await? {
            self.json(&f.data)?;
        }
        if let Some(p) = axiom_db::projects::find_by_id(pool, pid).await?
            && let Some(extra) = &p.extra
        {
            self.json(extra)?;
        }
        let key = axiom_db::notes::NotebookKey::project(pid);
        for n in axiom_db::notes::list(pool, key).await? {
            self.text(&n.body)?;
        }
        let comments = axiom_db::comments::list(pool, pid, None, None).await?;
        let ids: Vec<Uuid> = comments.iter().map(|c| c.id).collect();
        for c in &comments {
            self.text(&c.body)?;
        }
        for a in axiom_db::comments::answers(pool, &ids).await? {
            self.text(&a.body)?;
        }
        self.history(Timeline::Project(pid)).await
    }

    /// The history can be large: a part at a time, and no more than needed.
    async fn history(&mut self, timeline: Timeline<'_>) -> Result<(), ApiError> {
        let mut after = 0;
        while !self.search.is_done() {
            let part = axiom_db::history::snapshots(&self.ctx.db.pool, timeline, after, 50).await?;
            let Some((last, _)) = part.last() else {
                break;
            };
            after = *last;
            for (_, snapshot) in &part {
                self.json(snapshot)?;
            }
        }
        Ok(())
    }

    async fn user_notes(&mut self, uid: Uuid) -> Result<(), ApiError> {
        let key = axiom_db::notes::NotebookKey::user(uid);
        for n in axiom_db::notes::list(&self.ctx.db.pool, key).await? {
            self.text(&n.body)?;
        }
        Ok(())
    }

    async fn template(&mut self, tid: Uuid) -> Result<(), ApiError> {
        for t in axiom_db::templates::translations(&self.ctx.db.pool, &[tid]).await? {
            self.json(&t.data)?;
        }
        // Every change of a translation is a change of its template.
        self.history(Timeline::Object(ObjectKey {
            model: HistoryObject::Template.as_str(),
            object_id: &tid.to_string(),
            project_id: None,
        }))
        .await
    }
}

/// Those of the owner's files that no text links to. When a text cannot be opened, none is
/// certain to be unused, and this fails.
async fn unused(
    ctx: &AppContext,
    owner: Owner,
    rows: Vec<axiom_db::files::FileRow>,
) -> Result<Vec<StoredFile>, ApiError> {
    let files = rows
        .into_iter()
        .map(|r| files::open(ctx, r))
        .collect::<Result<Vec<_>, _>>()?;
    let mut reader = Reader {
        ctx,
        search: Search::new(files),
    };
    match owner.kind {
        OwnerKind::Project => reader.project(owner.id).await?,
        OwnerKind::UserNotes => reader.user_notes(owner.id).await?,
        OwnerKind::Template => reader.template(owner.id).await?,
        OwnerKind::Design => return Ok(Vec::new()),
    }
    Ok(reader.search.left())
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
        let unused = match unused(ctx, owner, rows).await {
            Ok(files) => files,
            Err(e) => {
                tracing::warn!("cleanup_unreferenced_files: {kind} {id} skipped: {e}");
                skipped += 1;
                continue;
            }
        };
        for f in unused {
            match files::delete(ctx, owner, f.kind(), f.row.id).await {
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
