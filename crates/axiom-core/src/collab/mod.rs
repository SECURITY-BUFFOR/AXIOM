//! Real-time collaboration (spec S11).
//!
//! Clients edit a project's report (sections, findings, comments), project notes, personal
//! notes, notes behind a share link and single drawings. They talk JSON messages over a
//! websocket or the HTTP fallback ([`session`]). Text fields merge character-level edits as
//! CodeMirror change sets ([`axiom_ot`]); everything else is last-writer-wins per path.
//!
//! **Event log.** Every stored change is an event of a *stream*: the project (reporting and
//! project notes) or the user (personal notes). A writer takes the stream lock ([`begin`]):
//! a per-process lock first, then a PostgreSQL advisory lock held until its transaction commits.
//! Under the lock it changes the data (through the regular domain services), allocates the next
//! version (`head + 1`, so versions have no gaps and commit in order) and stores the event.
//! After the commit the event is published on the [`Hub`]. Readers that need a snapshot that
//! matches a version (the `collab.init` message) take the same lock in shared mode.
//!
//! **REST writes.** The domain services open a [`Batch`] around their writes and describe
//! what changed ([`Batch::diff_fields`], [`Batch::push`]); text fields become
//! `collab.update_text` events (a change set from the old to the new text), other values
//! `collab.update_key`. When a service runs on behalf of a collaboration message the outer
//! batch already holds the lock ([`within`]); the service's batch is then *nested*: it neither
//! locks nor stores anything, and hands its events to the message handler.
//!
//! **Retention.** Events older than [`RETENTION_HOURS`] are removed by the periodic task
//! `cleanup_collab_events` ([`cleanup`]), which remembers the highest removed version per
//! stream; updates based on an older version get an error with code `resync`.

pub mod hub;
pub mod paths;
pub mod session;

use std::sync::{Arc, Mutex};

use axiom_db::sqlx::{PgConnection, Postgres, Transaction};
use serde_json::{Map, Value, json};
use tokio::sync::{OwnedRwLockWriteGuard, OwnedSemaphorePermit};
use uuid::Uuid;

pub use hub::{Envelope, Hub};

use crate::{ApiError, AppContext};

pub const UPDATE_TEXT: &str = "collab.update_text";
pub const UPDATE_KEY: &str = "collab.update_key";
pub const CREATE: &str = "collab.create";
pub const DELETE: &str = "collab.delete";
pub const SORT: &str = "collab.sort";
pub const UPDATE_EXCALIDRAW: &str = "collab.update_excalidraw";

/// Events are kept this long; older bases must resync.
pub const RETENTION_HOURS: i64 = 24;
/// Clients not seen for this long are dropped from the client lists.
pub const CLIENT_TIMEOUT_SECS: i64 = 120;

/// Body keys starting with this prefix are stored but never sent to clients.
const PRIVATE_PREFIX: char = '_';

/// One change to store and broadcast.
#[derive(Clone, Debug)]
pub struct Change {
    pub kind: &'static str,
    pub path: String,
    pub client_id: Option<String>,
    /// Message fields besides `type`, `path`, `version` and `client_id`.
    pub body: Map<String, Value>,
}

impl Change {
    pub fn new(kind: &'static str, path: impl Into<String>, body: Value) -> Change {
        Change {
            kind,
            path: path.into(),
            client_id: None,
            body: match body {
                Value::Object(m) => m,
                _ => Map::new(),
            },
        }
    }

    pub fn key(path: impl Into<String>, value: Value) -> Change {
        Change::new(UPDATE_KEY, path, json!({ "value": value }))
    }

    pub fn create(path: impl Into<String>, value: Value) -> Change {
        Change::new(CREATE, path, json!({ "value": value }))
    }

    pub fn delete(path: impl Into<String>) -> Change {
        Change::new(DELETE, path, json!({}))
    }

