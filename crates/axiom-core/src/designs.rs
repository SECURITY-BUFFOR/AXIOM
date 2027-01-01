//! Designs ("projecttypes"): field definitions, report template and styles, preview data,
//! assets, default notes.
//!
//! Scopes: `global` (everyone reads, designers write), `private` (its owner; needs
//! `ENABLE_PRIVATE_DESIGNS` unless designer) and `project` (the copy a project owns; members
//! read it and may change it while the project is not finished). A project never uses a global
//! or private design directly: it gets a copy ([`DesignService::copy_for_project`]).

use axiom_db::designs::{DesignFilter, DesignRow, DesignWrite};
use axiom_fields::catalogue::{Scope, predefined_fields};
use axiom_fields::{DesignFields, fields_to_json};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::access::Caller;
use crate::audit::{self, Event, Subject};
use crate::design_defaults;
use crate::domain::{Links, language_field, name_field, status_field, str_field, tags_field};
use crate::files::{self, Owner};
use crate::history::{self, HistoryEvent, HistoryKind, HistoryObject};
use crate::locks::{self, LockOutcome, LockTarget};
use crate::pagination::{Page, PageRequest};
use crate::projects::ProjectService;
use crate::users::GuestRule;
use crate::{ApiError, AppContext};

/// Keys of the sealed body that the API exposes and accepts.
const BODY_KEYS: [&str; 8] = [
    "report_template",
    "report_styles",
    "report_preview_data",
    "report_sections",
    "finding_fields",
    "finding_ordering",
    "finding_grouping",
    "default_notes",
];
const DEFINITION_KEYS: [&str; 4] = [
    "report_sections",
    "finding_fields",
    "finding_ordering",
    "finding_grouping",
];

/// A design with its body opened.
#[derive(Clone, Debug)]
pub struct Design {
    pub row: DesignRow,
    pub body: Map<String, Value>,
}

impl Design {
    pub fn from_row(ctx: &AppContext, row: DesignRow) -> Result<Self, ApiError> {
        let body: Value = ctx.cipher.dec_json(&row.body)?;
        Ok(Design {
            row,
            body: match body {
                Value::Object(m) => m,
                _ => Map::new(),
            },
        })
    }

    pub fn id(&self) -> Uuid {
        self.row.id
    }

    /// The field definitions (the defaults if the stored body cannot be read).
    pub fn fields(&self) -> DesignFields {
        DesignFields::from_design_json(&Value::Object(self.body.clone()))
            .unwrap_or_else(|_| design_defaults::default_fields())
    }

