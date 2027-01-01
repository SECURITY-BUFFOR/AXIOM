//! Audit log: security-relevant actions, who took them and what they concerned.
//!
//! Every entry has an event code of the form `<area>.<object>[.<action>]` (see [`Event`]), the
//! acting user (none for anonymous or automatic actions), an optional subject (the account,
//! project, group, design or template concerned) and a JSON object with details. The actor's
//! and subject's names and the details are stored sealed, so the log stays readable after the
//! user or object is gone.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use axiom_db::audit::{AuditRow, EventFilter, NewEntry};

use crate::pagination::Page;
use crate::users::{User, UserService};
use crate::{ApiError, AppContext};

/// Details of a change: `{"changed": [names], "old": {…}, "new": {…}}` with the `fields` whose
/// values differ. `None` when none does.
pub fn changes(before: &Value, after: &Value, fields: &[&str]) -> Option<Value> {
    let (mut old, mut new) = (Map::new(), Map::new());
    let changed: Vec<&&str> = fields
        .iter()
        .filter(|f| before[**f] != after[**f])
        .collect();
    for field in &changed {
        old.insert(field.to_string(), before[**field].clone());
        new.insert(field.to_string(), after[**field].clone());
    }
    (!changed.is_empty()).then(|| json!({"changed": changed, "old": old, "new": new}))
}

macro_rules! events {
    ($($variant:ident => $code:literal, $label:literal;)*) => {
        /// Everything the audit log records.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Event {
            $($variant,)*
        }

        impl Event {
            /// All events, grouped by area.
            pub const ALL: &'static [Event] = &[$(Event::$variant,)*];

            /// The stored and published code.
            pub fn code(self) -> &'static str {
                match self {
                    $(Event::$variant => $code,)*
                }
            }

            /// A short English description (used in server logs).
            pub fn label(self) -> &'static str {
                match self {
                    $(Event::$variant => $label,)*
                }
            }
        }
    };
}

events! {
    // Signing in and sessions.
    SignInSucceeded => "auth.sign_in.succeeded", "Signed in";
    SignInFailed => "auth.sign_in.failed", "Sign-in failed";
    SignedOut => "auth.sign_out", "Signed out";
    AdminModeOn => "auth.admin_mode.on", "Administrator mode switched on";
    AdminModeOff => "auth.admin_mode.off", "Administrator mode switched off";
    // Credentials of one account.
    PasswordChanged => "account.password.changed", "Password changed";
    PasswordResetRequested => "account.password.reset_requested", "Password reset requested";
    MfaMethodAdded => "account.mfa.added", "Second factor added";
    MfaMethodUpdated => "account.mfa.updated", "Second factor changed";
    MfaMethodRemoved => "account.mfa.removed", "Second factor removed";
    ApiTokenCreated => "account.api_token.created", "API token created";
    ApiTokenRevoked => "account.api_token.revoked", "API token revoked";
    PublicKeyAdded => "account.public_key.added", "Public key added";
    PublicKeyUpdated => "account.public_key.updated", "Public key changed";
    PublicKeyRemoved => "account.public_key.removed", "Public key removed";
    IdentityLinked => "account.identity.linked", "Sign-in identity linked";
    IdentityUnlinked => "account.identity.unlinked", "Sign-in identity unlinked";
    // User administration.
    UserCreated => "user.created", "User created";
    UserUpdated => "user.updated", "User updated";
    UserRolesChanged => "user.roles.changed", "User roles changed";
    UserDeleted => "user.deleted", "User deleted";
    // User groups.
    GroupCreated => "group.created", "Group created";
    GroupUpdated => "group.updated", "Group updated";
    GroupDeleted => "group.deleted", "Group deleted";
    // Projects.
    ProjectCreated => "project.created", "Project created";
    ProjectDeleted => "project.deleted", "Project deleted";
    ProjectMemberAdded => "project.member.added", "Project member added";
    ProjectMemberRemoved => "project.member.removed", "Project member removed";
    ProjectArchived => "project.archived", "Project archived";
    ProjectRestored => "project.restored", "Project restored from archive";
    ProjectsImported => "project.imported", "Projects imported";
    ProjectsExported => "project.exported", "Projects exported";
    // Shared note links.
    ShareLinkCreated => "share.link.created", "Note share link created";
    ShareLinkUpdated => "share.link.updated", "Note share link changed";
    ShareLinkRevoked => "share.link.revoked", "Note share link revoked";
    ShareLinkLocked => "share.link.locked", "Note share link locked after wrong passwords";
    // Designs.
    DesignCreated => "design.created", "Design created";
    DesignDeleted => "design.deleted", "Design deleted";
    DesignsImported => "design.imported", "Designs imported";
    DesignsExported => "design.exported", "Designs exported";
    // Finding templates.
    TemplateCreated => "template.created", "Template created";
    TemplateDeleted => "template.deleted", "Template deleted";
    TemplatesImported => "template.imported", "Templates imported";
    TemplatesExported => "template.exported", "Templates exported";
    // Backups.
    BackupCreated => "backup.created", "Backup created";
    BackupRestored => "backup.restored", "Backup restored";
    // Instance configuration and plugins.
    SettingsChanged => "settings.changed", "Settings changed";
    NoticeCreated => "notice.created", "Notice to users created";
    NoticeUpdated => "notice.updated", "Notice to users changed";
    NoticeDeleted => "notice.deleted", "Notice to users deleted";
    PluginEnabled => "plugin.enabled", "Plugin enabled";
    PluginDisabled => "plugin.disabled", "Plugin disabled";
}

