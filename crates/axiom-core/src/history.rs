//! History: snapshots of projects, sections, findings, notes, designs and templates (spec
//! S10) for timelines, point-in-time views and restoring older versions.
//!
//! The services call [`record`] after every change with the object as the API shows it. Changes
//! of one user to one object are collected in a single entry for an editing window of
//! [`MERGE_WINDOW_MINUTES`] (the entry then holds the newest snapshot and the time of the last
//! change); creations and deletions always get their own entry. Older history is thinned by
//! the periodic task `cleanup_history` ([`thin`]): one entry per object and hour after a day,
//! one per object and day after [`DAILY_AFTER_DAYS`] days.
//!
//! Point-in-time views ([`snapshot_as_of`], [`project_as_of`]) answer with the newest snapshot
//! taken at or before the requested time.

use std::collections::HashMap;

use axiom_db::history::{HistoryRow, ObjectKey, Timeline};
use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, Utc};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::pagination::{Page, PageRequest};
use crate::users::UserService;
use crate::{ApiError, AppContext};

/// Changes by the same user within this many minutes share one entry.
pub const MERGE_WINDOW_MINUTES: i64 = 5;
/// Entries older than this many hours are thinned to one per object and hour.
pub const HOURLY_AFTER_HOURS: i64 = 24;
/// Entries older than this many days are thinned to one per object and day.
pub const DAILY_AFTER_DAYS: i64 = 30;

/// What changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryKind {
    Created,
    Changed,
    Deleted,
}

impl HistoryKind {
    fn symbol(self) -> &'static str {
        match self {
            HistoryKind::Created => "+",
            HistoryKind::Changed => "~",
            HistoryKind::Deleted => "-",
        }
    }
}

/// Kind of object a snapshot belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryObject {
    Project,
    Section,
    Finding,
    Design,
    Template,
    TemplateTranslation,
    ProjectNote,
    UserNote,
}

impl HistoryObject {
    pub fn as_str(self) -> &'static str {
        match self {
            HistoryObject::Project => "project",
            HistoryObject::Section => "section",
            HistoryObject::Finding => "finding",
            HistoryObject::Design => "design",
            HistoryObject::Template => "template",
            HistoryObject::TemplateTranslation => "template_translation",
            HistoryObject::ProjectNote => "project_note",
            HistoryObject::UserNote => "user_note",
        }
    }
}

/// One change to record.
#[derive(Clone, Debug)]
pub struct HistoryEvent {
    pub kind: HistoryKind,
    pub object: HistoryObject,
    pub object_id: String,
    pub project_id: Option<Uuid>,
    pub user_id: Option<Uuid>,
    /// The object as the API returns it after the change (before it, for deletions).
    pub snapshot: Value,
}

/// Records a snapshot. Never fails the operation that changed the object (problems are
/// logged).
pub async fn record(ctx: &AppContext, event: HistoryEvent) {
    if let Err(e) = store(ctx, &event).await {
        tracing::warn!(
            object = event.object.as_str(),
            id = %event.object_id,
            "history snapshot not stored: {}",
            e.message()
        );
    }
    // Templates: every translation has its own timeline.
    if event.object == HistoryObject::Template
        && let Some(list) = event.snapshot.get("translations").and_then(Value::as_array)
    {
        for t in list {
            let Some(tid) = t.get("id").and_then(Value::as_str) else {
                continue;
            };
            if let Err(e) = store_translation(ctx, &event, tid, t).await {
                tracing::warn!(
                    "history snapshot of translation {tid} not stored: {}",
                    e.message()
                );
            }
        }
    }
}

fn key_of(event: &HistoryEvent) -> ObjectKey<'_> {
    ObjectKey {
        model: event.object.as_str(),
        object_id: &event.object_id,
        project_id: event.project_id,
    }
}

async fn store(ctx: &AppContext, event: &HistoryEvent) -> Result<(), ApiError> {
    let sealed = ctx.cipher.enc_json(&event.snapshot)?;
    let key = key_of(event);
    if event.kind == HistoryKind::Changed
        && let Some(last) = axiom_db::history::latest(&ctx.db.pool, key).await?
        && last.history_type == "~"
        && last.user_id == event.user_id
        && last.window_start > Utc::now() - Duration::minutes(MERGE_WINDOW_MINUTES)
    {
        axiom_db::history::merge(&ctx.db.pool, last.id, &sealed).await?;
        return Ok(());
    }
    axiom_db::history::insert(
        &ctx.db.pool,
        key,
        event.kind.symbol(),
        event.user_id,
        &sealed,
    )
    .await?;
    Ok(())
}