    pub fn body_str(&self, key: &str) -> String {
        self.body
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// List entry.
    pub fn short_json(&self, links: &Links) -> Value {
        json!({
            "id": self.row.id,
            "created": self.row.created,
            "updated": self.row.updated,
            "source": self.row.source,
            "scope": self.row.scope,
            "name": self.row.name,
            "language": self.row.language,
            "status": self.row.status,
            "tags": self.row.tags,
            "usage_count": self.row.usage_count,
            "details": links.url(&format!("/api/v1/projecttypes/{}/", self.row.id)),
            "assets": links.url(&format!("/api/v1/projecttypes/{}/assets/", self.row.id)),
        })
    }

    /// Full representation with the current lock.
    pub async fn json(&self, ctx: &AppContext, links: &Links) -> Result<Value, ApiError> {
        let mut v = self.short_json(links);
        let m = v.as_object_mut().expect("object");
        m.insert("copy_of".into(), json!(self.row.copy_of_id));
        m.insert(
            "lock_info".into(),
            locks::lock_info(ctx, LockTarget::Design, self.row.id).await?,
        );
        let defs = self.fields().to_json();
        for key in BODY_KEYS {
            let value = if DEFINITION_KEYS.contains(&key) {
                defs.get(key).cloned().unwrap_or(Value::Null)
            } else {
                self.body.get(key).cloned().unwrap_or_else(|| match key {
                    "report_preview_data" => json!({"report": {}, "findings": []}),
                    "default_notes" => json!([]),
                    _ => json!(""),
                })
            };
            m.insert(key.into(), value);
        }
        Ok(v)
    }

    fn write(&self) -> DesignWriteOwned {
        DesignWriteOwned {
            scope: self.row.scope.clone(),
            status: self.row.status.clone(),
            language: self.row.language.clone(),
            name: self.row.name.clone(),
            tags: self.row.tags.clone(),
            owner_id: self.row.owner_id,
            project_id: self.row.project_id,
            copy_of_id: self.row.copy_of_id,
            source: self.row.source.clone(),
        }
    }
}

/// Metadata of a design being written.
#[derive(Clone, Debug)]
struct DesignWriteOwned {
    scope: String,
    status: String,
    language: String,
    name: String,
    tags: Vec<String>,
    owner_id: Option<Uuid>,
    project_id: Option<Uuid>,
    copy_of_id: Option<Uuid>,
    source: String,
}

impl DesignWriteOwned {
    fn borrow<'a>(&'a self, body: &'a [u8]) -> DesignWrite<'a> {
        DesignWrite {
            scope: &self.scope,
            status: &self.status,
            language: &self.language,
            name: &self.name,
            tags: &self.tags,
            owner_id: self.owner_id,
            project_id: self.project_id,
            copy_of_id: self.copy_of_id,
            source: &self.source,
            body,
        }
    }
}

/// Metadata of a design inserted with [`DesignService::insert_prepared`].
#[derive(Clone, Debug)]
pub struct PreparedDesign {
    pub scope: String,
    pub status: String,
    pub language: String,
    pub name: String,
    pub tags: Vec<String>,
    pub owner_id: Option<Uuid>,
    pub project_id: Option<Uuid>,
    pub source: String,
}

/// List filters from the query string.
#[derive(Clone, Debug, Default)]
pub struct DesignListQuery {
    pub scopes: Vec<String>,
    pub search: Option<String>,
    pub status: Vec<String>,
    pub language: Vec<String>,
    pub tags: Vec<String>,
    pub ordering: Option<String>,
}

/// Turns definition errors into `{"<key>": ["<path>: <message>", …]}`.
fn definition_error(errors: axiom_fields::DefinitionErrors) -> ApiError {
    ApiError::field_errors(
        errors
            .0
            .into_iter()
            .map(|e| {
                let key = e
                    .path
                    .split(['.', '['])
                    .next()
                    .filter(|k| !k.is_empty())
                    .unwrap_or("non_field_errors")
                    .to_string();
                let msg = if e.path.is_empty() {
                    e.message
                } else {
                    format!("{}: {}", e.path, e.message)
                };
                (key, msg)
            })
            .collect(),
    )
}

/// Applies the body keys of a request to a design body, validating the definition.
pub(crate) fn apply_body(
    body: &mut Map<String, Value>,
    input: &Map<String, Value>,
) -> Result<(), ApiError> {
    for key in ["report_template", "report_styles"] {
        if let Some(v) = input.get(key) {
            match v {
                Value::String(_) => {
                    body.insert(key.into(), v.clone());
                }
                Value::Null => {
                    body.insert(key.into(), json!(""));
                }
                _ => return Err(ApiError::field(key, "Not a valid string.")),
            }
        }
    }
    if let Some(v) = input.get("report_preview_data") {
        let Value::Object(m) = v else {
            return Err(ApiError::field(
                "report_preview_data",
                "Expected an object with report and findings.",
            ));
        };
        if m.get("report")
            .is_some_and(|r| !r.is_object() && !r.is_null())
            || m.get("findings")
                .is_some_and(|f| !f.is_array() && !f.is_null())
        {
            return Err(ApiError::field(
                "report_preview_data",
                "report must be an object and findings a list.",
            ));
        }
        body.insert("report_preview_data".into(), v.clone());
    }
    if let Some(v) = input.get("default_notes") {
        if !v.is_array() {
            return Err(ApiError::field(
                "default_notes",
                "Expected a list of notes.",
            ));
        }
        body.insert("default_notes".into(), v.clone());
    }
    if DEFINITION_KEYS.iter().any(|k| input.contains_key(*k)) {
        let mut merged = body.clone();
        for key in DEFINITION_KEYS {
            if let Some(v) = input.get(key) {
                merged.insert(key.into(), v.clone());
            }
        }
        // Old (v1) keys must not shadow the new definition.
        merged.remove("report_fields");
        merged.remove("finding_field_order");
        let fields =
            axiom_fields::parse_and_validate(&Value::Object(merged)).map_err(definition_error)?;
        let before = DesignFields::from_design_json(&Value::Object(body.clone())).ok();
        fields
            .check_new_ids(before.as_ref())
            .map_err(definition_error)?;
        fields.write_into(body);
    }
    Ok(())
}

pub struct DesignService;

impl DesignService {
    pub async fn load(ctx: &AppContext, id: Uuid) -> Result<Design, ApiError> {
        let row = axiom_db::designs::get(&ctx.db.pool, id)
            .await?
            .ok_or_else(ApiError::not_found)?;
        Design::from_row(ctx, row)
    }

