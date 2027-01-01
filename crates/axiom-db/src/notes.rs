//! `notes`: project notebooks (`project_id`) and personal notebooks (`owner_id`). Title, text
//! and drawing are sealed; the tree (`parent_id`, `position`) and flags are plain.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgExecutor};
use uuid::Uuid;

use crate::DbResult;

#[derive(Clone, Debug, FromRow)]
pub struct NoteRow {
    pub id: Uuid,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub project_id: Option<Uuid>,
    pub owner_id: Option<Uuid>,
    pub parent_id: Option<Uuid>,
    pub position: i32,
    /// `text` or `excalidraw`.
    pub kind: String,
    pub checked: Option<bool>,
    pub icon_emoji: Option<String>,
    pub assignee_id: Option<Uuid>,
    /// Sealed text.
    pub title: Vec<u8>,
    /// Sealed text (markdown).
    pub body: Vec<u8>,
    /// Sealed JSON (drawing notes only).
    pub drawing: Option<Vec<u8>>,
}

/// Which notebook: exactly one of the two is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotebookKey {
    pub project_id: Option<Uuid>,
    pub owner_id: Option<Uuid>,
}

impl NotebookKey {
    pub fn project(id: Uuid) -> Self {
        NotebookKey {
            project_id: Some(id),
            owner_id: None,
        }
    }
    pub fn user(id: Uuid) -> Self {
        NotebookKey {
            project_id: None,
            owner_id: Some(id),
        }
    }
}

/// Columns of a note being written.
pub struct NoteWrite<'a> {
    pub parent_id: Option<Uuid>,
    pub position: i32,
    pub kind: &'a str,
    pub checked: Option<bool>,
    pub icon_emoji: Option<&'a str>,
    pub assignee_id: Option<Uuid>,
    pub title: &'a [u8],
    pub body: &'a [u8],
    pub drawing: Option<&'a [u8]>,
}

/// Condition "row belongs to notebook ($1 project, $2 owner)".
const NOTEBOOK: &str =
    "(($1::uuid IS NOT NULL AND project_id = $1) OR ($2::uuid IS NOT NULL AND owner_id = $2))";

/// Every note of a notebook, by parent and position.
pub async fn list<'e>(exec: impl PgExecutor<'e>, nb: NotebookKey) -> DbResult<Vec<NoteRow>> {
    Ok(sqlx::query_as(&format!(
        "SELECT * FROM notes WHERE {NOTEBOOK} ORDER BY parent_id NULLS FIRST, position, created, id"
    ))
    .bind(nb.project_id)
    .bind(nb.owner_id)
    .fetch_all(exec)
    .await?)
}

pub async fn get<'e>(
    exec: impl PgExecutor<'e>,
    nb: NotebookKey,
    id: Uuid,
) -> DbResult<Option<NoteRow>> {
    Ok(
        sqlx::query_as(&format!("SELECT * FROM notes WHERE {NOTEBOOK} AND id = $3"))
            .bind(nb.project_id)
            .bind(nb.owner_id)
            .bind(id)
            .fetch_optional(exec)
            .await?,
    )
}

/// A note by id alone (share links resolve their notebook from it).
pub async fn find<'e>(exec: impl PgExecutor<'e>, id: Uuid) -> DbResult<Option<NoteRow>> {
    Ok(sqlx::query_as("SELECT * FROM notes WHERE id = $1")
        .bind(id)
        .fetch_optional(exec)
        .await?)
}

pub async fn insert<'e>(
    exec: impl PgExecutor<'e>,
    nb: NotebookKey,
    id: Uuid,
    w: &NoteWrite<'_>,
) -> DbResult<NoteRow> {
    Ok(sqlx::query_as(
        "INSERT INTO notes (id, project_id, owner_id, parent_id, position, kind, checked, icon_emoji, \
           assignee_id, title, body, drawing) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) RETURNING *",
    )
    .bind(id)
    .bind(nb.project_id)
    .bind(nb.owner_id)
    .bind(w.parent_id)
    .bind(w.position)
    .bind(w.kind)
    .bind(w.checked)
    .bind(w.icon_emoji)
    .bind(w.assignee_id)
    .bind(w.title)
    .bind(w.body)
    .bind(w.drawing)
    .fetch_one(exec)
    .await?)
}