impl Event {
    pub fn from_code(code: &str) -> Option<Event> {
        Event::ALL.iter().copied().find(|e| e.code() == code)
    }

    /// The first part of the code (`auth`, `account`, `user`, `project`, ...).
    pub fn area(self) -> &'static str {
        self.code().split('.').next().unwrap_or_default()
    }

    /// True when `area` is the area of at least one event.
    pub fn is_area(area: &str) -> bool {
        Event::ALL.iter().any(|e| e.area() == area)
    }
}

/// What an entry is about.
#[derive(Clone, Debug)]
pub struct Subject {
    pub kind: &'static str,
    pub id: Uuid,
    pub name: String,
}

impl Subject {
    pub fn new(kind: &'static str, id: Uuid, name: impl Into<String>) -> Self {
        Subject {
            kind,
            id,
            name: name.into(),
        }
    }

    pub fn user(user: &User) -> Self {
        Self::new("user", user.id, user.username.clone())
    }

    pub fn project(id: Uuid, name: impl Into<String>) -> Self {
        Self::new("project", id, name)
    }

    pub fn group(id: Uuid, name: impl Into<String>) -> Self {
        Self::new("group", id, name)
    }

    pub fn design(id: Uuid, name: impl Into<String>) -> Self {
        Self::new("design", id, name)
    }

    pub fn template(id: Uuid, title: impl Into<String>) -> Self {
        Self::new("template", id, title)
    }

    pub fn notice(id: Uuid, title: impl Into<String>) -> Self {
        Self::new("notice", id, title)
    }

    /// A share link of a note; the name is the note's title.
    pub fn share(id: Uuid, note_title: impl Into<String>) -> Self {
        Self::new("share", id, note_title)
    }
}

/// Writes one entry. Failures are logged and otherwise ignored: the action itself has
/// already happened and must not be reported as failed because of its log entry.
pub async fn record(
    ctx: &AppContext,
    event: Event,
    actor: Option<&User>,
    subject: Option<Subject>,
    details: Value,
) {
    if let Err(e) = write(ctx, event, actor, subject, details).await {
        tracing::error!("audit entry {} not written: {e}", event.code());
    }
}

async fn write(
    ctx: &AppContext,
    event: Event,
    actor: Option<&User>,
    subject: Option<Subject>,
    details: Value,
) -> axiom_db::DbResult<()> {
    let entry = Entry::new(ctx, event, actor, subject, &details)?;
    axiom_db::audit::insert(&ctx.db.pool, entry.row()).await
}

/// An entry that is ready to be written, for changes that write it in their own transaction.
pub(crate) struct Entry {
    event: Event,
    actor: Option<Uuid>,
    subject: Option<Subject>,
    sealed: Vec<u8>,
}

impl Entry {
    pub fn new(
        ctx: &AppContext,
        event: Event,
        actor: Option<&User>,
        subject: Option<Subject>,
        details: &Value,
    ) -> axiom_db::DbResult<Self> {
        tracing::info!(
            target: "axiom::audit",
            event = event.code(),
            actor = actor.map(|u| u.username.as_str()).unwrap_or("-"),
            subject = subject.as_ref().map(|s| s.name.as_str()).unwrap_or("-"),
            "{}",
            event.label()
        );
        let envelope = json!({
            "actor_name": actor.map(|u| u.username.clone()),
            "subject_name": subject.as_ref().map(|s| s.name.clone()),
            "details": details,
        });
        Ok(Self {
            event,
            actor: actor.map(|u| u.id),
            subject,
            sealed: ctx.cipher.enc_json(&envelope)?,
        })
    }