    /// Who may see a design.
    pub async fn can_read(ctx: &AppContext, caller: &Caller, d: &Design) -> Result<bool, ApiError> {
        Ok(match d.row.scope.as_str() {
            "global" => true,
            "private" => d.row.owner_id == Some(caller.id()) || caller.is_admin(),
            _ => match d.row.project_id {
                Some(pid) => {
                    caller.is_project_admin()
                        || axiom_db::projects::is_member(&ctx.db.pool, pid, caller.id()).await?
                }
                None => caller.is_admin(),
            },
        })
    }

    /// Who may change a design.
    pub async fn can_write(
        ctx: &AppContext,
        caller: &Caller,
        d: &Design,
    ) -> Result<bool, ApiError> {
        Ok(match d.row.scope.as_str() {
            "global" => caller.is_designer(),
            "private" => d.row.owner_id == Some(caller.id()) || caller.is_admin(),
            _ => {
                let Some(pid) = d.row.project_id else {
                    return Ok(caller.is_admin());
                };
                let Some(p) = axiom_db::projects::find_by_id(&ctx.db.pool, pid).await? else {
                    return Ok(false);
                };
                !p.readonly
                    && caller.guest_allows(ctx, GuestRule::UpdateProjectSettings)
                    && (caller.is_project_admin()
                        || axiom_db::projects::is_member(&ctx.db.pool, pid, caller.id()).await?)
            }
        })
    }

    /// A design the caller may see (404 otherwise).
    pub async fn get_readable(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
    ) -> Result<Design, ApiError> {
        let d = Self::load(ctx, id).await?;
        if !Self::can_read(ctx, caller, &d).await? {
            return Err(ApiError::not_found());
        }
        Ok(d)
    }

    /// A design the caller may change (404 when invisible, 403 when read-only for them).
    pub async fn get_writable(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
    ) -> Result<Design, ApiError> {
        let d = Self::get_readable(ctx, caller, id).await?;
        if !Self::can_write(ctx, caller, &d).await? {
            return Err(ApiError::denied());
        }
        Ok(d)
    }

    pub async fn list(
        ctx: &AppContext,
        caller: &Caller,
        q: &DesignListQuery,
        page: PageRequest,
    ) -> Result<Page<Design>, ApiError> {
        let filter = DesignFilter {
            viewer: caller.id(),
            all: caller.is_admin(),
            scopes: q
                .scopes
                .iter()
                .filter(|s| matches!(s.as_str(), "global" | "private" | "project"))
                .cloned()
                .collect(),
            search: q.search.clone().filter(|s| !s.trim().is_empty()),
            status: q.status.clone(),
            language: q.language.clone(),
            tags: q.tags.clone(),
            ordering: q.ordering.clone(),
        };
        let rows = axiom_db::designs::list(&ctx.db.pool, &filter, page.offset, page.limit).await?;
        let page = page.finish(rows);
        let mut items = Vec::with_capacity(page.items.len());
        for row in page.items {
            items.push(Design::from_row(ctx, row)?);
        }
        Ok(Page {
            items,
            next: page.next,
            previous: page.previous,
        })
    }

    pub async fn tags(ctx: &AppContext, caller: &Caller) -> Result<Vec<String>, ApiError> {
        Ok(axiom_db::designs::tags(&ctx.db.pool, caller.id(), caller.is_admin()).await?)
    }

    fn check_create_scope(ctx: &AppContext, caller: &Caller, scope: &str) -> Result<(), ApiError> {
        match scope {
            "global" if caller.is_designer() => Ok(()),
            "private" if caller.is_designer() || ctx.config.get_bool("ENABLE_PRIVATE_DESIGNS") => {
                Ok(())
            }
            "global" | "private" => Err(ApiError::denied()),
            _ => Err(ApiError::field(
                "scope",
                "Designs are created as global or private; projects get their own copy.",
            )),
        }
    }

    async fn insert(
        ctx: &AppContext,
        id: Uuid,
        meta: &DesignWriteOwned,
        body: &Map<String, Value>,
    ) -> Result<Design, ApiError> {
        let sealed = ctx.cipher.enc_json(&Value::Object(body.clone()))?;
        let row = axiom_db::designs::insert(&ctx.db.pool, id, &meta.borrow(&sealed)).await?;
        Design::from_row(ctx, row)
    }

