//! Projects: visibility, members and groups, settings, finishing (read-only), copy, delete and
//! the project's own design (customising it, changing to another design).
//!
//! Visibility: direct members, members of attached groups, project admins, and superusers in
//! admin mode. Others get 404. Content (sections, findings, files, the design) cannot change
//! while the project is finished (`readonly`); name, tags and members can.

use std::collections::HashMap;

use axiom_db::projects::{ProjectFilter, ProjectRow, ProjectWrite};
use axiom_db::sqlx::PgExecutor;
use axiom_fields::DesignFields;
use chrono::Utc;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::access::Caller;
use crate::audit::{self, Event, Subject};
use crate::collab::{self, Change};
use crate::designs::{Design, DesignService};
use crate::domain::{Links, bool_field, language_field, name_field, str_field, tags_field};
use crate::files::{self, Owner};
use crate::history::{self, HistoryEvent, HistoryKind, HistoryObject};
use crate::notifications::{self, Message};
use crate::pagination::{Page, PageRequest};
use crate::reporting::ReportingService;
use crate::users::{GuestRule, User, UserService};
use crate::{ApiError, AppContext, events};

/// A project with its sealed columns opened.
#[derive(Clone, Debug)]
pub struct Project {
    pub row: ProjectRow,
    pub name: String,
    /// Kept data: values of removed report fields (`report_extra`), replaced incompatible
    /// values (`replaced_values`), `imported_members`.
    pub extra: Map<String, Value>,
}

impl Project {
    pub fn from_row(row: ProjectRow, cipher: &axiom_db::Cipher) -> Result<Self, ApiError> {
        let name = cipher.dec_str(&row.name)?;
        let extra = match &row.extra {
            Some(b) => match cipher.dec_json::<Value>(b)? {
                Value::Object(m) => m,
                _ => Map::new(),
            },
            None => Map::new(),
        };
        Ok(Project { row, name, extra })
    }

    pub fn id(&self) -> Uuid {
        self.row.id
    }

    /// Link to the project in the web interface.
    pub fn link(&self, path: &str) -> String {
        format!("/projects/{}/{}", self.row.id, path)
    }
}

/// An effective member: direct and/or through groups.
#[derive(Clone, Debug)]
pub struct Member {
    pub user: User,
    pub roles: Vec<String>,
    pub direct: bool,
    pub direct_roles: Vec<String>,
    pub via_groups: Vec<Uuid>,
}

impl Member {
    pub fn json(&self) -> Value {
        let mut v = self.user.short_json();
        let m = v.as_object_mut().expect("object");
        m.insert("roles".into(), json!(self.roles));
        m.insert("direct".into(), json!(self.direct));
        m.insert("direct_roles".into(), json!(self.direct_roles));
        m.insert("via_groups".into(), json!(self.via_groups));
        v
    }
}

/// List filters from the query string.
#[derive(Clone, Debug, Default)]
pub struct ProjectListQuery {
    pub search: Option<String>,
    pub tags: Vec<String>,
    pub readonly: Option<bool>,
    pub ordering: Option<String>,
}

/// The stored columns of a project, owned, for rewriting it.
struct ProjectState {
    name: String,
    design_id: Uuid,
    language: String,
    tags: Vec<String>,
    readonly: bool,
    finished: Option<chrono::DateTime<Utc>>,
    override_finding_order: bool,
    copy_of_id: Option<Uuid>,
    extra: Map<String, Value>,
    source: String,
}

impl ProjectState {
    fn of(p: &Project) -> Self {
        ProjectState {
            name: p.name.clone(),
            design_id: p.row.design_id,
            language: p.row.language.clone(),
            tags: p.row.tags.clone(),
            readonly: p.row.readonly,
            finished: p.row.finished,
            override_finding_order: p.row.override_finding_order,
            copy_of_id: p.row.copy_of_id,
            extra: p.extra.clone(),
            source: p.row.source.clone(),
        }
    }

    fn sealed(&self, ctx: &AppContext) -> Result<(Vec<u8>, Option<Vec<u8>>), ApiError> {
        let name = ctx.cipher.enc_str(&self.name)?;
        let extra = if self.extra.is_empty() {
            None
        } else {
            Some(ctx.cipher.enc_json(&Value::Object(self.extra.clone()))?)
        };
        Ok((name, extra))
    }
}

fn write<'a>(s: &'a ProjectState, name: &'a [u8], extra: Option<&'a [u8]>) -> ProjectWrite<'a> {
    ProjectWrite {
        name,
        design_id: s.design_id,
        language: &s.language,
        tags: &s.tags,
        readonly: s.readonly,
        finished: s.finished,
        override_finding_order: s.override_finding_order,
        copy_of_id: s.copy_of_id,
        extra,
        source: &s.source,
    }
}