/// A translation entry, unless the translation did not change since its last entry.
async fn store_translation(
    ctx: &AppContext,
    event: &HistoryEvent,
    tid: &str,
    snapshot: &Value,
) -> Result<(), ApiError> {
    let key = ObjectKey {
        model: HistoryObject::TemplateTranslation.as_str(),
        object_id: tid,
        project_id: None,
    };
    let last = axiom_db::history::latest(&ctx.db.pool, key).await?;
    let kind = match (&last, event.kind) {
        (_, HistoryKind::Deleted) => HistoryKind::Deleted,
        (None, _) => HistoryKind::Created,
        (Some(row), _) => {
            let before: Value = ctx.cipher.dec_json(&row.data)?;
            if row.history_type != "-" && same_content(&before, snapshot) {
                return Ok(());
            }
            HistoryKind::Changed
        }
    };
    store(
        ctx,
        &HistoryEvent {
            kind,
            object: HistoryObject::TemplateTranslation,
            object_id: tid.to_string(),
            project_id: None,
            user_id: event.user_id,
            snapshot: snapshot.clone(),
        },
    )
    .await
}

/// Equal apart from the `updated` time.
fn same_content(a: &Value, b: &Value) -> bool {
    let strip = |v: &Value| {
        let mut v = v.clone();
        if let Some(m) = v.as_object_mut() {
            m.remove("updated");
        }
        v
    };
    strip(a) == strip(b)
}

// ---- timelines ----

/// Title of a snapshot for timelines.
fn title_of(model: &str, snapshot: &Value) -> String {
    let s = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_string);
    let found = match model {
        "section" => s(snapshot.get("label")).or_else(|| s(snapshot.pointer("/data/title"))),
        "project" | "design" => s(snapshot.get("name")),
        "project_note" | "user_note" => s(snapshot.get("title")),
        "template" => snapshot
            .get("translations")
            .and_then(Value::as_array)
            .and_then(|list| {
                list.iter()
                    .find(|t| t.get("is_main").and_then(Value::as_bool) == Some(true))
                    .or(list.first())
            })
            .and_then(|t| s(t.pointer("/data/title"))),
        _ => None,
    };
    found
        .or_else(|| s(snapshot.pointer("/data/title")))
        .or_else(|| s(snapshot.get("title")))
        .or_else(|| s(snapshot.get("name")))
        .unwrap_or_default()
}

/// Timeline entries, newest first.
pub async fn timeline(
    ctx: &AppContext,
    which: Timeline<'_>,
    page: PageRequest,
) -> Result<Page<Value>, ApiError> {
    let rows = axiom_db::history::timeline(&ctx.db.pool, which, page.offset, page.limit).await?;
    let page = page.finish(rows);
    let mut ids: Vec<Uuid> = page.items.iter().filter_map(|r| r.user_id).collect();
    ids.sort();
    ids.dedup();
    let users: HashMap<Uuid, Value> = UserService::get_many(ctx, &ids)
        .await?
        .into_iter()
        .map(|u| (u.id, u.short_json()))
        .collect();
    let mut items = Vec::with_capacity(page.items.len());
    for r in &page.items {
        let snapshot: Value = ctx.cipher.dec_json(&r.data).unwrap_or(Value::Null);
        items.push(json!({
            "id": r.id,
            "history_date": r.history_date,
            "history_type": r.history_type,
            "history_change_reason": null,
            "history_title": title_of(&r.model, &snapshot),
            "history_user": r.user_id.and_then(|u| users.get(&u).cloned()),
            "history_model": r.model,
            "object_id": r.object_id,
            "project_id": r.project_id,
        }));
    }
    Ok(Page {
        items,
        next: page.next,
        previous: page.previous,
    })
}

// ---- point-in-time views ----

/// A time from a URL: RFC 3339, `YYYY-MM-DDTHH:MM:SS[.ffffff]` (UTC), or a date (its end).
pub fn parse_date(s: &str) -> Result<DateTime<Utc>, ApiError> {
    let s = s.trim();
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Ok(t.with_timezone(&Utc));
    }
    // A `+` of the offset may arrive as a space when the client did not encode it.
    if let Ok(t) = DateTime::parse_from_rfc3339(&s.replace(' ', "+")) {
        return Ok(t.with_timezone(&Utc));
    }
    for fmt in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f"] {
        if let Ok(t) = NaiveDateTime::parse_from_str(s, fmt) {
            return Ok(t.and_utc());
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        let end = d
            .and_hms_micro_opt(23, 59, 59, 999_999)
            .expect("valid time");
        return Ok(end.and_utc());
    }
    Err(ApiError::bad_request("Invalid date."))
}

fn open(ctx: &AppContext, row: &HistoryRow) -> Result<Option<Value>, ApiError> {
    if row.history_type == "-" {
        return Ok(None);
    }
    Ok(Some(ctx.cipher.dec_json(&row.data)?))
}