    /// New design from the defaults plus the request.
    pub async fn create(
        ctx: &AppContext,
        caller: &Caller,
        input: &Map<String, Value>,
    ) -> Result<Design, ApiError> {
        let scope = str_field(input, "scope")?.unwrap_or_else(|| {
            if caller.is_designer() {
                "global".into()
            } else {
                "private".into()
            }
        });
        Self::check_create_scope(ctx, caller, &scope)?;
        let name = name_field(input, "name", true)?.unwrap_or_default();
        let mut body = design_defaults::default_body();
        apply_body(&mut body, input)?;
        let meta = DesignWriteOwned {
            owner_id: (scope == "private").then(|| caller.id()),
            scope,
            status: status_field(ctx, input, "status")?.unwrap_or_else(|| "in-progress".into()),
            language: language_field(input, "language")?.unwrap_or_else(|| "en-US".into()),
            name,
            tags: tags_field(input, "tags")?.unwrap_or_default(),
            project_id: None,
            copy_of_id: None,
            source: "created".into(),
        };
        let d = Self::insert(ctx, Uuid::new_v4(), &meta, &body).await?;
        Self::record(ctx, caller, &d, HistoryKind::Created).await;
        Self::audit(ctx, caller, &d, Event::DesignCreated, json!({})).await;
        Ok(d)
    }

    async fn record(ctx: &AppContext, caller: &Caller, d: &Design, kind: HistoryKind) {
        history::record(
            ctx,
            HistoryEvent {
                kind,
                object: HistoryObject::Design,
                object_id: d.row.id.to_string(),
                project_id: d.row.project_id,
                user_id: Some(caller.id()),
                snapshot: d.json(ctx, &Links::default()).await.unwrap_or(Value::Null),
            },
        )
        .await;
    }

    async fn audit(ctx: &AppContext, caller: &Caller, d: &Design, event: Event, details: Value) {
        let mut details = details;
        details["scope"] = json!(d.row.scope);
        let subject = Subject::design(d.row.id, d.row.name.clone());
        audit::record(ctx, event, Some(&caller.user), Some(subject), details).await;
    }

    /// Partial update (`PATCH`; `PUT` behaves the same).
    pub async fn update(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
        input: &Map<String, Value>,
    ) -> Result<Design, ApiError> {
        let d = Self::get_writable(ctx, caller, id).await?;
        locks::ensure_not_locked_by_other(ctx, LockTarget::Design, id, caller.id()).await?;
        // The content of a project follows the fields of its own design.
        let mut project = match d.row.project_id {
            Some(pid) => Some(ProjectService::begin_change(ctx, pid).await?.1),
            None => None,
        };
        let d = Self::load(ctx, id).await?;
        let mut meta = d.write();
        if let Some(name) = name_field(input, "name", false)? {
            meta.name = name;
        }
        if let Some(s) = status_field(ctx, input, "status")? {
            meta.status = s;
        }
        if let Some(l) = language_field(input, "language")? {
            meta.language = l;
        }
        if let Some(t) = tags_field(input, "tags")? {
            meta.tags = t;
        }
        if let Some(scope) = str_field(input, "scope")?
            && scope != meta.scope
        {
            if meta.scope == "project" || scope == "project" {
                return Err(ApiError::field(
                    "scope",
                    "The scope of a project design cannot change.",
                ));
            }
            Self::check_create_scope(ctx, caller, &scope)?;
            meta.owner_id = (scope == "private").then(|| d.row.owner_id.unwrap_or(caller.id()));
            meta.scope = scope;
        }
        let mut body = d.body.clone();
        apply_body(&mut body, input)?;
        let sealed = ctx.cipher.enc_json(&Value::Object(body))?;
        let row = axiom_db::designs::update(&ctx.db.pool, id, &meta.borrow(&sealed))
            .await?
            .ok_or_else(ApiError::not_found)?;
        let before = d.fields();
        let d = Design::from_row(ctx, row)?;
        if let Some(mut batch) = project.take() {
            let fields = d.fields();
            if fields.report_sections != before.report_sections
                || fields.finding_fields != before.finding_fields
            {
                ProjectService::follow_design(ctx, &mut batch, &d, &fields).await?;
            }
            batch.commit(ctx).await?;
        }
        Self::record(ctx, caller, &d, HistoryKind::Changed).await;
        Ok(d)
    }