/// Members from the request: `[{id, roles}]` (plain ids accepted too), unique by id.
fn members_input(v: &Value) -> Result<Vec<(Uuid, Vec<String>)>, ApiError> {
    let Value::Array(a) = v else {
        return Err(ApiError::field("members", "Expected a list of members."));
    };
    let mut out: Vec<(Uuid, Vec<String>)> = Vec::new();
    for item in a {
        let (id, roles) = match item {
            Value::String(s) => (s.as_str(), None),
            Value::Object(m) => (
                m.get("id").and_then(Value::as_str).unwrap_or(""),
                m.get("roles"),
            ),
            _ => ("", None),
        };
        let id = Uuid::parse_str(id).map_err(|_| ApiError::field("members", "Invalid user."))?;
        let roles: Vec<String> = match roles {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(r)) => {
                let mut out: Vec<String> = Vec::new();
                for x in r {
                    let Some(s) = x.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                        return Err(ApiError::field("members", "Roles must be text."));
                    };
                    if !out.iter().any(|o| o == s) {
                        out.push(s.to_string());
                    }
                }
                out
            }
            Some(_) => return Err(ApiError::field("members", "Roles must be a list.")),
        };
        if !out.iter().any(|(u, _)| *u == id) {
            out.push((id, roles));
        }
    }
    Ok(out)
}

/// Roles preselected for new members.
fn default_roles() -> Vec<String> {
    crate::public_settings::project_member_roles()
        .iter()
        .filter(|r| r.get("default").and_then(Value::as_bool) == Some(true))
        .filter_map(|r| r.get("role").and_then(Value::as_str).map(str::to_string))
        .collect()
}

pub struct ProjectService;

impl ProjectService {
    /// Users by id (unknown ids are left out).
    pub async fn load_users(
        ctx: &AppContext,
        ids: &[Uuid],
    ) -> Result<HashMap<Uuid, User>, ApiError> {
        let mut ids = ids.to_vec();
        ids.sort();
        ids.dedup();
        Ok(UserService::get_many(ctx, &ids)
            .await?
            .into_iter()
            .map(|u| (u.id, u))
            .collect())
    }

    pub async fn load(ctx: &AppContext, id: Uuid) -> Result<Project, ApiError> {
        let row = axiom_db::projects::find_by_id(&ctx.db.pool, id)
            .await?
            .ok_or_else(ApiError::not_found)?;
        Project::from_row(row, &ctx.cipher)
    }

    pub async fn can_view(
        ctx: &AppContext,
        caller: &Caller,
        p: &Project,
    ) -> Result<bool, ApiError> {
        Ok(caller.is_project_admin()
            || axiom_db::projects::is_member(&ctx.db.pool, p.id(), caller.id()).await?)
    }

    /// A project the caller can see (404 otherwise).
    pub async fn get_visible(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
    ) -> Result<Project, ApiError> {
        let p = Self::load(ctx, id).await?;
        if !Self::can_view(ctx, caller, &p).await? {
            return Err(ApiError::not_found());
        }
        Ok(p)
    }

    /// Content may change: not finished, and guests are allowed to edit.
    pub fn require_content_write(
        ctx: &AppContext,
        caller: &Caller,
        p: &Project,
    ) -> Result<(), ApiError> {
        caller.require_guest_rule(ctx, GuestRule::EditProjects)?;
        Self::require_open(p)
    }

    /// A visible project whose content the caller may change.
    pub async fn get_writable(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
    ) -> Result<Project, ApiError> {
        let p = Self::get_visible(ctx, caller, id).await?;
        Self::require_content_write(ctx, caller, &p)?;
        Ok(p)
    }

    /// Starts a change of the content: takes the project's lock and looks whether the project is
    /// still open. It can have been finished or got another design while we waited.
    pub async fn begin_change(
        ctx: &AppContext,
        id: Uuid,
    ) -> Result<(Project, collab::Batch), ApiError> {
        let batch = collab::begin(ctx, id).await?;
        let p = Self::load(ctx, id).await?;
        Self::require_open(&p)?;
        Ok((p, batch))
    }

    fn require_open(p: &Project) -> Result<(), ApiError> {
        if p.row.readonly {
            return Err(ApiError::permission_denied_code(
                "The project is finished (read-only). Reopen it to change its content.",
                "project_readonly",
            ));
        }
        Ok(())
    }

