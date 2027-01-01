//! Notices written by administrators (`/api/v1/utils/notifications/custom/`), delivered as
//! notifications of the type `custom` to every active user matching `user_conditions`.
//!
//! Conditions are role flags (`{"is_superuser": false}`, `{"is_designer": true}`; all must
//! hold; `{}` is everyone). `visible_for_days` limits how long the notifications show. Changing
//! a notice changes the notifications already delivered; deleting it removes them. Users who
//! join later do not receive earlier notices.

use chrono::{Duration, Utc};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use axiom_db::notifications::{NewNotification, NoticeRow};

use crate::access::Caller;
use crate::audit::{self, Event, Subject};
use crate::users::User;
use crate::{ApiError, AppContext};

/// Role flags a notice can target.
pub const CONDITIONS: &[&str] = &[
    "is_superuser",
    "is_project_admin",
    "is_user_manager",
    "is_designer",
    "is_template_editor",
    "is_guest",
    "is_system_user",
    "is_global_archiver",
    "is_mfa_enabled",
];

fn flag(u: &User, name: &str) -> bool {
    match name {
        "is_superuser" => u.is_superuser,
        "is_project_admin" => u.is_project_admin,
        "is_user_manager" => u.is_user_manager,
        "is_designer" => u.is_designer,
        "is_template_editor" => u.is_template_editor,
        "is_guest" => u.is_guest,
        "is_system_user" => u.is_system_user,
        "is_global_archiver" => u.is_global_archiver,
        "is_mfa_enabled" => u.is_mfa_enabled,
        _ => false,
    }
}

/// True when the user matches every condition.
pub fn matches(u: &User, conditions: &Map<String, Value>) -> bool {
    conditions
        .iter()
        .all(|(k, v)| v.as_bool().is_some_and(|b| flag(u, k) == b))
}

struct NoticeInput {
    title: String,
    text: String,
    link_url: Option<String>,
    visible_for_days: Option<i64>,
    conditions: Map<String, Value>,
}

fn parse(input: &Map<String, Value>, base: Option<NoticeInput>) -> Result<NoticeInput, ApiError> {
    let mut n = base.unwrap_or(NoticeInput {
        title: String::new(),
        text: String::new(),
        link_url: None,
        visible_for_days: None,
        conditions: Map::new(),
    });
    match input.get("title") {
        Some(Value::String(s)) if !s.trim().is_empty() && s.chars().count() <= 255 => {
            n.title = s.trim().to_string()
        }
        Some(Value::String(s)) if !s.trim().is_empty() => {
            return Err(ApiError::field("title", "At most 255 characters."));
        }
        None if !n.title.is_empty() => {}
        _ => return Err(ApiError::field("title", "This field is required.")),
    }
    match input.get("text") {
        None => {}
        Some(Value::Null) => n.text = String::new(),
        Some(Value::String(s)) => n.text = s.clone(),
        Some(_) => return Err(ApiError::field("text", "Not a valid string.")),
    }
    match input.get("link_url") {
        None => {}
        Some(Value::Null) => n.link_url = None,
        Some(Value::String(s)) if s.is_empty() => n.link_url = None,
        Some(Value::String(s))
            if s.starts_with('/') || s.starts_with("https://") || s.starts_with("http://") =>
        {
            n.link_url = Some(s.clone())
        }
        Some(_) => {
            return Err(ApiError::field(
                "link_url",
                "Enter a path or an http(s) URL.",
            ));
        }
    }
    match input.get("visible_for_days") {
        None => {}
        Some(Value::Null) => n.visible_for_days = None,
        Some(v) => match v.as_i64() {
            Some(d) if (1..=3650).contains(&d) => n.visible_for_days = Some(d),
            _ => {
                return Err(ApiError::field(
                    "visible_for_days",
                    "Enter a number of days between 1 and 3650.",
                ));
            }
        },
    }
    match input.get("user_conditions") {
        None => {}
        Some(Value::Null) => n.conditions = Map::new(),
        Some(Value::Object(m)) => {
            for (k, v) in m {
                if !CONDITIONS.contains(&k.as_str()) || !v.is_boolean() {
                    return Err(ApiError::field(
                        "user_conditions",
                        format!("Unknown condition {k} (use role flags with true or false)."),
                    ));
                }
            }
            n.conditions = m.clone();
        }
        Some(_) => return Err(ApiError::field("user_conditions", "Expected an object.")),
    }
    Ok(n)
}

fn open(ctx: &AppContext, row: &NoticeRow) -> Result<NoticeInput, ApiError> {
    let content: Value = ctx.cipher.dec_json(&row.content)?;
    let s = |k: &str| content.get(k).and_then(Value::as_str).map(str::to_string);
    Ok(NoticeInput {
        title: s("title").unwrap_or_default(),
        text: s("text").unwrap_or_default(),
        link_url: s("link_url"),
        visible_for_days: row.audience.get("visible_for_days").and_then(Value::as_i64),
        conditions: row
            .audience
            .get("user_conditions")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
    })
}