    /// Deletes a global or private design (a project's own design goes with the project).
    pub async fn delete(ctx: &AppContext, caller: &Caller, id: Uuid) -> Result<(), ApiError> {
        let d = Self::get_writable(ctx, caller, id).await?;
        if axiom_db::designs::in_use(&ctx.db.pool, id).await? {
            return Err(ApiError::bad_request(
                "A project uses this design; it is deleted with the project.",
            ));
        }
        locks::ensure_not_locked_by_other(ctx, LockTarget::Design, id, caller.id()).await?;
        Self::record(ctx, caller, &d, HistoryKind::Deleted).await;
        axiom_db::designs::delete(&ctx.db.pool, id).await?;
        files::delete_owner(ctx, Owner::design(id)).await?;
        locks::clear(ctx, LockTarget::Design, id).await?;
        Self::audit(ctx, caller, &d, Event::DesignDeleted, json!({})).await;
        Ok(())
    }

    /// Copy as a new global or private design (`{name?, scope?}`).
    pub async fn copy(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
        input: &Map<String, Value>,
    ) -> Result<Design, ApiError> {
        let src = Self::get_readable(ctx, caller, id).await?;
        let scope = match str_field(input, "scope")? {
            Some(s) => s,
            None if src.row.scope == "global" && caller.is_designer() => "global".into(),
            None if src.row.scope == "global" => "private".into(),
            None if src.row.scope == "private" => "private".into(),
            None if caller.is_designer() => "global".into(),
            None => "private".into(),
        };
        Self::check_create_scope(ctx, caller, &scope)?;
        let mut meta = src.write();
        meta.name = name_field(input, "name", false)?
            .unwrap_or_else(|| format!("Copy of {}", src.row.name));
        meta.owner_id = (scope == "private").then(|| caller.id());
        meta.scope = scope;
        meta.project_id = None;
        meta.copy_of_id = Some(src.row.id);
        meta.source = "copied".into();
        let d = Self::insert(ctx, Uuid::new_v4(), &meta, &src.body).await?;
        files::copy_all(ctx, Owner::design(src.row.id), Owner::design(d.row.id)).await?;
        Self::record(ctx, caller, &d, HistoryKind::Created).await;
        let copy_of = json!({"copy_of": {"id": src.row.id, "name": src.row.name}});
        Self::audit(ctx, caller, &d, Event::DesignCreated, copy_of).await;
        Ok(d)
    }

    /// A project-scope copy of `src` for project `project_id`. Inserted with the given
    /// executor so that it can share a transaction with the project row; the assets are
    /// copied by [`Self::copy_assets`] once the transaction is committed.
    pub async fn copy_for_project<'e>(
        ctx: &AppContext,
        exec: impl axiom_db::sqlx::PgExecutor<'e>,
        src: &Design,
        project_id: Uuid,
        source: &str,
    ) -> Result<Design, ApiError> {
        let mut meta = src.write();
        meta.scope = "project".into();
        meta.owner_id = None;
        meta.project_id = Some(project_id);
        meta.copy_of_id = Some(src.row.id);
        meta.source = source.into();
        let sealed = ctx.cipher.enc_json(&Value::Object(src.body.clone()))?;
        let row = axiom_db::designs::insert(exec, Uuid::new_v4(), &meta.borrow(&sealed)).await?;
        Design::from_row(ctx, row)
    }

    pub async fn copy_assets(ctx: &AppContext, from: Uuid, to: Uuid) -> Result<(), ApiError> {
        files::copy_all(ctx, Owner::design(from), Owner::design(to)).await
    }

    /// Removes a project-scope design that its project no longer uses.
    pub async fn delete_project_copy(ctx: &AppContext, id: Uuid) -> Result<(), ApiError> {
        if axiom_db::designs::in_use(&ctx.db.pool, id).await? {
            return Ok(());
        }
        axiom_db::designs::delete(&ctx.db.pool, id).await?;
        files::delete_owner(ctx, Owner::design(id)).await?;
        locks::clear(ctx, LockTarget::Design, id).await?;
        Ok(())
    }

    pub async fn lock(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
    ) -> Result<(Design, bool), ApiError> {
        let d = Self::get_writable(ctx, caller, id).await?;
        let created = matches!(
            locks::lock(ctx, LockTarget::Design, id, caller.id()).await?,
            LockOutcome::Created
        );
        Ok((d, created))
    }

