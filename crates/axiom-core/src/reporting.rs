//! Report content of a project: sections (from the design's report sections) and findings.
//!
//! Stored data keeps values of fields the design no longer has (findings: in the finding's
//! data; report fields: in the project's `report_extra`), so changing the design back brings
//! them back. The API shows the defined fields only.

use std::collections::HashMap;

use axiom_db::findings::{FindingRow, NewFinding};
use axiom_db::sections::SectionRow;
use axiom_db::sqlx::{PgConnection, PgExecutor};
use axiom_fields::finding_order::{OrderOptions, order_findings};
use axiom_fields::{DesignFields, Field, NormalizeOptions, normalize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::access::Caller;
use crate::collab::{self, Change};
use crate::comments;
use crate::designs::{Design, DesignService};
use crate::domain::{id_field, status_field};
use crate::fielddata;
use crate::files::{self, Owner};
use crate::history::{self, HistoryEvent, HistoryKind, HistoryObject};
use crate::notifications::{self, Message};
use crate::projects::{Project, ProjectService};
use crate::templates::TemplateService;
use crate::users::User;
use crate::{ApiError, AppContext, events};

/// Sections and findings of a project as the API shows them.
pub struct Content {
    pub sections: Vec<Value>,
    pub findings: Vec<Value>,
}

/// A finding with its data opened.
#[derive(Clone, Debug)]
pub struct Finding {
    pub row: FindingRow,
    pub data: Map<String, Value>,
}

/// A section with its data opened.
#[derive(Clone, Debug)]
pub struct Section {
    pub row: SectionRow,
    pub data: Map<String, Value>,
}

fn open_map(ctx: &AppContext, sealed: &[u8]) -> Result<Map<String, Value>, ApiError> {
    Ok(match ctx.cipher.dec_json::<Value>(sealed)? {
        Value::Object(m) => m,
        _ => Map::new(),
    })
}

fn user_json(users: &HashMap<Uuid, User>, id: Option<Uuid>) -> Value {
    id.and_then(|u| users.get(&u))
        .map(User::short_json)
        .unwrap_or(Value::Null)
}

fn input_data(input: &Map<String, Value>) -> Result<Option<Map<String, Value>>, ApiError> {
    match input.get("data") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(m)) => Ok(Some(m.clone())),
        Some(_) => Err(ApiError::field("data", "Expected an object.")),
    }
}

pub struct ReportingService;

impl ReportingService {
    pub async fn load_sections(
        ctx: &AppContext,
        project_id: Uuid,
    ) -> Result<Vec<Section>, ApiError> {
        Self::read_sections(ctx, &ctx.db.pool, project_id).await
    }