fn json_of(ctx: &AppContext, row: &NoticeRow) -> Result<Value, ApiError> {
    let n = open(ctx, row)?;
    Ok(json!({
        "id": row.id,
        "created": row.created,
        "updated": row.updated,
        "title": n.title,
        "text": n.text,
        "link_url": n.link_url,
        "visible_for_days": n.visible_for_days,
        "visible_until": row.visible_until,
        "user_conditions": n.conditions,
        "author": row.author_id,
    }))
}

fn sealed(ctx: &AppContext, n: &NoticeInput) -> Result<Vec<u8>, ApiError> {
    Ok(ctx.cipher.enc_json(&json!({
        "title": n.title,
        "text": n.text,
        "link_url": n.link_url,
    }))?)
}

fn require_admin(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_admin() {
        Ok(())
    } else {
        Err(ApiError::denied())
    }
}

async fn active_users(ctx: &AppContext) -> Result<Vec<User>, ApiError> {
    let active = axiom_db::users::Filter {
        is_active: Some(true),
        ..Default::default()
    };
    let rows = axiom_db::users::list(&ctx.db.pool, &active, 0, 1_000_000).await?;
    Ok(rows.into_iter().map(User::from).collect())
}

/// Delivers a notice to every matching active user who does not have it yet.
async fn deliver(ctx: &AppContext, row: &NoticeRow, n: &NoticeInput) -> Result<(), ApiError> {
    let have: std::collections::HashSet<Uuid> =
        axiom_db::notifications::notice_recipients(&ctx.db.pool, row.id)
            .await?
            .into_iter()
            .collect();
    let mut users = active_users(ctx).await?;
    users.retain(|u| !have.contains(&u.id) && matches(u, &n.conditions));
    let users: Vec<Uuid> = users.iter().map(|u| u.id).collect();
    let new = NewNotification {
        kind: "custom",
        project_id: None,
        notice_id: Some(row.id),
        visible_until: row.visible_until,
        content: &row.content,
    };
    axiom_db::notifications::insert(&ctx.db.pool, &users, &new).await?;
    Ok(())
}

async fn record(ctx: &AppContext, caller: &Caller, event: Event, id: Uuid, title: &str) {
    let about = Some(Subject::notice(id, title));
    audit::record(ctx, event, Some(&caller.user), about, json!({})).await;
}

fn audience(n: &NoticeInput) -> Value {
    json!({"user_conditions": n.conditions, "visible_for_days": n.visible_for_days})
}

pub async fn list(ctx: &AppContext, caller: &Caller) -> Result<Vec<Value>, ApiError> {
    require_admin(caller)?;
    axiom_db::notifications::list_notices(&ctx.db.pool)
        .await?
        .iter()
        .map(|r| json_of(ctx, r))
        .collect()
}

pub async fn get(ctx: &AppContext, caller: &Caller, id: Uuid) -> Result<Value, ApiError> {
    require_admin(caller)?;
    let row = axiom_db::notifications::get_notice(&ctx.db.pool, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    json_of(ctx, &row)
}

pub async fn create(
    ctx: &AppContext,
    caller: &Caller,
    input: &Map<String, Value>,
) -> Result<Value, ApiError> {
    require_admin(caller)?;
    let n = parse(input, None)?;
    let until = n.visible_for_days.map(|d| Utc::now() + Duration::days(d));
    let row = axiom_db::notifications::insert_notice(
        &ctx.db.pool,
        Uuid::new_v4(),
        Some(caller.id()),
        &audience(&n),
        until,
        &sealed(ctx, &n)?,
    )
    .await?;
    deliver(ctx, &row, &n).await?;
    record(ctx, caller, Event::NoticeCreated, row.id, &n.title).await;
    json_of(ctx, &row)
}

pub async fn update(
    ctx: &AppContext,
    caller: &Caller,
    id: Uuid,
    input: &Map<String, Value>,
) -> Result<Value, ApiError> {
    require_admin(caller)?;
    let row = axiom_db::notifications::get_notice(&ctx.db.pool, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let old = open(ctx, &row)?;
    let days_changed = input.contains_key("visible_for_days");
    let n = parse(input, Some(old))?;
    let until = if days_changed {
        n.visible_for_days.map(|d| row.created + Duration::days(d))
    } else {
        row.visible_until
    };
    let content = sealed(ctx, &n)?;
    let row =
        axiom_db::notifications::update_notice(&ctx.db.pool, id, &audience(&n), until, &content)
            .await?
            .ok_or_else(ApiError::not_found)?;
    axiom_db::notifications::update_notice_notifications(&ctx.db.pool, id, until, &content).await?;
    deliver(ctx, &row, &n).await?;
    record(ctx, caller, Event::NoticeUpdated, id, &n.title).await;
    json_of(ctx, &row)
}

pub async fn delete(ctx: &AppContext, caller: &Caller, id: Uuid) -> Result<(), ApiError> {
    require_admin(caller)?;
    let row = axiom_db::notifications::get_notice(&ctx.db.pool, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    axiom_db::notifications::delete_notice(&ctx.db.pool, id).await?;
    let title = open(ctx, &row).map(|n| n.title).unwrap_or_default();
    record(ctx, caller, Event::NoticeDeleted, id, &title).await;
    Ok(())
}