    pub fn row(&self) -> NewEntry<'_> {
        NewEntry {
            event: self.event.code(),
            actor_id: self.actor,
            subject_type: self.subject.as_ref().map(|s| s.kind),
            subject_id: self.subject.as_ref().map(|s| s.id),
            details: &self.sealed,
        }
    }
}

/// Like [`record`], for callers that only know the acting user's id.
pub async fn record_by_id(
    ctx: &AppContext,
    event: Event,
    actor: Option<Uuid>,
    subject: Option<Subject>,
    details: Value,
) {
    let user = match actor {
        Some(id) => UserService::get(ctx, id).await.ok().flatten(),
        None => None,
    };
    record(ctx, event, user.as_ref(), subject, details).await;
}

/// Where the next page begins: after this entry, however many came in at the top meanwhile.
fn cursor_after(row: &AuditRow) -> String {
    URL_SAFE_NO_PAD.encode(format!(
        "after:{}:{}",
        row.created.timestamp_micros(),
        row.id
    ))
}

fn read_cursor(token: &str) -> Option<(DateTime<Utc>, Uuid)> {
    let text = String::from_utf8(URL_SAFE_NO_PAD.decode(token).ok()?).ok()?;
    let (micros, id) = text.strip_prefix("after:")?.split_once(':')?;
    let created = DateTime::from_timestamp_micros(micros.parse().ok()?)?;
    Some((created, id.parse().ok()?))
}

/// Entries, newest first. `filter` is an event code or an area (`project`, `auth`, ...). Pages go
/// forward only; a cursor that is not one of ours starts at the top.
pub async fn list(
    ctx: &AppContext,
    filter: Option<&str>,
    cursor: Option<&str>,
    limit: i64,
) -> Result<Page<Value>, ApiError> {
    let filter = match filter.map(str::trim).filter(|f| !f.is_empty()) {
        None => EventFilter::All,
        Some(f) if Event::from_code(f).is_some() => EventFilter::Code(f),
        Some(f) if Event::is_area(f) => EventFilter::Area(f),
        Some(_) => {
            return Err(ApiError::field("type", "Not a known audit event or area."));
        }
    };
    let after = cursor.and_then(read_cursor);
    let mut rows = axiom_db::audit::list(&ctx.db.pool, filter, after, limit + 1).await?;
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let rows = Page {
        next: rows.last().filter(|_| more).map(cursor_after),
        previous: None,
        items: rows,
    };
    let mut actor_ids: Vec<Uuid> = rows.items.iter().filter_map(|r| r.actor_id).collect();
    actor_ids.sort();
    actor_ids.dedup();
    let actors = UserService::get_many(ctx, &actor_ids).await?;
    Ok(rows.map(|row| {
        let envelope: Value = ctx.cipher.dec_json(&row.details).unwrap_or_else(|e| {
            tracing::warn!("audit entry {} unreadable: {e}", row.id);
            Value::Null
        });
        let actor = row
            .actor_id
            .and_then(|id| actors.iter().find(|u| u.id == id))
            .map(User::short_json);
        let subject = match (&row.subject_type, row.subject_id) {
            (Some(kind), Some(id)) => json!({
                "type": kind,
                "id": id,
                "name": envelope["subject_name"],
            }),
            _ => Value::Null,
        };
        json!({
            "id": row.id,
            "created": row.created,
            "type": row.event,
            "actor": actor,
            "actor_name": envelope["actor_name"],
            "subject": subject,
            "data": envelope.get("details").cloned().unwrap_or(Value::Null),
        })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_unique_dotted_and_grouped() {
        let mut seen = std::collections::HashSet::new();
        let mut areas: Vec<&str> = Vec::new();
        for e in Event::ALL {
            let code = e.code();
            assert!(seen.insert(code), "duplicate code {code}");
            assert!(code.contains('.'), "{code} has no area");
            assert!(
                code.chars()
                    .all(|c| c.is_ascii_lowercase() || c == '.' || c == '_'),
                "{code}"
            );
            assert_eq!(Event::from_code(code), Some(*e));
            // Events of one area are listed together.
            if areas.last() != Some(&e.area()) {
                assert!(!areas.contains(&e.area()), "area {} is split", e.area());
                areas.push(e.area());
            }
        }
        assert!(Event::is_area("project"));
        assert!(!Event::is_area("project.member"));
        assert_eq!(Event::from_code("nothing"), None);
    }
}