    /// The same through a connection that is in use already.
    async fn read_sections<'e>(
        ctx: &AppContext,
        exec: impl PgExecutor<'e>,
        project_id: Uuid,
    ) -> Result<Vec<Section>, ApiError> {
        axiom_db::sections::list(exec, project_id)
            .await?
            .into_iter()
            .map(|row| {
                let data = open_map(ctx, &row.data)?;
                Ok(Section { row, data })
            })
            .collect()
    }

    pub async fn load_findings(
        ctx: &AppContext,
        project_id: Uuid,
    ) -> Result<Vec<Finding>, ApiError> {
        Self::read_findings(ctx, &ctx.db.pool, project_id).await
    }

    /// The same through a connection that is in use already.
    async fn read_findings<'e>(
        ctx: &AppContext,
        exec: impl PgExecutor<'e>,
        project_id: Uuid,
    ) -> Result<Vec<Finding>, ApiError> {
        axiom_db::findings::list(exec, project_id)
            .await?
            .into_iter()
            .map(|row| {
                let data = open_map(ctx, &row.data)?;
                Ok(Finding { row, data })
            })
            .collect()
    }

    /// All report field values of a project, section by section (plus kept values of removed
    /// fields for keys no section has).
    pub fn report_data(project: &Project, sections: &[Section]) -> Map<String, Value> {
        let mut out = match project.extra.get("report_extra") {
            Some(Value::Object(m)) => m.clone(),
            _ => Map::new(),
        };
        for s in sections {
            for (k, v) in &s.data {
                out.insert(k.clone(), v.clone());
            }
        }
        out
    }

    fn section_json(
        p: &Project,
        fields: &DesignFields,
        s: &Section,
        users: &HashMap<Uuid, User>,
    ) -> Value {
        let def = fields
            .report_sections
            .iter()
            .find(|d| d.id == s.row.section_key);
        let (label, field_list): (String, &[Field]) = match def {
            Some(d) => (d.label.clone(), &d.fields),
            None => (s.row.section_key.clone(), &[]),
        };
        json!({
            "id": s.row.section_key,
            "created": s.row.created,
            "updated": s.row.updated,
            "label": label,
            "fields": field_list.iter().map(|f| f.id.clone()).collect::<Vec<_>>(),
            "project": p.id(),
            "project_type": p.row.design_id,
            "language": p.row.language,
            "assignee": user_json(users, s.row.assignee_id),
            "status": s.row.status,
            "data": fielddata::defined_only(field_list, &s.data),
        })
    }

    fn finding_json(
        p: &Project,
        fields: &DesignFields,
        f: &Finding,
        users: &HashMap<Uuid, User>,
    ) -> Value {
        json!({
            "id": f.row.id,
            "created": f.row.created,
            "updated": f.row.updated,
            "project": p.id(),
            "project_type": p.row.design_id,
            "language": p.row.language,
            "template": f.row.template_id,
            "assignee": user_json(users, f.row.assignee_id),
            "status": f.row.status,
            "order": f.row.position,
            "data": fielddata::defined_only(&fields.finding_fields, &f.data),
        })
    }

    /// Findings in report order (S07), each as the API shows it.
    async fn findings_json(
        ctx: &AppContext,
        p: &Project,
        fields: &DesignFields,
        findings: &[Finding],
    ) -> Result<Vec<Value>, ApiError> {
        let mut ids: Vec<Uuid> = findings.iter().filter_map(|f| f.row.assignee_id).collect();
        let user_ids = Self::user_values(&fields.finding_fields, findings.iter().map(|f| &f.data));
        ids.extend(user_ids);
        let users = ProjectService::load_users(ctx, &ids).await?;
        let raw: Vec<Value> = findings
            .iter()
            .map(|f| Self::finding_json(p, fields, f, &users))
            .collect();
        let lookup = |id: &str| {
            Uuid::parse_str(id)
                .ok()
                .and_then(|u| users.get(&u))
                .map(User::name)
        };
        let order: Vec<String> = order_findings(
            fields,
            raw.clone(),
            &OrderOptions {
                manual: p.row.override_finding_order,
                user_name: &lookup,
            },
        )
        .iter()
        .filter_map(|f| f["id"].as_str().map(str::to_string))
        .collect();
        let mut by_id: HashMap<String, Value> = raw
            .into_iter()
            .map(|f| (f["id"].as_str().unwrap_or_default().to_string(), f))
            .collect();
        Ok(order.iter().filter_map(|id| by_id.remove(id)).collect())
    }

    /// Ids held by top-level `user` fields (to resolve names for ordering).
    fn user_values<'a>(
        fields: &[Field],
        data: impl Iterator<Item = &'a Map<String, Value>>,
    ) -> Vec<Uuid> {
        let user_fields: Vec<&str> = fields
            .iter()
            .filter(|f| f.field_type == axiom_fields::FieldType::User)
            .map(|f| f.id.as_str())
            .collect();
        if user_fields.is_empty() {
            return Vec::new();
        }
        data.flat_map(|d| {
            user_fields
                .iter()
                .filter_map(|k| d.get(*k).and_then(Value::as_str))
                .filter_map(|s| Uuid::parse_str(s).ok())
                .collect::<Vec<_>>()
        })
        .collect()
    }

    /// Sections (in design order) and findings (in report order).
    pub async fn content(
        ctx: &AppContext,
        p: &Project,
        design: &Design,
    ) -> Result<Content, ApiError> {
        let fields = design.fields();
        let sections = Self::load_sections(ctx, p.id()).await?;
        let findings = Self::load_findings(ctx, p.id()).await?;
        let ids: Vec<Uuid> = sections.iter().filter_map(|s| s.row.assignee_id).collect();
        let users = ProjectService::load_users(ctx, &ids).await?;
        let mut sections_json = Vec::new();
        for def in &fields.report_sections {
            if let Some(s) = sections.iter().find(|s| s.row.section_key == def.id) {
                sections_json.push(Self::section_json(p, &fields, s, &users));
            }
        }
        Ok(Content {
            sections: sections_json,
            findings: Self::findings_json(ctx, p, &fields, &findings).await?,
        })
    }

    async fn design_of(ctx: &AppContext, p: &Project) -> Result<DesignFields, ApiError> {
        Ok(DesignService::load(ctx, p.row.design_id).await?.fields())
    }

    async fn touch(ctx: &AppContext, p: &Project) -> Result<(), ApiError> {
        axiom_db::projects::touch(&ctx.db.pool, p.id()).await?;
        Ok(())
    }

    // ---- sections ----

    /// Creates the sections of a new project with default values; the report title is the
    /// project name.
    pub async fn init_sections(
        ctx: &AppContext,
        p: &Project,
        fields: &DesignFields,
    ) -> Result<(), ApiError> {
        for def in &fields.report_sections {
            let mut data = normalize(
                &def.fields,
                &Value::Object(Map::new()),
                NormalizeOptions::defaults(),
            );
            if data.contains_key("title") {
                data.insert("title".into(), json!(p.name));
            }
            let sealed = ctx.cipher.enc_json(&Value::Object(data))?;
            axiom_db::sections::upsert(&ctx.db.pool, p.id(), &def.id, "in-progress", None, &sealed)
                .await?;
        }
        Ok(())
    }

    pub async fn sections(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
    ) -> Result<Vec<Value>, ApiError> {
        let p = ProjectService::get_visible(ctx, caller, project_id).await?;
        let design = DesignService::load(ctx, p.row.design_id).await?;
        Ok(Self::content(ctx, &p, &design).await?.sections)
    }

    async fn load_section(ctx: &AppContext, p: &Project, key: &str) -> Result<Section, ApiError> {
        let row = axiom_db::sections::get(&ctx.db.pool, p.id(), key)
            .await?
            .ok_or_else(ApiError::not_found)?;
        let data = open_map(ctx, &row.data)?;
        Ok(Section { row, data })
    }

    async fn one_section_json(
        ctx: &AppContext,
        p: &Project,
        fields: &DesignFields,
        s: &Section,
    ) -> Result<Value, ApiError> {
        let users =
            ProjectService::load_users(ctx, &s.row.assignee_id.into_iter().collect::<Vec<_>>())
                .await?;
        Ok(Self::section_json(p, fields, s, &users))
    }

    pub async fn section(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        key: &str,
    ) -> Result<Value, ApiError> {
        let p = ProjectService::get_visible(ctx, caller, project_id).await?;
        let fields = Self::design_of(ctx, &p).await?;
        let s = Self::load_section(ctx, &p, key).await?;
        Self::one_section_json(ctx, &p, &fields, &s).await
    }

    /// An assignee from the request: a member of the project (or `null`).
    async fn assignee_input(
        ctx: &AppContext,
        p: &Project,
        input: &Map<String, Value>,
    ) -> Result<Option<Option<Uuid>>, ApiError> {
        let Some(a) = id_field(input, "assignee")? else {
            return Ok(None);
        };
        if let Some(uid) = a
            && !ProjectService::member_ids(ctx, p.id())
                .await?
                .contains(&uid)
        {
            return Err(ApiError::field(
                "assignee",
                "Only project members can be assigned.",
            ));
        }
        Ok(Some(a))
    }

    async fn notify_assigned(
        ctx: &AppContext,
        caller: &Caller,
        p: &Project,
        assignee: Option<Uuid>,
        what: &str,
        path: &str,
    ) {
        let Some(uid) = assignee.filter(|u| *u != caller.id()) else {
            return;
        };
        notifications::notify(
            ctx,
            &[uid],
            "assigned",
            Some(p.id()),
            None,
            &Message {
                title: format!("Assigned to you: {what}"),
                text: format!(
                    "{} assigned {what} in {} to you.",
                    caller.user.name(),
                    p.name
                ),
                link_url: Some(p.link(path)),
            },
        )
        .await
    }

    pub async fn update_section(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        key: &str,
        input: &Map<String, Value>,
    ) -> Result<Value, ApiError> {
        ProjectService::get_writable(ctx, caller, project_id).await?;
        let (p, mut batch) = ProjectService::begin_change(ctx, project_id).await?;
        let fields = Self::design_of(ctx, &p).await?;
        let s = Self::load_section(ctx, &p, key).await?;
        let old_json = match batch.recording() {
            true => Some(Self::one_section_json(ctx, &p, &fields, &s).await?),
            false => None,
        };
        let def_fields: Vec<Field> = fields
            .report_sections
            .iter()
            .find(|d| d.id == key)
            .map(|d| d.fields.clone())
            .unwrap_or_default();
        let mut data = s.data.clone();
        if let Some(new) = input_data(input)? {
            data = fielddata::overlay(&def_fields, &data, &new);
            fielddata::check_for_save(&def_fields, &data, &new)?;
        }
        let status = status_field(ctx, input, "status")?.unwrap_or(s.row.status.clone());
        let assignee = Self::assignee_input(ctx, &p, input).await?;
        let new_assignee = assignee.unwrap_or(s.row.assignee_id);
        let sealed = ctx.cipher.enc_json(&Value::Object(data.clone()))?;
        let row =
            axiom_db::sections::upsert(&ctx.db.pool, p.id(), key, &status, new_assignee, &sealed)
                .await?;
        Self::touch(ctx, &p).await?;
        if new_assignee != s.row.assignee_id {
            let label = fields
                .report_sections
                .iter()
                .find(|d| d.id == key)
                .map_or(key.to_string(), |d| d.label.clone());
            Self::notify_assigned(
                ctx,
                caller,
                &p,
                new_assignee,
                &format!("section \"{label}\""),
                &format!("reporting/sections/{key}"),
            )
            .await;
        }
        let s = Section { row, data };
        let v = Self::one_section_json(ctx, &p, &fields, &s).await?;
        if let Some(old) = &old_json {
            batch.diff_fields(
                &format!("sections.{key}"),
                old,
                &v,
                &["status", "assignee"],
                &[],
                Some("data"),
            );
        }
        history::record(
            ctx,
            HistoryEvent {
                kind: HistoryKind::Changed,
                object: HistoryObject::Section,
                object_id: key.to_string(),
                project_id: Some(p.id()),
                user_id: Some(caller.id()),
                snapshot: v.clone(),
            },
        )
        .await;
        batch.commit(ctx).await?;
        events::emit(
            ctx,
            "section.updated",
            Some(p.id()),
            Some(key.to_string()),
            Some(caller.id()),
            json!({}),
        );
        Ok(v)
    }

    // ---- findings ----

    pub async fn findings(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
    ) -> Result<Vec<Value>, ApiError> {
        let p = ProjectService::get_visible(ctx, caller, project_id).await?;
        let design = DesignService::load(ctx, p.row.design_id).await?;
        Ok(Self::content(ctx, &p, &design).await?.findings)
    }

    async fn load_finding(ctx: &AppContext, p: &Project, id: Uuid) -> Result<Finding, ApiError> {
        let row = axiom_db::findings::get(&ctx.db.pool, p.id(), id)
            .await?
            .ok_or_else(ApiError::not_found)?;
        let data = open_map(ctx, &row.data)?;
        Ok(Finding { row, data })
    }

    async fn one_finding_json(
        ctx: &AppContext,
        p: &Project,
        fields: &DesignFields,
        f: &Finding,
    ) -> Result<Value, ApiError> {
        let users =
            ProjectService::load_users(ctx, &f.row.assignee_id.into_iter().collect::<Vec<_>>())
                .await?;
        Ok(Self::finding_json(p, fields, f, &users))
    }

    pub async fn finding(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        id: Uuid,
    ) -> Result<Value, ApiError> {
        let p = ProjectService::get_visible(ctx, caller, project_id).await?;
        let fields = Self::design_of(ctx, &p).await?;
        let f = Self::load_finding(ctx, &p, id).await?;
        Self::one_finding_json(ctx, &p, &fields, &f).await
    }

    async fn record_finding(
        ctx: &AppContext,
        caller: &Caller,
        p: &Project,
        kind: HistoryKind,
        v: &Value,
        event: &str,
    ) {
        let id = v["id"].as_str().unwrap_or_default().to_string();
        history::record(
            ctx,
            HistoryEvent {
                kind,
                object: HistoryObject::Finding,
                object_id: id.clone(),
                project_id: Some(p.id()),
                user_id: Some(caller.id()),
                snapshot: v.clone(),
            },
        )
        .await;
        events::emit(
            ctx,
            event,
            Some(p.id()),
            Some(id),
            Some(caller.id()),
            json!({}),
        );
    }

    /// Inserts a finding whose data has the shape of the design; ends the `batch`.
    #[allow(clippy::too_many_arguments)]
    async fn insert_finding(
        ctx: &AppContext,
        caller: &Caller,
        p: &Project,
        mut batch: collab::Batch,
        fields: &DesignFields,
        data: Map<String, Value>,
        status: String,
        assignee: Option<Uuid>,
        template_id: Option<Uuid>,
    ) -> Result<Value, ApiError> {
        let sealed = ctx.cipher.enc_json(&Value::Object(data.clone()))?;
        let row = axiom_db::findings::insert(
            &ctx.db.pool,
            &NewFinding {
                id: Uuid::new_v4(),
                project_id: p.id(),
                status: &status,
                assignee_id: assignee,
                template_id,
                position: None,
                data: &sealed,
                created: None,
            },
        )
        .await?;
        Self::touch(ctx, p).await?;
        let f = Finding { row, data };
        let title = f
            .data
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("a finding")
            .to_string();
        Self::notify_assigned(
            ctx,
            caller,
            p,
            assignee,
            &format!("finding \"{title}\""),
            &format!("reporting/findings/{}", f.row.id),
        )
        .await;
        let v = Self::one_finding_json(ctx, p, fields, &f).await?;
        batch.push(Change::create(format!("findings.{}", f.row.id), v.clone()));
        Self::record_finding(ctx, caller, p, HistoryKind::Created, &v, "finding.created").await;
        batch.commit(ctx).await?;
        Ok(v)
    }

    /// Default assignee of a new finding: the caller when a member.
    async fn default_assignee(
        ctx: &AppContext,
        caller: &Caller,
        p: &Project,
    ) -> Result<Option<Uuid>, ApiError> {
        Ok(ProjectService::member_ids(ctx, p.id())
            .await?
            .contains(&caller.id())
            .then(|| caller.id()))
    }

    pub async fn create_finding(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        input: &Map<String, Value>,
    ) -> Result<Value, ApiError> {
        ProjectService::get_writable(ctx, caller, project_id).await?;
        let (p, batch) = ProjectService::begin_change(ctx, project_id).await?;
        let fields = Self::design_of(ctx, &p).await?;
        let given = input_data(input)?.unwrap_or_default();
        let data = fielddata::overlay(&fields.finding_fields, &Map::new(), &given);
        let data = fielddata::shape(&fields.finding_fields, &data);
        fielddata::check_for_save(&fields.finding_fields, &data, &given)?;
        let status = status_field(ctx, input, "status")?.unwrap_or_else(|| "in-progress".into());
        let assignee = match Self::assignee_input(ctx, &p, input).await? {
            Some(a) => a,
            None => Self::default_assignee(ctx, caller, &p).await?,
        };
        Self::insert_finding(
            ctx, caller, &p, batch, &fields, data, status, assignee, None,
        )
        .await
    }

    pub async fn update_finding(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        id: Uuid,
        input: &Map<String, Value>,
    ) -> Result<Value, ApiError> {
        ProjectService::get_writable(ctx, caller, project_id).await?;
        let (p, mut batch) = ProjectService::begin_change(ctx, project_id).await?;
        let fields = Self::design_of(ctx, &p).await?;
        let f = Self::load_finding(ctx, &p, id).await?;
        let old_json = match batch.recording() {
            true => Some(Self::one_finding_json(ctx, &p, &fields, &f).await?),
            false => None,
        };
        let mut data = f.data.clone();
        if let Some(new) = input_data(input)? {
            data = fielddata::overlay(&fields.finding_fields, &data, &new);
            fielddata::check_for_save(&fields.finding_fields, &data, &new)?;
        }
        let status = status_field(ctx, input, "status")?.unwrap_or(f.row.status.clone());
        let new_assignee = Self::assignee_input(ctx, &p, input)
            .await?
            .unwrap_or(f.row.assignee_id);
        let sealed = ctx.cipher.enc_json(&Value::Object(data.clone()))?;
        let mut row =
            axiom_db::findings::update(&ctx.db.pool, p.id(), id, &status, new_assignee, &sealed)
                .await?
                .ok_or_else(ApiError::not_found)?;
        if let Some(order) = input.get("order").and_then(Value::as_i64) {
            let pos = order.clamp(0, i32::MAX as i64) as i32;
            axiom_db::findings::set_positions(&ctx.db.pool, p.id(), &[(id, pos)]).await?;
            row.position = pos;
        }
        Self::touch(ctx, &p).await?;
        if new_assignee != f.row.assignee_id {
            let title = data
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("a finding")
                .to_string();
            Self::notify_assigned(
                ctx,
                caller,
                &p,
                new_assignee,
                &format!("finding \"{title}\""),
                &format!("reporting/findings/{id}"),
            )
            .await;
        }
        let f = Finding { row, data };
        let v = Self::one_finding_json(ctx, &p, &fields, &f).await?;
        if let Some(old) = &old_json {
            batch.diff_fields(
                &format!("findings.{id}"),
                old,
                &v,
                &["status", "assignee", "order"],
                &[],
                Some("data"),
            );
        }
        Self::record_finding(ctx, caller, &p, HistoryKind::Changed, &v, "finding.updated").await;
        batch.commit(ctx).await?;
        Ok(v)
    }

    pub async fn delete_finding(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        id: Uuid,
    ) -> Result<(), ApiError> {
        ProjectService::get_writable(ctx, caller, project_id).await?;
        let (p, mut batch) = ProjectService::begin_change(ctx, project_id).await?;
        let fields = Self::design_of(ctx, &p).await?;
        let f = Self::load_finding(ctx, &p, id).await?;
        let v = Self::one_finding_json(ctx, &p, &fields, &f).await?;
        axiom_db::findings::delete(&ctx.db.pool, p.id(), id).await?;
        crate::comments::delete_for_finding(ctx, p.id(), id).await?;
        batch.push(Change::delete(format!("findings.{id}")));
        Self::touch(ctx, &p).await?;
        Self::record_finding(ctx, caller, &p, HistoryKind::Deleted, &v, "finding.deleted").await;
        batch.commit(ctx).await?;
        Ok(())
    }

    /// Manual order: `[{id, order}]`. Listed findings take their position; the others keep
    /// their relative order after them. Returns the findings in the new manual order.
    pub async fn order_findings(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        input: &Value,
    ) -> Result<Vec<Value>, ApiError> {
        ProjectService::get_writable(ctx, caller, project_id).await?;
        let Value::Array(items) = input else {
            return Err(ApiError::validation("Expected a list of {id, order}."));
        };
        let mut wanted: Vec<(Uuid, i64)> = Vec::new();
        for item in items {
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| ApiError::validation("Every entry needs a finding id."))?;
            let order = item
                .get("order")
                .and_then(Value::as_i64)
                .ok_or_else(|| ApiError::validation("Every entry needs an order number."))?;
            wanted.push((id, order));
        }
        let (p, mut batch) = ProjectService::begin_change(ctx, project_id).await?;
        let findings = Self::load_findings(ctx, p.id()).await?;
        if wanted
            .iter()
            .any(|(id, _)| !findings.iter().any(|f| f.row.id == *id))
        {
            return Err(ApiError::validation("Unknown finding in the list."));
        }
        let mut keyed: Vec<(i64, usize, &Finding)> = findings
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let k = wanted
                    .iter()
                    .find(|(id, _)| *id == f.row.id)
                    .map_or(i64::MAX, |(_, o)| *o);
                (k, i, f)
            })
            .collect();
        keyed.sort_by_key(|(k, i, _)| (*k, *i));
        let positions: Vec<(Uuid, i32)> = keyed
            .iter()
            .enumerate()
            .map(|(n, (_, _, f))| (f.row.id, n as i32 + 1))
            .collect();
        axiom_db::findings::set_positions(&ctx.db.pool, p.id(), &positions).await?;
        batch.push(Change::sort(
            "findings",
            positions
                .iter()
                .map(|(id, order)| json!({"id": id, "order": order}))
                .collect(),
        ));
        batch.commit(ctx).await?;
        Self::touch(ctx, &p).await?;
        let fields = Self::design_of(ctx, &p).await?;
        let findings = Self::load_findings(ctx, p.id()).await?;
        let ids: Vec<Uuid> = findings.iter().filter_map(|f| f.row.assignee_id).collect();
        let users = ProjectService::load_users(ctx, &ids).await?;
        Ok(findings
            .iter()
            .map(|f| Self::finding_json(&p, &fields, f, &users))
            .collect())
    }

    /// New finding from a template: the translation in `template_language`, else in the
    /// project language, else the main one; missing fields come from the main translation.
    /// Values in `data` replace the template's.
    pub async fn finding_from_template(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        input: &Map<String, Value>,
    ) -> Result<Value, ApiError> {
        ProjectService::get_writable(ctx, caller, project_id).await?;
        let tid = match id_field(input, "template")? {
            Some(Some(t)) => t,
            _ => return Err(ApiError::field("template", "This field is required.")),
        };
        let template = match TemplateService::load(ctx, tid).await {
            Ok(t) => t,
            Err(e) if e.status == 404 => {
                return Err(ApiError::field("template", "Unknown template."));
            }
            Err(e) => return Err(e),
        };
        let wanted = input.get("template_language").and_then(Value::as_str);
        let (p, batch) = ProjectService::begin_change(ctx, project_id).await?;
        let fields = Self::design_of(ctx, &p).await?;
        let texts = template.data_for(wanted.or(Some(&p.row.language)));
        let texts = fielddata::overlay(&fields.finding_fields, &Map::new(), &texts);
        // A field of the design can have another type than the one of the templates.
        let mut data = fielddata::migrate(&fields.finding_fields, &texts, &mut Map::new());
        let (from, to) = (Owner::template(tid), Owner::project(p.id()));
        files::copy_referenced(ctx, from, to, &mut data).await?;
        // Optional `data`: values that replace the template's (AI agent, scan import).
        if let Some(given) = input_data(input)? {
            data = fielddata::overlay(&fields.finding_fields, &data, &given);
            fielddata::check_for_save(&fields.finding_fields, &data, &given)?;
        }
        let assignee = Self::default_assignee(ctx, caller, &p).await?;
        let v = Self::insert_finding(
            ctx,
            caller,
            &p,
            batch,
            &fields,
            data,
            "in-progress".into(),
            assignee,
            Some(tid),
        )
        .await?;
        axiom_db::templates::increment_usage(&ctx.db.pool, tid).await?;
        Ok(v)
    }

    // ---- moving content ----

    /// Moves sections and findings to a new definition (design change). Kept values go to
    /// `extra` (`report_extra`, `replaced_values`).
    pub async fn migrate(
        ctx: &AppContext,
        tx: &mut PgConnection,
        p: &Project,
        extra: &mut Map<String, Value>,
        fields: &DesignFields,
    ) -> Result<(), ApiError> {
        let sections = Self::read_sections(ctx, &mut *tx, p.id()).await?;
        let mut merged = Self::report_data(p, &sections);
        if !merged.contains_key("title") {
            merged.insert("title".into(), json!(p.name));
        }
        let all: Vec<Field> = fields
            .report_sections
            .iter()
            .flat_map(|s| s.fields.iter().cloned())
            .collect();
        let mut kept = fielddata::take_kept(extra, "report");
        let mut merged = fielddata::migrate(&all, &merged, &mut kept);
        fielddata::put_kept(extra, "report", kept);
        let mut keep_keys: Vec<String> = Vec::new();
        for def in &fields.report_sections {
            let data = fielddata::take_defined(&def.fields, &mut merged);
            let existing = sections.iter().find(|s| s.row.section_key == def.id);
            let sealed = ctx.cipher.enc_json(&Value::Object(data))?;
            axiom_db::sections::upsert(
                &mut *tx,
                p.id(),
                &def.id,
                existing.map_or("in-progress", |s| s.row.status.as_str()),
                existing.and_then(|s| s.row.assignee_id),
                &sealed,
            )
            .await?;
            keep_keys.push(def.id.clone());
        }
        axiom_db::sections::delete_others(&mut *tx, p.id(), &keep_keys).await?;
        comments::follow_sections(&mut *tx, p.id(), &fields.report_sections).await?;
        extra.insert("report_extra".into(), Value::Object(merged));
        for f in Self::read_findings(ctx, &mut *tx, p.id()).await? {
            let object = f.row.id.to_string();
            let mut kept = fielddata::take_kept(extra, &object);
            let data = fielddata::migrate(&fields.finding_fields, &f.data, &mut kept);
            fielddata::put_kept(extra, &object, kept);
            let sealed = ctx.cipher.enc_json(&Value::Object(data))?;
            axiom_db::findings::update(
                &mut *tx,
                p.id(),
                f.row.id,
                &f.row.status,
                f.row.assignee_id,
                &sealed,
            )
            .await?;
        }
        Ok(())
    }

    /// Copies sections and findings of `src` into the new project `dst` (same design shape).
    pub async fn copy_content(
        ctx: &AppContext,
        src: &Project,
        dst: &Project,
    ) -> Result<(), ApiError> {
        for s in Self::load_sections(ctx, src.id()).await? {
            axiom_db::sections::upsert(
                &ctx.db.pool,
                dst.id(),
                &s.row.section_key,
                &s.row.status,
                s.row.assignee_id,
                &s.row.data,
            )
            .await?;
        }
        for f in Self::load_findings(ctx, src.id()).await? {
            axiom_db::findings::insert(
                &ctx.db.pool,
                &NewFinding {
                    id: Uuid::new_v4(),
                    project_id: dst.id(),
                    status: &f.row.status,
                    assignee_id: f.row.assignee_id,
                    template_id: f.row.template_id,
                    position: Some(f.row.position),
                    data: &f.row.data,
                    created: Some(f.row.created),
                },
            )
            .await?;
        }
        Ok(())
    }
}