    pub async fn unlock(ctx: &AppContext, caller: &Caller, id: Uuid) -> Result<Design, ApiError> {
        let d = Self::get_readable(ctx, caller, id).await?;
        locks::unlock(ctx, LockTarget::Design, id, caller.id()).await?;
        Ok(d)
    }

    /// Refuses a scope the caller may not create designs in (imports use the same rules as
    /// creating a design).
    pub fn check_scope(ctx: &AppContext, caller: &Caller, scope: &str) -> Result<(), ApiError> {
        Self::check_create_scope(ctx, caller, scope)
    }

    /// Inserts a design built elsewhere (imports) with the given executor, so that a project
    /// and its design copy can share a transaction. The body must be complete and validated.
    pub async fn insert_prepared<'e>(
        ctx: &AppContext,
        exec: impl axiom_db::sqlx::PgExecutor<'e>,
        id: Uuid,
        meta: &PreparedDesign,
        body: &Map<String, Value>,
    ) -> Result<Design, ApiError> {
        let sealed = ctx.cipher.enc_json(&Value::Object(body.clone()))?;
        let row = axiom_db::designs::insert(
            exec,
            id,
            &DesignWrite {
                scope: &meta.scope,
                status: &meta.status,
                language: &meta.language,
                name: &meta.name,
                tags: &meta.tags,
                owner_id: meta.owner_id,
                project_id: meta.project_id,
                copy_of_id: None,
                source: &meta.source,
                body: &sealed,
            },
        )
        .await?;
        Design::from_row(ctx, row)
    }

    /// History entry for a design that was created outside this service (imports).
    pub async fn record_created(ctx: &AppContext, caller: &Caller, d: &Design) {
        Self::record(ctx, caller, d, HistoryKind::Created).await;
    }

    /// The catalogue of predefined finding fields.
    pub fn predefined_finding_fields() -> Value {
        let list: Vec<axiom_fields::Field> = predefined_fields(Scope::Finding).cloned().collect();
        fields_to_json(&list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definition_changes_are_validated() {
        let mut body = design_defaults::default_body();
        let mut input = Map::new();
        input.insert(
            "finding_fields".into(),
            json!([{"id": "title", "type": "number", "label": "T"}]),
        );
        let err = apply_body(&mut body, &input).unwrap_err();
        assert!(err.body.get("finding_fields").is_some(), "{}", err.body);

        let mut fields = body["finding_fields"].as_array().unwrap().clone();
        fields.push(
            json!({"id": "custom_note", "type": "string", "label": "Custom", "default": "x"}),
        );
        input.insert("finding_fields".into(), Value::Array(fields));
        apply_body(&mut body, &input).unwrap();
        let custom = body["finding_fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == "custom_note")
            .unwrap();
        assert_eq!(custom["origin"], "custom");
    }

    #[test]
    fn ids_that_reports_use_themselves_are_refused_for_new_fields() {
        let stored = design_defaults::default_body();
        let with = |key: &str, body: &Map<String, Value>, id: &str| {
            let field = json!({"id": id, "type": "string", "label": "New"});
            let mut value = body[key].clone();
            match key {
                "finding_fields" => value.as_array_mut().unwrap().push(field),
                _ => value[0]["fields"].as_array_mut().unwrap().push(field),
            }
            Map::from_iter([(key.to_string(), value)])
        };
        for (key, id) in [
            ("report_sections", "tags"),
            ("report_sections", "language"),
            ("report_sections", "findings"),
            ("finding_fields", "order"),
            ("finding_fields", "created"),
        ] {
            let err = apply_body(&mut stored.clone(), &with(key, &stored, id)).unwrap_err();
            let message = err.body[key][0].as_str().unwrap_or_default().to_string();
            assert!(message.contains(&format!("\"{id}\"")), "{}", err.body);
            assert!(message.contains(".id: "), "{}", err.body);
        }

        // The value of a finding field "tags" is in the report.
        apply_body(
            &mut stored.clone(),
            &with("finding_fields", &stored, "tags"),
        )
        .unwrap();
        // A design that has such a field already can still be changed.
        let mut old = stored.clone();
        old.insert(
            "finding_fields".into(),
            with("finding_fields", &stored, "order")["finding_fields"].clone(),
        );
        let input = with("finding_fields", &old, "another");
        apply_body(&mut old, &input).unwrap();
    }
}
