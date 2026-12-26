//! Domain events for plugins (`project.created`, `finding.updated`, …).
//!
//! Emitting never blocks or fails: events go to an in-process broadcast channel that the plugin
//! dispatcher consumes; when nobody listens they are dropped.

use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::AppContext;

#[derive(Clone, Debug, Serialize)]
pub struct Event {
    /// `project.created`, `project.updated`, `project.finished`, `project.archived`,
    /// `project.deleted`, `finding.created`, `finding.updated`, `finding.deleted`,
    /// `section.updated`, `note.created`, `note.updated`, `note.deleted`.
    #[serde(rename = "type")]
    pub kind: String,
    pub project_id: Option<Uuid>,
    /// Finding/section/note id.
    pub object_id: Option<String>,
    pub user_id: Option<Uuid>,
    pub timestamp: chrono::DateTime<chrono::Utc>,
    /// Event specific details (e.g. changed field ids).
    pub data: Value,
}

pub const CAPACITY: usize = 4096;

pub fn emit(
    ctx: &AppContext,
    kind: &str,
    project_id: Option<Uuid>,
    object_id: Option<String>,
    user_id: Option<Uuid>,
    data: Value,
) {
    let _ = ctx.events.send(Event {
        kind: kind.to_string(),
        project_id,
        object_id,
        user_id,
        timestamp: chrono::Utc::now(),
        data,
    });
}