pub async fn update<'e>(
    exec: impl PgExecutor<'e>,
    nb: NotebookKey,
    id: Uuid,
    w: &NoteWrite<'_>,
) -> DbResult<Option<NoteRow>> {
    Ok(sqlx::query_as(&format!(
        "UPDATE notes SET parent_id = $4, position = $5, kind = $6, checked = $7, icon_emoji = $8, \
           assignee_id = $9, title = $10, body = $11, drawing = $12, updated = now() \
         WHERE {NOTEBOOK} AND id = $3 RETURNING *"
    ))
    .bind(nb.project_id)
    .bind(nb.owner_id)
    .bind(id)
    .bind(w.parent_id)
    .bind(w.position)
    .bind(w.kind)
    .bind(w.checked)
    .bind(w.icon_emoji)
    .bind(w.assignee_id)
    .bind(w.title)
    .bind(w.body)
    .bind(w.drawing)
    .fetch_optional(exec)
    .await?)
}

/// Writes parent and position of several notes (tree moves); `updated` changes only for notes
/// whose parent or position actually changed.
pub async fn set_tree<'e>(
    exec: impl PgExecutor<'e>,
    nb: NotebookKey,
    moves: &[(Uuid, Option<Uuid>, i32)],
) -> DbResult<()> {
    if moves.is_empty() {
        return Ok(());
    }
    let ids: Vec<Uuid> = moves.iter().map(|m| m.0).collect();
    let parents: Vec<Option<Uuid>> = moves.iter().map(|m| m.1).collect();
    let positions: Vec<i32> = moves.iter().map(|m| m.2).collect();
    sqlx::query(
        "UPDATE notes n SET parent_id = m.parent, position = m.position, \
           updated = CASE WHEN n.parent_id IS DISTINCT FROM m.parent OR n.position <> m.position \
                          THEN now() ELSE n.updated END \
         FROM unnest($3::uuid[], $4::uuid[], $5::int[]) AS m(id, parent, position) \
         WHERE n.id = m.id \
           AND (($1::uuid IS NOT NULL AND n.project_id = $1) OR ($2::uuid IS NOT NULL AND n.owner_id = $2))",
    )
    .bind(nb.project_id)
    .bind(nb.owner_id)
    .bind(&ids)
    .bind(&parents)
    .bind(&positions)
    .execute(exec)
    .await?;
    Ok(())
}

/// Deletes a note; its sub-notes go with it (foreign key cascade).
pub async fn delete<'e>(exec: impl PgExecutor<'e>, nb: NotebookKey, id: Uuid) -> DbResult<bool> {
    Ok(
        sqlx::query(&format!("DELETE FROM notes WHERE {NOTEBOOK} AND id = $3"))
            .bind(nb.project_id)
            .bind(nb.owner_id)
            .bind(id)
            .execute(exec)
            .await?
            .rows_affected()
            > 0,
    )
}

/// `(id, parent)` of every note of a notebook.
pub async fn tree<'e>(
    exec: impl PgExecutor<'e>,
    nb: NotebookKey,
) -> DbResult<Vec<(Uuid, Option<Uuid>)>> {
    Ok(
        sqlx::query_as(&format!("SELECT id, parent_id FROM notes WHERE {NOTEBOOK}"))
            .bind(nb.project_id)
            .bind(nb.owner_id)
            .fetch_all(exec)
            .await?,
    )
}

/// Where a note is in its notebook.
#[derive(Clone, Copy, Debug, FromRow)]
pub struct NotePlace {
    pub id: Uuid,
    pub parent_id: Option<Uuid>,
    pub position: i32,
}

/// The places of all notes, in the same order as [`list`].
pub async fn places<'e>(exec: impl PgExecutor<'e>, nb: NotebookKey) -> DbResult<Vec<NotePlace>> {
    Ok(sqlx::query_as(&format!(
        "SELECT id, parent_id, position FROM notes WHERE {NOTEBOOK} \
         ORDER BY parent_id NULLS FIRST, position, created, id"
    ))
    .bind(nb.project_id)
    .bind(nb.owner_id)
    .fetch_all(exec)
    .await?)
}

/// The sealed texts of some notes.
pub async fn bodies<'e>(exec: impl PgExecutor<'e>, ids: &[Uuid]) -> DbResult<Vec<Vec<u8>>> {
    Ok(
        sqlx::query_scalar("SELECT body FROM notes WHERE id = ANY($1)")
            .bind(ids)
            .fetch_all(exec)
            .await?,
    )
}

/// Which of `ids` are used already (imports keep an archive's ids only when they are free).
pub async fn taken_ids<'e>(exec: impl PgExecutor<'e>, ids: &[Uuid]) -> DbResult<Vec<Uuid>> {
    Ok(
        sqlx::query_scalar("SELECT id FROM notes WHERE id = ANY($1)")
            .bind(ids)
            .fetch_all(exec)
            .await?,
    )
}