    pub fn sort(path: impl Into<String>, items: Vec<Value>) -> Change {
        Change::new(SORT, path, json!({ "sort": items }))
    }

    /// A text change replacing `old` with `new` (`None` when they are equal).
    pub fn text(path: impl Into<String>, old: &str, new: &str) -> Option<Change> {
        if old == new {
            return None;
        }
        let changes = axiom_ot::ChangeSet::diff(old, new).to_json().ok()?;
        Some(Change::new(
            UPDATE_TEXT,
            path,
            json!({ "updates": [{ "changes": changes }] }),
        ))
    }
}

/// The message clients receive for a stored event.
pub fn event_message(
    kind: &str,
    path: &str,
    version: i64,
    client_id: Option<&str>,
    body: &Map<String, Value>,
) -> Value {
    let mut m = Map::new();
    m.insert("type".into(), json!(kind));
    m.insert("path".into(), json!(path));
    m.insert("version".into(), json!(version));
    m.insert("client_id".into(), json!(client_id));
    for (k, v) in body {
        if !k.starts_with(PRIVATE_PREFIX) {
            m.insert(k.clone(), v.clone());
        }
    }
    Value::Object(m)
}

// ---- nesting: services called from a collaboration message ----

/// State shared between a message handler that holds a stream lock and the services it calls.
pub(crate) struct Within {
    related: Uuid,
    /// Whether the handler wants the services' events (create/delete/sort messages).
    collect: bool,
    collected: Mutex<Vec<Change>>,
}

impl Within {
    pub(crate) fn take(&self) -> Vec<Change> {
        std::mem::take(&mut *self.collected.lock().expect("collab collector"))
    }
}

tokio::task_local! {
    static WITHIN: Arc<Within>;
}

/// Runs `fut` (service calls) inside a handler that already holds the lock of `related`.
pub(crate) async fn within<F: std::future::Future>(
    related: Uuid,
    collect: bool,
    fut: F,
) -> (F::Output, Vec<Change>) {
    let w = Arc::new(Within {
        related,
        collect,
        collected: Mutex::new(Vec::new()),
    });
    let out = WITHIN.scope(w.clone(), fut).await;
    let changes = w.take();
    (out, changes)
}

// ---- batches ----

struct Held {
    _local: OwnedRwLockWriteGuard<()>,
    tx: Transaction<'static, Postgres>,
    _turn: OwnedSemaphorePermit,
}

/// Changes of one write, stored and published together under the stream lock.
pub struct Batch {
    related: Uuid,
    held: Option<Held>,
    nested: Option<Arc<Within>>,
    changes: Vec<Change>,
    recheck: bool,
}

/// Starts a write to the stream `related` (project or user id): waits for its lock.
pub async fn begin(ctx: &AppContext, related: Uuid) -> Result<Batch, ApiError> {
    if let Ok(w) = WITHIN.try_with(|w| w.clone())
        && w.related == related
    {
        return Ok(Batch {
            related,
            held: None,
            nested: Some(w),
            changes: Vec::new(),
            recheck: false,
        });
    }
    let local = ctx.collab.stream_lock(related).write_owned().await;
    let turn = ctx.collab.turn().await;
    let mut tx = ctx.db.pool.begin().await.map_err(axiom_db::DbError::from)?;
    axiom_db::collab::lock(&mut tx, related, false).await?;
    Ok(Batch {
        related,
        held: Some(Held {
            _local: local,
            tx,
            _turn: turn,
        }),
        nested: None,
        changes: Vec::new(),
        recheck: false,
    })
}

/// Runs `fut` while holding the write lock of the stream `related`, so that no other writer
/// (collaboration message, REST call, assistant) changes the stream between the reads and the
/// writes `fut` makes. Services called inside do not lock again; their changes are stored and
/// published together when `fut` has finished (also when it failed after writing something).
///
/// The outer `Result` is the lock or event store failing, the inner one is `fut`'s own result.
pub async fn exclusive<T, E, F>(
    ctx: &AppContext,
    related: Uuid,
    fut: F,
) -> Result<Result<T, E>, ApiError>
where
    F: std::future::Future<Output = Result<T, E>>,
{
    let mut batch = begin(ctx, related).await?;
    let (out, changes) = within(related, true, fut).await;
    batch.extend(changes);
    batch.commit(ctx).await?;
    Ok(out)
}