/// The snapshot of an object at `at` (404 when it did not exist then).
pub async fn snapshot_as_of(
    ctx: &AppContext,
    key: ObjectKey<'_>,
    at: DateTime<Utc>,
) -> Result<Value, ApiError> {
    let row = axiom_db::history::as_of(&ctx.db.pool, key, at)
        .await?
        .ok_or_else(ApiError::not_found)?;
    open(ctx, &row)?.ok_or_else(ApiError::not_found)
}

/// Like [`snapshot_as_of`], but an object without any history (never changed since history
/// exists) is taken as it is now (`current`).
pub async fn snapshot_or_current(
    ctx: &AppContext,
    key: ObjectKey<'_>,
    at: DateTime<Utc>,
    current: impl FnOnce() -> Option<Value>,
) -> Result<Option<Value>, ApiError> {
    if let Some(row) = axiom_db::history::as_of(&ctx.db.pool, key, at).await? {
        return open(ctx, &row);
    }
    match axiom_db::history::first(&ctx.db.pool, key).await? {
        // Only changes after `at` are known: the oldest snapshot is the closest one.
        Some(first) if first.history_type != "+" => open(ctx, &first),
        Some(_) => Ok(None),
        None => Ok(current()),
    }
}

/// A project as it was at `at`: the project snapshot plus its sections, findings and notes at
/// that time. `current_sections` are used for sections without history.
pub async fn project_as_of(
    ctx: &AppContext,
    project_id: Uuid,
    at: DateTime<Utc>,
    current_sections: Vec<Value>,
) -> Result<Value, ApiError> {
    let key = ObjectKey {
        model: HistoryObject::Project.as_str(),
        object_id: &project_id.to_string(),
        project_id: Some(project_id),
    };
    let mut project = snapshot_as_of(ctx, key, at).await?;
    let mut sections = Vec::new();
    for current in current_sections {
        let Some(id) = current
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            continue;
        };
        let key = ObjectKey {
            model: HistoryObject::Section.as_str(),
            object_id: &id,
            project_id: Some(project_id),
        };
        if let Some(s) = snapshot_or_current(ctx, key, at, || Some(current.clone())).await? {
            sections.push(s);
        }
    }
    let mut lists = Map::new();
    for (model, name) in [
        (HistoryObject::Finding, "findings"),
        (HistoryObject::ProjectNote, "notes"),
    ] {
        let rows =
            axiom_db::history::project_as_of(&ctx.db.pool, project_id, model.as_str(), at).await?;
        let mut items = Vec::new();
        for r in &rows {
            if let Some(v) = open(ctx, r)? {
                items.push(v);
            }
        }
        lists.insert(name.into(), Value::Array(items));
    }
    let m = project
        .as_object_mut()
        .ok_or_else(|| ApiError::internal("project snapshot is not an object"))?;
    m.insert("id".into(), json!(project_id));
    m.insert("sections".into(), Value::Array(sections));
    for (k, v) in lists {
        m.insert(k, v);
    }
    Ok(project)
}

/// Periodic task `cleanup_history`.
pub async fn thin(ctx: &AppContext) -> Result<u64, ApiError> {
    let now = Utc::now();
    Ok(axiom_db::history::thin(
        &ctx.db.pool,
        now - Duration::hours(HOURLY_AFTER_HOURS),
        now - Duration::days(DAILY_AFTER_DAYS),
    )
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_parsed() {
        let t = parse_date("2026-12-02T09:14:57.801257Z").unwrap();
        assert_eq!(t.timestamp_subsec_micros(), 801_257);
        assert_eq!(
            parse_date("2026-12-02T10:14:57+01:00").unwrap(),
            parse_date("2026-12-02T09:14:57Z").unwrap()
        );
        assert_eq!(
            parse_date("2026-12-02T10:14:57 01:00").unwrap(),
            parse_date("2026-12-02T09:14:57Z").unwrap()
        );
        assert_eq!(
            parse_date("2000-01-01").unwrap().to_rfc3339(),
            "2000-01-01T23:59:59.999999+00:00"
        );
        assert!(parse_date("yesterday").is_err());
    }

    #[test]
    fn titles() {
        assert_eq!(
            title_of("finding", &json!({"data": {"title": "SQLi"}})),
            "SQLi"
        );
        assert_eq!(
            title_of(
                "section",
                &json!({"label": "Summary", "data": {"title": "x"}})
            ),
            "Summary"
        );
        assert_eq!(
            title_of("project_note", &json!({"title": "Recon"})),
            "Recon"
        );
        assert_eq!(
            title_of(
                "template",
                &json!({"translations": [{"is_main": false, "data": {"title": "B"}},
                                         {"is_main": true, "data": {"title": "A"}}]})
            ),
            "A"
        );
        assert_eq!(title_of("project", &json!({})), "");
    }
}