    /// Effective members of each project (direct members first, by username).
    pub async fn members(
        ctx: &AppContext,
        project_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Vec<Member>>, ApiError> {
        let direct = axiom_db::projects::members(&ctx.db.pool, project_ids).await?;
        let groups = axiom_db::projects::groups(&ctx.db.pool, project_ids).await?;
        let via = axiom_db::projects::group_members(&ctx.db.pool, project_ids).await?;
        let mut ids: Vec<Uuid> = direct.iter().map(|m| m.user_id).collect();
        ids.extend(via.iter().map(|(_, _, u)| *u));
        let users = Self::load_users(ctx, &ids).await?;
        let mut out: HashMap<Uuid, Vec<Member>> = HashMap::new();
        for m in direct {
            let Some(user) = users.get(&m.user_id) else {
                continue;
            };
            out.entry(m.project_id).or_default().push(Member {
                user: user.clone(),
                roles: m.roles.clone(),
                direct: true,
                direct_roles: m.roles,
                via_groups: Vec::new(),
            });
        }
        for (pid, gid, uid) in via {
            let Some(user) = users.get(&uid) else {
                continue;
            };
            let group_roles: Vec<String> = groups
                .iter()
                .find(|g| g.project_id == pid && g.group_id == gid)
                .map(|g| g.roles.clone())
                .unwrap_or_default();
            let list = out.entry(pid).or_default();
            let member = match list.iter_mut().position(|m| m.user.id == uid) {
                Some(i) => &mut list[i],
                None => {
                    list.push(Member {
                        user: user.clone(),
                        roles: Vec::new(),
                        direct: false,
                        direct_roles: Vec::new(),
                        via_groups: Vec::new(),
                    });
                    list.last_mut().expect("just pushed")
                }
            };
            if !member.via_groups.contains(&gid) {
                member.via_groups.push(gid);
            }
            for r in group_roles {
                if !member.roles.contains(&r) {
                    member.roles.push(r);
                }
            }
        }
        Ok(out)
    }

    /// Ids of every effective member of a project.
    pub async fn member_ids(ctx: &AppContext, project_id: Uuid) -> Result<Vec<Uuid>, ApiError> {
        Ok(Self::members(ctx, &[project_id])
            .await?
            .remove(&project_id)
            .unwrap_or_default()
            .into_iter()
            .map(|m| m.user.id)
            .collect())
    }

    async fn groups_json(
        ctx: &AppContext,
        project_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Vec<Value>>, ApiError> {
        let mut out: HashMap<Uuid, Vec<Value>> = HashMap::new();
        for g in axiom_db::projects::groups(&ctx.db.pool, project_ids).await? {
            out.entry(g.project_id)
                .or_default()
                .push(json!({"id": g.group_id, "name": g.name, "roles": g.roles}));
        }
        Ok(out)
    }

    fn base_json(
        ctx: &AppContext,
        p: &Project,
        members: &[Member],
        groups: Vec<Value>,
        links: &Links,
    ) -> Value {
        json!({
            "id": p.row.id,
            "created": p.row.created,
            "updated": p.row.updated,
            "name": p.name,
            "project_type": p.row.design_id,
            "language": p.row.language,
            "tags": p.row.tags,
            "readonly": p.row.readonly,
            "source": p.row.source,
            "copy_of": p.row.copy_of_id,
            "override_finding_order": p.row.override_finding_order,
            "members": members.iter().map(Member::json).collect::<Vec<_>>(),
            "imported_members": p.extra.get("imported_members").cloned().unwrap_or_else(|| json!([])),
            "delete_date": crate::archiving::project_delete_date(ctx, p),
            "details": links.url(&format!("/api/v1/pentestprojects/{}/", p.row.id)),
            "groups": groups,
        })
    }

    /// List entry: links to findings, sections, notes and images.
    pub async fn short_json_many(
        ctx: &AppContext,
        projects: &[Project],
        links: &Links,
    ) -> Result<Vec<Value>, ApiError> {
        let ids: Vec<Uuid> = projects.iter().map(Project::id).collect();
        let mut members = Self::members(ctx, &ids).await?;
        let mut groups = Self::groups_json(ctx, &ids).await?;
        Ok(projects
            .iter()
            .map(|p| {
                let mut v = Self::base_json(
                    ctx,
                    p,
                    &members.remove(&p.id()).unwrap_or_default(),
                    groups.remove(&p.id()).unwrap_or_default(),
                    links,
                );
                let m = v.as_object_mut().expect("object");
                for part in ["findings", "sections", "notes", "images"] {
                    m.insert(
                        part.into(),
                        json!(links.url(&format!("/api/v1/pentestprojects/{}/{part}/", p.row.id))),
                    );
                }
                v
            })
            .collect())
    }

    /// Full representation with sections and findings.
    pub async fn json(ctx: &AppContext, p: &Project, links: &Links) -> Result<Value, ApiError> {
        let ids = [p.id()];
        let members = Self::members(ctx, &ids)
            .await?
            .remove(&p.id())
            .unwrap_or_default();
        let groups = Self::groups_json(ctx, &ids)
            .await?
            .remove(&p.id())
            .unwrap_or_default();
        let mut v = Self::base_json(ctx, p, &members, groups, links);
        let design = DesignService::load(ctx, p.row.design_id).await?;
        let content = ReportingService::content(ctx, p, &design).await?;
        let m = v.as_object_mut().expect("object");
        m.insert("findings".into(), Value::Array(content.findings));
        m.insert("sections".into(), Value::Array(content.sections));
        m.insert(
            "notes".into(),
            json!(links.url(&format!("/api/v1/pentestprojects/{}/notes/", p.row.id))),
        );
        m.insert(
            "images".into(),
            json!(links.url(&format!("/api/v1/pentestprojects/{}/images/", p.row.id))),
        );
        Ok(v)
    }

    pub async fn list(
        ctx: &AppContext,
        caller: &Caller,
        q: &ProjectListQuery,
        page: PageRequest,
        links: &Links,
    ) -> Result<Page<Value>, ApiError> {
        let rows = axiom_db::projects::list(
            &ctx.db.pool,
            &ProjectFilter {
                viewer: caller.id(),
                all: caller.is_project_admin(),
                readonly: q.readonly,
                tags: q.tags.clone(),
            },
        )
        .await?;
        let mut projects = Vec::with_capacity(rows.len());
        for row in rows {
            projects.push(Project::from_row(row, &ctx.cipher)?);
        }
        if let Some(needle) = q.search.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            // Name and tags directly; content through the blind index (refreshed first for
            // the visible projects that changed since they were last indexed).
            let ids: Vec<Uuid> = projects.iter().map(Project::id).collect();
            crate::search::refresh_projects(ctx, Some(&ids)).await?;
            let by_content = crate::search::matching_projects(ctx, &ids, needle)
                .await?
                .unwrap_or_default();
            let needle = needle.to_lowercase();
            projects.retain(|p| {
                by_content.contains(&p.id())
                    || p.name.to_lowercase().contains(&needle)
                    || p.row
                        .tags
                        .iter()
                        .any(|t| t.to_lowercase().contains(&needle))
            });
        }
        match q.ordering.as_deref().unwrap_or("") {
            "name" => projects.sort_by_key(|p| p.name.to_lowercase()),
            "-name" => projects.sort_by_key(|p| std::cmp::Reverse(p.name.to_lowercase())),
            "created" => projects.sort_by_key(|p| p.row.created),
            "updated" => projects.sort_by_key(|p| p.row.updated),
            "-updated" => projects.sort_by_key(|p| std::cmp::Reverse(p.row.updated)),
            _ => {}
        }
        let page = page.slice(projects);
        let items = Self::short_json_many(ctx, &page.items, links).await?;
        Ok(Page {
            items,
            next: page.next,
            previous: page.previous,
        })
    }

    pub async fn tags(ctx: &AppContext, caller: &Caller) -> Result<Vec<String>, ApiError> {
        Ok(axiom_db::projects::tags(&ctx.db.pool, caller.id(), caller.is_project_admin()).await?)
    }

    async fn record(ctx: &AppContext, caller: &Caller, p: &Project, kind: HistoryKind) {
        history::record(
            ctx,
            HistoryEvent {
                kind,
                object: HistoryObject::Project,
                object_id: p.id().to_string(),
                project_id: Some(p.id()),
                user_id: Some(caller.id()),
                snapshot: json!({"name": p.name, "tags": p.row.tags, "language": p.row.language,
                                  "project_type": p.row.design_id, "readonly": p.row.readonly}),
            },
        )
        .await;
    }

    /// Validates member user ids.
    async fn check_users(
        ctx: &AppContext,
        members: &[(Uuid, Vec<String>)],
    ) -> Result<(), ApiError> {
        let ids: Vec<Uuid> = members.iter().map(|(u, _)| *u).collect();
        let found = Self::load_users(ctx, &ids).await?;
        if found.len() != ids.len() {
            return Err(ApiError::field("members", "Invalid user."));
        }
        Ok(())
    }

    async fn groups_input(
        ctx: &AppContext,
        v: &Value,
    ) -> Result<Vec<(Uuid, Vec<String>)>, ApiError> {
        let list = members_input(v).map_err(|_| ApiError::field("groups", "Invalid group."))?;
        let ids: Vec<Uuid> = list.iter().map(|(g, _)| *g).collect();
        let existing = axiom_db::projects::existing_groups(&ctx.db.pool, &ids).await?;
        if existing.len() != ids.len() {
            return Err(ApiError::field("groups", "Invalid group."));
        }
        Ok(list)
    }

    /// Writes direct members, then notifies and audits the change.
    async fn apply_members(
        ctx: &AppContext,
        caller: &Caller,
        p: &Project,
        members: &[(Uuid, Vec<String>)],
    ) -> Result<(), ApiError> {
        let (added, removed) =
            axiom_db::projects::set_members(&ctx.db.pool, p.id(), members).await?;
        Self::after_membership_change(ctx, caller, p, &added, &removed).await
    }

    /// Notifications and audit entries for added and removed members.
    pub async fn after_membership_change(
        ctx: &AppContext,
        caller: &Caller,
        p: &Project,
        added: &[Uuid],
        removed: &[Uuid],
    ) -> Result<(), ApiError> {
        if added.is_empty() && removed.is_empty() {
            return Ok(());
        }
        let users = Self::load_users(ctx, &[added, removed].concat()).await?;
        let related = Subject::project(p.id(), &p.name);
        for (list, kind) in [
            (added, Event::ProjectMemberAdded),
            (removed, Event::ProjectMemberRemoved),
        ] {
            for uid in list {
                let username = users
                    .get(uid)
                    .map(|u| u.username.clone())
                    .unwrap_or_default();
                audit::record(
                    ctx,
                    kind,
                    Some(&caller.user),
                    Some(related.clone()),
                    json!({"member": {"id": uid, "username": username},
                           "project": {"id": p.id(), "name": p.name}}),
                )
                .await;
            }
        }
        let notify: Vec<Uuid> = added
            .iter()
            .copied()
            .filter(|u| *u != caller.id())
            .collect();
        if !notify.is_empty() {
            notifications::notify(
                ctx,
                &notify,
                "member",
                Some(p.id()),
                None,
                &Message {
                    title: format!("You were added to {}", p.name),
                    text: format!("{} added you to the project.", caller.user.name()),
                    link_url: Some(p.link("")),
                },
            )
            .await;
        }
        Ok(())
    }

    /// New project from a design: the project gets its own copy of the design, sections from
    /// the design's report sections, and the creator as member unless listed otherwise.
    pub async fn create(
        ctx: &AppContext,
        caller: &Caller,
        input: &Map<String, Value>,
    ) -> Result<Project, ApiError> {
        caller.require_guest_rule(ctx, GuestRule::CreateProjects)?;
        let name = name_field(input, "name", true)?.unwrap_or_default();
        let design_id = match input.get("project_type") {
            Some(Value::String(s)) => Uuid::parse_str(s)
                .map_err(|_| ApiError::field("project_type", "Invalid design."))?,
            _ => return Err(ApiError::field("project_type", "This field is required.")),
        };
        let design = match DesignService::load(ctx, design_id).await {
            Ok(d) if DesignService::can_read(ctx, caller, &d).await? => d,
            Ok(_) => return Err(ApiError::field("project_type", "Invalid design.")),
            Err(e) if e.status == 404 => {
                return Err(ApiError::field("project_type", "Invalid design."));
            }
            Err(e) => return Err(e),
        };
        let mut members = match input.get("members") {
            Some(v) if !v.is_null() => members_input(v)?,
            _ => Vec::new(),
        };
        // The creator becomes a member, unless a project admin set up the members for others.
        let listed = members.iter().any(|(u, _)| *u == caller.id());
        if !listed && (members.is_empty() || !caller.is_project_admin()) {
            members.insert(0, (caller.id(), default_roles()));
        }
        Self::check_users(ctx, &members).await?;
        let groups = match input.get("groups") {
            Some(v) if !v.is_null() => Some(Self::groups_input(ctx, v).await?),
            _ => None,
        };
        let state = ProjectState {
            name,
            design_id: Uuid::nil(),
            language: language_field(input, "language")?
                .unwrap_or_else(|| design.row.language.clone()),
            tags: tags_field(input, "tags")?.unwrap_or_default(),
            readonly: false,
            finished: None,
            override_finding_order: bool_field(input, "override_finding_order")?.unwrap_or(false),
            copy_of_id: None,
            extra: Map::new(),
            source: "created".into(),
        };
        let p = Self::insert_with_design(ctx, state, &design, "snapshot").await?;
        let filled = async {
            ReportingService::init_sections(ctx, &p, &design.fields()).await?;
            crate::notes::NoteService::create_default_notes(ctx, caller, &p, &design).await?;
            axiom_db::designs::increment_usage(&ctx.db.pool, design.id()).await?;
            if let Some(g) = groups {
                axiom_db::projects::set_groups(&ctx.db.pool, p.id(), &g).await?;
            }
            Self::apply_members(ctx, caller, &p, &members).await
        };
        let filled = filled.await;
        Self::or_remove(ctx, &p, filled).await?;
        Self::record(ctx, caller, &p, HistoryKind::Created).await;
        events::emit(
            ctx,
            "project.created",
            Some(p.id()),
            None,
            Some(caller.id()),
            json!({}),
        );
        audit::record(
            ctx,
            Event::ProjectCreated,
            Some(&caller.user),
            Some(Subject::project(p.id(), &p.name)),
            json!({"design": {"id": design.id(), "name": design.row.name}}),
        )
        .await;
        Ok(p)
    }

    /// Inserts the project and its copy of `design` in one transaction; copies the assets.
    async fn insert_with_design(
        ctx: &AppContext,
        mut state: ProjectState,
        design: &Design,
        source: &str,
    ) -> Result<Project, ApiError> {
        let id = Uuid::new_v4();
        let mut tx = ctx.db.pool.begin().await.map_err(axiom_db::DbError::from)?;
        let copy = DesignService::copy_for_project(ctx, &mut *tx, design, id, source).await?;
        state.design_id = copy.id();
        let (name, extra) = state.sealed(ctx)?;
        let row = axiom_db::projects::insert(&mut *tx, id, &write(&state, &name, extra.as_deref()))
            .await?;
        tx.commit().await.map_err(axiom_db::DbError::from)?;
        let p = Project::from_row(row, &ctx.cipher)?;
        let copied = DesignService::copy_assets(ctx, design.id(), copy.id()).await;
        Self::or_remove(ctx, &p, copied).await?;
        Ok(p)
    }

    /// Removes a new project that did not get everything that belongs to it.
    async fn or_remove(
        ctx: &AppContext,
        p: &Project,
        done: Result<(), ApiError>,
    ) -> Result<(), ApiError> {
        if done.is_err()
            && let Err(e) = Self::remove(ctx, p).await
        {
            tracing::warn!("incomplete project {} stays: {}", p.id(), e.message());
        }
        done
    }

    async fn save(
        ctx: &AppContext,
        exec: impl PgExecutor<'_>,
        id: Uuid,
        state: &ProjectState,
    ) -> Result<Project, ApiError> {
        let (name, extra) = state.sealed(ctx)?;
        let row = axiom_db::projects::update(exec, id, &write(state, &name, extra.as_deref()))
            .await?
            .ok_or_else(ApiError::not_found)?;
        Project::from_row(row, &ctx.cipher)
    }

    /// Settings: name, tags, language, manual finding order, members, groups, design.
    pub async fn update(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
        input: &Map<String, Value>,
    ) -> Result<Project, ApiError> {
        Self::get_visible(ctx, caller, id).await?;
        caller.require_guest_rule(ctx, GuestRule::UpdateProjectSettings)?;
        let mut batch = collab::begin(ctx, id).await?;
        // Loaded with the lock: all columns are written, and somebody else may just have changed one.
        let p = Self::load(ctx, id).await?;
        let before_order = p.row.override_finding_order;
        let mut state = ProjectState::of(&p);
        if let Some(n) = name_field(input, "name", false)? {
            state.name = n;
        }
        if let Some(t) = tags_field(input, "tags")? {
            state.tags = t;
        }
        if let Some(l) = language_field(input, "language")? {
            state.language = l;
        }
        if let Some(o) = bool_field(input, "override_finding_order")? {
            state.override_finding_order = o;
        }
        if state.language != p.row.language || state.override_finding_order != before_order {
            Self::require_open(&p)?;
        }
        let members = match input.get("members") {
            Some(v) if !v.is_null() => {
                let m = members_input(v)?;
                Self::check_users(ctx, &m).await?;
                Some(m)
            }
            _ => None,
        };
        let groups = match input.get("groups") {
            Some(v) if !v.is_null() => Some(Self::groups_input(ctx, v).await?),
            _ => None,
        };
        let new_design = match str_field(input, "project_type")? {
            Some(s) => {
                let did = Uuid::parse_str(&s)
                    .map_err(|_| ApiError::field("project_type", "Invalid design."))?;
                if did == p.row.design_id {
                    None
                } else {
                    Self::require_content_write(ctx, caller, &p)?;
                    match DesignService::load(ctx, did).await {
                        Ok(d) if DesignService::can_read(ctx, caller, &d).await? => Some(d),
                        Ok(_) => return Err(ApiError::field("project_type", "Invalid design.")),
                        Err(e) if e.status == 404 => {
                            return Err(ApiError::field("project_type", "Invalid design."));
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            None => None,
        };
        if members.is_some() || groups.is_some() {
            batch.recheck();
        }
        let mut p = Self::save(ctx, &ctx.db.pool, id, &state).await?;
        if p.row.override_finding_order != before_order {
            batch.push(Change::key(
                "project.override_finding_order",
                json!(p.row.override_finding_order),
            ));
        }
        if let Some(m) = members {
            Self::apply_members(ctx, caller, &p, &m).await?;
        }
        if let Some(g) = groups {
            let before = Self::member_ids(ctx, id).await?;
            axiom_db::projects::set_groups(&ctx.db.pool, id, &g).await?;
            let after = Self::member_ids(ctx, id).await?;
            let added: Vec<Uuid> = after
                .iter()
                .filter(|u| !before.contains(u))
                .copied()
                .collect();
            let removed: Vec<Uuid> = before
                .iter()
                .filter(|u| !after.contains(u))
                .copied()
                .collect();
            Self::after_membership_change(ctx, caller, &p, &added, &removed).await?;
        }
        if let Some(d) = new_design {
            p = Self::switch_design(ctx, &p, &d, "snapshot").await?;
            axiom_db::designs::increment_usage(&ctx.db.pool, d.id()).await?;
            batch.push(Change::key("project.project_type", json!(p.row.design_id)));
        }
        batch.commit(ctx).await?;
        Self::record(ctx, caller, &p, HistoryKind::Changed).await;
        events::emit(
            ctx,
            "project.updated",
            Some(p.id()),
            None,
            Some(caller.id()),
            json!({}),
        );
        Ok(p)
    }

    /// Gives the project a copy of `design` and moves its data to the new definition.
    async fn switch_design(
        ctx: &AppContext,
        p: &Project,
        design: &Design,
        source: &str,
    ) -> Result<Project, ApiError> {
        let mut tx = ctx.db.pool.begin().await.map_err(axiom_db::DbError::from)?;
        let copy = DesignService::copy_for_project(ctx, &mut *tx, design, p.id(), source).await?;
        let mut state = ProjectState::of(p);
        ReportingService::migrate(ctx, &mut tx, p, &mut state.extra, &copy.fields()).await?;
        state.design_id = copy.id();
        let changed = Self::save(ctx, &mut *tx, p.id(), &state).await?;
        tx.commit().await.map_err(axiom_db::DbError::from)?;
        DesignService::copy_assets(ctx, design.id(), copy.id()).await?;
        DesignService::delete_project_copy(ctx, p.row.design_id).await?;
        Ok(changed)
    }

    /// Moves the content to the fields of the project's own design, which have changed. The
    /// caller holds the project's lock (`batch`).
    pub async fn follow_design(
        ctx: &AppContext,
        batch: &mut collab::Batch,
        design: &Design,
        fields: &DesignFields,
    ) -> Result<(), ApiError> {
        let p = Self::load(ctx, batch.related()).await?;
        if p.row.design_id != design.id() {
            return Ok(());
        }
        let mut state = ProjectState::of(&p);
        let mut tx = ctx.db.pool.begin().await.map_err(axiom_db::DbError::from)?;
        ReportingService::migrate(ctx, &mut tx, &p, &mut state.extra, fields).await?;
        Self::save(ctx, &mut *tx, p.id(), &state).await?;
        tx.commit().await.map_err(axiom_db::DbError::from)?;
        batch.push(Change::key("project.project_type", json!(p.row.design_id)));
        Ok(())
    }

    /// The project gets a design of its own to change (`customize-projecttype`). Mostly it has
    /// one already, made when the project was created.
    pub async fn customize_design(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
    ) -> Result<Project, ApiError> {
        Self::get_writable(ctx, caller, id).await?;
        caller.require_guest_rule(ctx, GuestRule::UpdateProjectSettings)?;
        let (p, mut batch) = Self::begin_change(ctx, id).await?;
        let current = DesignService::load(ctx, p.row.design_id).await?;
        if current.row.project_id == Some(id) {
            axiom_db::designs::set_source(&ctx.db.pool, current.id(), "customized").await?;
            return Ok(p);
        }
        let p = Self::switch_design(ctx, &p, &current, "customized").await?;
        batch.push(Change::key("project.project_type", json!(p.row.design_id)));
        batch.commit(ctx).await?;
        Self::record(ctx, caller, &p, HistoryKind::Changed).await;
        Ok(p)
    }

    /// Finishes (read-only) or reopens a project.
    pub async fn set_readonly(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
        readonly: bool,
    ) -> Result<Project, ApiError> {
        Self::get_visible(ctx, caller, id).await?;
        caller.require_guest_rule(ctx, GuestRule::UpdateProjectSettings)?;
        let mut batch = collab::begin(ctx, id).await?;
        let p = Self::load(ctx, id).await?;
        if p.row.readonly == readonly {
            return Ok(p);
        }
        let mut state = ProjectState::of(&p);
        state.readonly = readonly;
        state.finished = readonly.then(Utc::now);
        let p = Self::save(ctx, &ctx.db.pool, id, &state).await?;
        batch.push(Change::key("project.readonly", json!(readonly)));
        batch.recheck();
        batch.commit(ctx).await?;
        if readonly {
            let to: Vec<Uuid> = Self::member_ids(ctx, id)
                .await?
                .into_iter()
                .filter(|u| *u != caller.id())
                .collect();
            notifications::notify(
                ctx,
                &to,
                "finished",
                Some(id),
                None,
                &Message {
                    title: format!("{} is finished", p.name),
                    text: format!("{} marked the project as finished.", caller.user.name()),
                    link_url: Some(p.link("")),
                },
            )
            .await;
            events::emit(
                ctx,
                "project.finished",
                Some(id),
                None,
                Some(caller.id()),
                json!({}),
            );
        }
        Self::record(ctx, caller, &p, HistoryKind::Changed).await;
        Ok(p)
    }

    /// Copy with design, sections, findings, images, files, members and groups.
    pub async fn copy(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
        input: &Map<String, Value>,
    ) -> Result<Project, ApiError> {
        let src = Self::get_visible(ctx, caller, id).await?;
        caller.require_guest_rule(ctx, GuestRule::CreateProjects)?;
        let design = DesignService::load(ctx, src.row.design_id).await?;
        let mut state = ProjectState::of(&src);
        state.name =
            name_field(input, "name", false)?.unwrap_or_else(|| format!("Copy of {}", src.name));
        state.readonly = false;
        state.finished = None;
        state.copy_of_id = Some(src.id());
        state.source = "copied".into();
        let p = Self::insert_with_design(ctx, state, &design, &design.row.source).await?;
        let copied = Self::copy_everything(ctx, caller, &src, &p).await;
        Self::or_remove(ctx, &p, copied).await?;
        Self::record(ctx, caller, &p, HistoryKind::Created).await;
        events::emit(
            ctx,
            "project.created",
            Some(p.id()),
            None,
            Some(caller.id()),
            json!({"copy_of": src.id()}),
        );
        audit::record(
            ctx,
            Event::ProjectCreated,
            Some(&caller.user),
            Some(Subject::project(p.id(), &p.name)),
            json!({"copy_of": {"id": src.id(), "name": src.name}}),
        )
        .await;
        Ok(p)
    }

    async fn copy_everything(
        ctx: &AppContext,
        caller: &Caller,
        src: &Project,
        p: &Project,
    ) -> Result<(), ApiError> {
        ReportingService::copy_content(ctx, src, p).await?;
        crate::notes::NoteService::copy_notebook(ctx, src.id(), p.id()).await?;
        files::copy_all(ctx, Owner::project(src.id()), Owner::project(p.id())).await?;
        let mut members: Vec<(Uuid, Vec<String>)> =
            axiom_db::projects::members(&ctx.db.pool, &[src.id()])
                .await?
                .into_iter()
                .map(|m| (m.user_id, m.roles))
                .collect();
        if !members.iter().any(|(u, _)| *u == caller.id()) && !caller.is_project_admin() {
            members.push((caller.id(), default_roles()));
        }
        let groups: Vec<(Uuid, Vec<String>)> =
            axiom_db::projects::groups(&ctx.db.pool, &[src.id()])
                .await?
                .into_iter()
                .map(|g| (g.group_id, g.roles))
                .collect();
        axiom_db::projects::set_groups(&ctx.db.pool, p.id(), &groups).await?;
        Self::apply_members(ctx, caller, p, &members).await
    }

    /// Deletes a project with its design copy, content and files; members are notified.
    pub async fn delete(ctx: &AppContext, caller: &Caller, id: Uuid) -> Result<(), ApiError> {
        let p = Self::get_visible(ctx, caller, id).await?;
        caller.require_guest_rule(ctx, GuestRule::DeleteProjects)?;
        let notify: Vec<Uuid> = Self::member_ids(ctx, id)
            .await?
            .into_iter()
            .filter(|u| *u != caller.id())
            .collect();
        Self::record(ctx, caller, &p, HistoryKind::Deleted).await;
        Self::remove(ctx, &p).await?;
        notifications::notify(
            ctx,
            &notify,
            "deleted",
            Some(id),
            None,
            &Message {
                title: format!("{} was deleted", p.name),
                text: format!("{} deleted the project.", caller.user.name()),
                link_url: None,
            },
        )
        .await;
        events::emit(
            ctx,
            "project.deleted",
            Some(id),
            None,
            Some(caller.id()),
            json!({}),
        );
        audit::record(
            ctx,
            Event::ProjectDeleted,
            Some(&caller.user),
            Some(Subject::project(id, &p.name)),
            json!({}),
        )
        .await;
        Ok(())
    }

    /// Removes a project with its design copy, content, files, fieldwork, history and search
    /// index. No permission checks, notifications or events (callers: [`Self::delete`],
    /// archiving and automatic deletion).
    pub async fn remove(ctx: &AppContext, p: &Project) -> Result<(), ApiError> {
        let id = p.id();
        crate::fieldwork::FieldworkService::delete_project_files(ctx, id).await?;
        files::delete_owner(ctx, Owner::project(id)).await?;
        axiom_db::projects::delete(&ctx.db.pool, id).await?;
        axiom_db::history::delete_project(&ctx.db.pool, id).await?;
        collab::forget_stream(ctx, id).await?;
        crate::search::forget(ctx, crate::search::PROJECT, id).await?;
        // The design copy is cascaded with the project; remove its assets and any leftover row.
        files::delete_owner(ctx, Owner::design(p.row.design_id)).await?;
        DesignService::delete_project_copy(ctx, p.row.design_id).await?;
        Ok(())
    }
}