impl Batch {
    /// Whether the described changes are used (a nested batch whose handler records its own
    /// event ignores them, so callers can skip computing them).
    pub fn recording(&self) -> bool {
        match &self.nested {
            Some(w) => w.collect,
            None => true,
        }
    }

    pub fn related(&self) -> Uuid {
        self.related
    }

    /// The locked connection (`None` for nested batches).
    pub fn conn(&mut self) -> Option<&mut PgConnection> {
        self.held.as_mut().map(|h| &mut *h.tx)
    }

    pub fn push(&mut self, c: Change) {
        if self.recording() {
            self.changes.push(c);
        }
    }

    pub fn extend(&mut self, cs: impl IntoIterator<Item = Change>) {
        for c in cs {
            self.push(c);
        }
    }

    /// Sessions of the stream check their access again after the commit.
    pub fn recheck(&mut self) {
        self.recheck = true;
    }

    /// Describes the change of an object (API JSON before and after) under `prefix`:
    /// `keys` are compared as whole values, `text_keys` as text; `data` (when given) is the key
    /// of a field-data object whose fields are compared one by one (strings as text).
    pub fn diff_fields(
        &mut self,
        prefix: &str,
        old: &Value,
        new: &Value,
        keys: &[&str],
        text_keys: &[&str],
        data: Option<&str>,
    ) {
        if !self.recording() {
            return;
        }
        for k in keys {
            let (a, b) = (&old[*k], &new[*k]);
            if a != b {
                self.changes
                    .push(Change::key(format!("{prefix}.{k}"), b.clone()));
            }
        }
        for k in text_keys {
            diff_value(
                &format!("{prefix}.{k}"),
                &old[*k],
                &new[*k],
                &mut self.changes,
            );
        }
        if let Some(d) = data {
            let empty = Map::new();
            let a = old[d].as_object().unwrap_or(&empty);
            let b = new[d].as_object().unwrap_or(&empty);
            for (k, v) in b {
                diff_value(
                    &format!("{prefix}.{d}.{k}"),
                    a.get(k).unwrap_or(&Value::Null),
                    v,
                    &mut self.changes,
                );
            }
            for k in a.keys().filter(|k| !b.contains_key(*k)) {
                self.changes
                    .push(Change::key(format!("{prefix}.{d}.{k}"), Value::Null));
            }
        }
    }

    /// Stores the changes (new versions) and publishes them. A nested batch hands its changes
    /// to the handler instead. Returns the stream version after the commit (`None` when nested).
    pub async fn commit(mut self, ctx: &AppContext) -> Result<Option<i64>, ApiError> {
        if let Some(w) = &self.nested {
            if w.collect {
                w.collected
                    .lock()
                    .expect("collab collector")
                    .append(&mut self.changes);
            }
            return Ok(None);
        }
        let held = self.held.take().expect("held lock");
        let changes = std::mem::take(&mut self.changes);
        store_and_publish(ctx, self.related, held, changes, self.recheck)
            .await
            .map(Some)
    }
}

