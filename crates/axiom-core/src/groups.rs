//! User groups: named sets of users that can be added to projects as a whole. Group users become
//! project members (with the group's roles added to their own) and lose that access again when
//! they leave the group or the group is removed from the project.
//!
//! Attaching groups to a project is part of the project settings
//! ([`crate::projects::ProjectService::update`]). Here: the groups themselves; every change of
//! a group's members (or its deletion) notifies and audits the users who gained or lost access
//! to each project the group is attached to, and asks open editing sessions of those projects
//! to check their access again.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::access::Caller;
use crate::audit::{self, Event, Subject};
use crate::projects::{Project, ProjectService};
use crate::{ApiError, AppContext};

const MAX_NAME_CHARS: usize = 255;

#[derive(Debug, Default, Deserialize)]
pub struct GroupInput {
    pub name: Option<String>,
    pub description: Option<String>,
    /// User ids (or `{id}` objects).
    pub members: Option<Vec<Value>>,
}

pub struct GroupService;

/// Effective members of each project a group is attached to (before a change).
type Access = HashMap<Uuid, Vec<Uuid>>;

impl GroupService {
    /// Creating, editing and deleting groups: superusers (admin mode) and user managers.
    pub fn can_manage(caller: &Caller) -> bool {
        caller.is_admin() || caller.user.is_user_manager
    }

    fn require_manage(caller: &Caller) -> Result<(), ApiError> {
        if Self::can_manage(caller) {
            Ok(())
        } else {
            Err(ApiError::denied())
        }
    }

    /// Reading groups: everybody but guests (unless they manage users).
    fn require_read(caller: &Caller) -> Result<(), ApiError> {
        if caller.user.is_guest && !Self::can_manage(caller) {
            Err(ApiError::denied())
        } else {
            Ok(())
        }
    }

    async fn to_json(
        ctx: &AppContext,
        rows: Vec<axiom_db::groups::GroupRow>,
    ) -> Result<Vec<Value>, ApiError> {
        let ids: Vec<Uuid> = rows.iter().map(|g| g.id).collect();
        let pairs = axiom_db::groups::members(&ctx.db.pool, &ids).await?;
        let users =
            ProjectService::load_users(ctx, &pairs.iter().map(|(_, u)| *u).collect::<Vec<_>>())
                .await?;
        let mut by_group: HashMap<Uuid, Vec<Value>> = HashMap::new();
        for (g, u) in pairs {
            if let Some(user) = users.get(&u) {
                by_group.entry(g).or_default().push(user.short_json());
            }
        }
        Ok(rows
            .into_iter()
            .map(|g| {
                json!({
                    "id": g.id,
                    "created": g.created,
                    "updated": g.updated,
                    "name": g.name,
                    "description": g.description,
                    "members": by_group.remove(&g.id).unwrap_or_default(),
                })
            })
            .collect())
    }

    pub async fn list(
        ctx: &AppContext,
        caller: &Caller,
        search: Option<&str>,
    ) -> Result<Vec<Value>, ApiError> {
        Self::require_read(caller)?;
        let rows =
            axiom_db::groups::list(&ctx.db.pool, search.filter(|s| !s.trim().is_empty())).await?;
        Self::to_json(ctx, rows).await
    }

    pub async fn get(ctx: &AppContext, caller: &Caller, id: Uuid) -> Result<Value, ApiError> {
        Self::require_read(caller)?;
        Self::load_json(ctx, id).await
    }

    async fn load_json(ctx: &AppContext, id: Uuid) -> Result<Value, ApiError> {
        let row = axiom_db::groups::get(&ctx.db.pool, id)
            .await?
            .ok_or_else(ApiError::not_found)?;
        Ok(Self::to_json(ctx, vec![row]).await?.remove(0))
    }

    fn clean_name(name: &str) -> Result<String, ApiError> {
        let n = name.trim();
        if n.is_empty() {
            return Err(ApiError::field("name", "This field may not be blank."));
        }
        if n.chars().count() > MAX_NAME_CHARS {
            return Err(ApiError::field(
                "name",
                format!("Use at most {MAX_NAME_CHARS} characters."),
            ));
        }
        Ok(n.to_string())
    }

    async fn check_name_free(
        ctx: &AppContext,
        name: &str,
        except: Option<Uuid>,
    ) -> Result<(), ApiError> {
        if axiom_db::groups::name_taken(&ctx.db.pool, name, except).await? {
            return Err(ApiError::field(
                "name",
                "A group with this name already exists.",
            ));
        }
        Ok(())
    }

    async fn parse_users(ctx: &AppContext, input: &[Value]) -> Result<Vec<Uuid>, ApiError> {
        let mut ids = Vec::new();
        for v in input {
            let id = v
                .as_str()
                .or_else(|| v.get("id").and_then(Value::as_str))
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| ApiError::field("members", "Invalid user."))?;
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        let found = ProjectService::load_users(ctx, &ids).await?;
        if found.len() != ids.len() {
            return Err(ApiError::field("members", "Invalid user."));
        }
        Ok(ids)
    }