async fn store_and_publish(
    ctx: &AppContext,
    related: Uuid,
    mut held: Held,
    changes: Vec<Change>,
    recheck: bool,
) -> Result<i64, ApiError> {
    let head = axiom_db::collab::head(&mut *held.tx, related).await?;
    let mut messages = Vec::with_capacity(changes.len());
    for (i, c) in changes.iter().enumerate() {
        let version = head + 1 + i as i64;
        let sealed = ctx.cipher.enc_json(&Value::Object(c.body.clone()))?;
        axiom_db::collab::insert(
            &mut *held.tx,
            &axiom_db::collab::NewEvent {
                related_id: related,
                version,
                path: &c.path,
                kind: c.kind,
                client_id: c.client_id.as_deref(),
                data: &sealed,
            },
        )
        .await?;
        match c.kind {
            UPDATE_TEXT => map_comment_ranges(&mut held.tx, related, c).await?,
            UPDATE_KEY => drop_comment_ranges(&mut held.tx, related, c).await?,
            _ => {}
        }
        messages.push((
            version,
            event_message(c.kind, &c.path, version, c.client_id.as_deref(), &c.body),
        ));
    }
    let new_head = head + changes.len() as i64;
    held.tx.commit().await.map_err(axiom_db::DbError::from)?;
    drop(held._local);
    for (version, message) in messages {
        ctx.collab
            .publish(Envelope {
                topic: Envelope::stream_topic(related),
                version: Some(version),
                message,
                recheck: false,
            })
            .await;
    }
    if recheck {
        signal_recheck(ctx, related).await;
    }
    Ok(new_head)
}

/// Asks every session of a stream to check its access now (membership changed, project
/// finished or deleted, share revoked, …).
pub async fn signal_recheck(ctx: &AppContext, related: Uuid) {
    ctx.collab
        .publish(Envelope {
            topic: Envelope::stream_topic(related),
            version: None,
            message: Value::Null,
            recheck: true,
        })
        .await;
}

/// Topic of the drawing updates of a note (shared by member and share-link sessions).
pub(crate) fn drawing_topic(note: Uuid) -> String {
    format!("drawing:{note}")
}

/// Sends accepted drawing elements of a note to everyone who has the drawing open.
pub async fn publish_drawing(
    ctx: &AppContext,
    note: Uuid,
    client_id: Option<&str>,
    elements: Vec<Value>,
) {
    publish_ephemeral(
        ctx,
        drawing_topic(note),
        json!({"type": UPDATE_EXCALIDRAW, "client_id": client_id, "elements": elements}),
    )
    .await;
}

/// Publishes a message that is not stored (awareness, drawings, client list changes).
pub async fn publish_ephemeral(ctx: &AppContext, topic: String, message: Value) {
    ctx.collab
        .publish(Envelope {
            topic,
            version: None,
            message,
            recheck: false,
        })
        .await;
}

fn diff_value(path: &str, old: &Value, new: &Value, out: &mut Vec<Change>) {
    if old == new {
        return;
    }
    match (old, new) {
        (Value::String(a), Value::String(b)) => out.extend(Change::text(path, a, b)),
        (Value::Null, Value::String(b)) => out.extend(Change::text(path, "", b)),
        _ => out.push(Change::key(path, new.clone())),
    }
}

/// After a value was replaced: a passage somebody commented on that ends behind the new text is
/// not there any more. The comment stays.
async fn drop_comment_ranges(
    tx: &mut Transaction<'static, Postgres>,
    project_id: Uuid,
    c: &Change,
) -> Result<(), ApiError> {
    if !(c.path.starts_with("findings.") || c.path.starts_with("sections.")) {
        return Ok(());
    }
    let rows = axiom_db::comments::list(&mut **tx, project_id, Some(&c.path), None).await?;
    for row in rows
        .iter()
        .filter(|r| paths::covers(&c.path, &r.field_path))
    {
        let Some(end) = row.text_range.as_ref().and_then(|r| r["to"].as_u64()) else {
            continue;
        };
        let inside = row.field_path[c.path.len()..].trim_start_matches('.');
        let inside: Vec<&str> = inside.split('.').filter(|s| !s.is_empty()).collect();
        let text = paths::get(&c.body["value"], &inside).and_then(Value::as_str);
        if text.map_or(0, |t| t.encode_utf16().count() as u64) < end {
            axiom_db::comments::set_text_range(&mut **tx, row.id, None).await?;
        }
    }
    Ok(())
}

/// Moves the text ranges of comments on `c.path` through the change sets of `c`, one update
/// after the other (as the editor does). A range whose text was deleted entirely is cleared.
async fn map_comment_ranges(
    tx: &mut Transaction<'static, Postgres>,
    project_id: Uuid,
    c: &Change,
) -> Result<(), ApiError> {
    if !(c.path.starts_with("findings.") || c.path.starts_with("sections.")) {
        return Ok(());
    }
    let sets: Vec<axiom_ot::ChangeSet> = c.body["updates"]
        .as_array()
        .map(|us| {
            us.iter()
                .filter_map(|u| axiom_ot::ChangeSet::from_json(&u["changes"]).ok())
                .collect()
        })
        .unwrap_or_default();
    if sets.is_empty() {
        return Ok(());
    }
    let rows = axiom_db::comments::list(&mut **tx, project_id, Some(&c.path), None).await?;
    for row in rows.iter().filter(|r| r.field_path == c.path) {
        let Some(range) = &row.text_range else {
            continue;
        };
        let (Some(mut from), Some(mut to)) = (
            range["from"].as_u64().map(|n| n as usize),
            range["to"].as_u64().map(|n| n as usize),
        ) else {
            continue;
        };
        let was_empty = from >= to;
        let mut ok = true;
        for s in &sets {
            match (s.map_pos(from, 1), s.map_pos(to, -1)) {
                (Ok(f), Ok(t)) => {
                    from = f;
                    to = t.max(f);
                }
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        let new_range = if !ok || (!was_empty && from >= to) {
            None
        } else {
            Some(json!({"from": from, "to": to}))
        };
        if new_range.as_ref() != Some(range) {
            axiom_db::comments::set_text_range(&mut **tx, row.id, new_range.as_ref()).await?;
        }
    }
    Ok(())
}

/// Periodic task `cleanup_collab_events`: drops events past retention (raising the streams'
/// watermarks) and clients that stopped reporting.
pub async fn cleanup(ctx: &AppContext) -> Result<String, ApiError> {
    let now = chrono::Utc::now();
    let events =
        axiom_db::collab::prune(&ctx.db.pool, now - chrono::Duration::hours(RETENTION_HOURS))
            .await?;
    let gone = axiom_db::collab::prune_clients(
        &ctx.db.pool,
        now - chrono::Duration::seconds(CLIENT_TIMEOUT_SECS * 2),
    )
    .await?;
    for c in &gone {
        publish_ephemeral(
            ctx,
            c.channel.clone(),
            json!({"type": "collab.disconnect", "client_id": c.client_id}),
        )
        .await;
    }
    Ok(format!(
        "{events} collaboration events and {} stale clients removed",
        gone.len()
    ))
}

/// Forgets the event stream of a deleted project or user and tells its sessions.
pub async fn forget_stream(ctx: &AppContext, related: Uuid) -> Result<(), ApiError> {
    axiom_db::collab::forget(&ctx.db.pool, related).await?;
    signal_recheck(ctx, related).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_changes_are_minimal_change_sets() {
        let c = Change::text("notes.x.text", "hello world", "hello brave world").unwrap();
        assert_eq!(c.kind, UPDATE_TEXT);
        assert_eq!(
            c.body["updates"][0]["changes"],
            json!([6, [0, "brave "], 5])
        );
        assert!(Change::text("p", "same", "same").is_none());
    }

    #[test]
    fn private_fields_stay_on_the_server() {
        let mut body = Map::new();
        body.insert("updates".into(), json!([]));
        body.insert("_ref".into(), json!("abc"));
        let m = event_message(UPDATE_TEXT, "p", 3, None, &body);
        assert!(m.get("_ref").is_none());
        assert_eq!(m["version"], 3);
        assert!(m["client_id"].is_null());
    }
}