    pub async fn create(
        ctx: &AppContext,
        caller: &Caller,
        input: GroupInput,
    ) -> Result<Value, ApiError> {
        Self::require_manage(caller)?;
        let name = Self::clean_name(input.name.as_deref().unwrap_or(""))?;
        Self::check_name_free(ctx, &name, None).await?;
        let members = Self::parse_users(ctx, input.members.as_deref().unwrap_or(&[])).await?;
        let row = axiom_db::groups::insert(
            &ctx.db.pool,
            &name,
            input.description.as_deref().unwrap_or("").trim(),
        )
        .await
        .map_err(|e| {
            if e.is_unique_violation() {
                ApiError::field("name", "A group with this name already exists.")
            } else {
                e.into()
            }
        })?;
        axiom_db::groups::set_members(&ctx.db.pool, row.id, &members).await?;
        audit::record(
            ctx,
            Event::GroupCreated,
            Some(&caller.user),
            Some(Subject::group(row.id, &row.name)),
            json!({"name": row.name, "members": members}),
        )
        .await;
        Self::load_json(ctx, row.id).await
    }

    pub async fn update(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
        input: GroupInput,
    ) -> Result<Value, ApiError> {
        Self::require_manage(caller)?;
        let current = axiom_db::groups::get(&ctx.db.pool, id)
            .await?
            .ok_or_else(ApiError::not_found)?;
        let name = match &input.name {
            Some(n) => Self::clean_name(n)?,
            None => current.name.clone(),
        };
        Self::check_name_free(ctx, &name, Some(id)).await?;
        let description = input
            .description
            .as_deref()
            .map(str::trim)
            .unwrap_or(&current.description)
            .to_string();
        let members = match &input.members {
            Some(m) => Some(Self::parse_users(ctx, m).await?),
            None => None,
        };
        let row = axiom_db::groups::update(&ctx.db.pool, id, &name, &description)
            .await
            .map_err(|e| {
                if e.is_unique_violation() {
                    ApiError::field("name", "A group with this name already exists.")
                } else {
                    e.into()
                }
            })?
            .ok_or_else(ApiError::not_found)?;
        if let Some(members) = members {
            let before = Self::access(ctx, id).await?;
            axiom_db::groups::set_members(&ctx.db.pool, id, &members).await?;
            Self::after_change(ctx, caller, before).await?;
        }
        audit::record(
            ctx,
            Event::GroupUpdated,
            Some(&caller.user),
            Some(Subject::group(row.id, &row.name)),
            json!({"name": row.name, "members": input.members.is_some()}),
        )
        .await;
        Self::load_json(ctx, id).await
    }

    pub async fn delete(ctx: &AppContext, caller: &Caller, id: Uuid) -> Result<(), ApiError> {
        Self::require_manage(caller)?;
        let row = axiom_db::groups::get(&ctx.db.pool, id)
            .await?
            .ok_or_else(ApiError::not_found)?;
        let before = Self::access(ctx, id).await?;
        if !axiom_db::groups::delete(&ctx.db.pool, id).await? {
            return Err(ApiError::not_found());
        }
        Self::after_change(ctx, caller, before).await?;
        audit::record(
            ctx,
            Event::GroupDeleted,
            Some(&caller.user),
            Some(Subject::group(row.id, &row.name)),
            json!({"name": row.name}),
        )
        .await;
        Ok(())
    }

    /// Effective members of the projects the group is attached to.
    async fn access(ctx: &AppContext, group_id: Uuid) -> Result<Access, ApiError> {
        let mut out = Access::new();
        for pid in axiom_db::groups::projects(&ctx.db.pool, group_id).await? {
            out.insert(pid, ProjectService::member_ids(ctx, pid).await?);
        }
        Ok(out)
    }

    /// Compares project access with `before`: notifications and audit entries for users who
    /// gained or lost access, and an access re-check for open editing sessions.
    async fn after_change(
        ctx: &AppContext,
        caller: &Caller,
        before: Access,
    ) -> Result<(), ApiError> {
        for (pid, old) in before {
            let Some(row) = axiom_db::projects::find_by_id(&ctx.db.pool, pid).await? else {
                continue;
            };
            let project = Project::from_row(row, &ctx.cipher)?;
            let new = ProjectService::member_ids(ctx, pid).await?;
            let added: Vec<Uuid> = new.iter().filter(|u| !old.contains(u)).copied().collect();
            let removed: Vec<Uuid> = old.iter().filter(|u| !new.contains(u)).copied().collect();
            if added.is_empty() && removed.is_empty() {
                continue;
            }
            ProjectService::after_membership_change(ctx, caller, &project, &added, &removed)
                .await?;
            if !removed.is_empty() {
                let mut batch = crate::collab::begin(ctx, pid).await?;
                batch.recheck();
                batch.commit(ctx).await?;
            }
        }
        Ok(())
    }
}
