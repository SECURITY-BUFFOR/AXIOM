//! Projects: `projects/v2` export, `projects/v1|v2` import.
//!
//! An export holds the project's own design (`project_type`), members, sections, findings and
//! the images and files the report references. "Export all" adds every image and file, the
//! notes, the comments and the fieldwork tree (`fieldwork`, with the contents in
//! `<id>-fieldwork/<item id>`; an AXIOM extension other tools ignore).
//!
//! An import creates a new project with a project copy of the embedded design
//! (`imported_dependency`). Members are matched to accounts by id, then username; the others
//! are kept as `imported_members` (and exported again). Field data is shaped to the design
//! keeping unknown keys; values whose type does not fit are replaced by the default and kept
//! in `replaced_values`; assignees and user fields that are not members become `null`.

use std::collections::{HashMap, HashSet};

use axiom_fields::{DesignFields, Field, FieldType};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::designs::{self as design_io, ParsedDesign, design_object};
use super::{
    ArchiveWriter, ImportOptions, Uploaded, assign_ids, bad, check_ids, files_in, format_of,
    language_of, list_of, map_of, objects, parse_ids, ref_id, rewrite_refs, str_of, tags_of,
    time_of,
};
use crate::access::Caller;
use crate::designs::{DesignService, PreparedDesign};
use crate::fielddata;
use crate::files::{self, FileKind, Owner};
use crate::history::{self, HistoryEvent, HistoryKind, HistoryObject};
use crate::notes::{Actor, NewNote, NoteService, Notebook, parents_first, tree_order};
use crate::projects::{Member, Project, ProjectService};
use crate::reporting::ReportingService;
use crate::tarball::{self, Archive, Limits};
use crate::users::{GuestRule, User, UserService};
use crate::{ApiError, AppContext, events};

pub const FORMAT: &str = "projects/v2";

/// How much of a project is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The report with the files it links to.
    Report,
    /// Every file, notes, comments and fieldwork as well.
    All,
    /// For an archive, which replaces the project: also its groups, the finish date and the
    /// values the design has no field for.
    Archive,
}

/// Largest fieldwork file accepted from an archive (as for uploads).
const MAX_FIELDWORK_FILE: usize = crate::files::MAX_UPLOAD_BYTES;

/// Keyed digest of a fieldwork item name (lookups and duplicate checks without opening the
/// sealed names), shared by the import and the fieldwork service. Names are compared ignoring
/// case, as the import's renaming does (`scan.xml` and `Scan.xml` collide).
pub fn fieldwork_name_digest(ctx: &AppContext, name: &str) -> Vec<u8> {
    static LABEL: &[u8] = b"axiom fieldwork item name";
    let key = axiom_crypto::hash::hmac_sha3_256(ctx.settings.secret_key.as_bytes(), LABEL);
    axiom_crypto::hash::hmac_sha3_256(&key, name.to_lowercase().as_bytes())
}

// ---------------------------------------------------------------------------------------
// export
// ---------------------------------------------------------------------------------------

/// Exports projects the caller can see; `all` adds notes, comments, fieldwork and every file.
pub async fn export(
    ctx: &AppContext,
    caller: &Caller,
    ids: &[Uuid],
    all: bool,
) -> Result<Vec<u8>, ApiError> {
    let mut w = ArchiveWriter::default();
    for id in ids {
        let p = ProjectService::get_visible(ctx, caller, *id).await?;
        let scope = if all { Scope::All } else { Scope::Report };
        let obj = project_object(ctx, &mut w, &p, scope).await?;
        w.add_json(p.id(), &obj);
    }
    w.finish()
}

fn user_ref(users: &HashMap<Uuid, User>, id: Option<Uuid>) -> Value {
    id.and_then(|u| users.get(&u))
        .map(User::short_json)
        .unwrap_or(Value::Null)
}

fn member_entry(u: &User, roles: &[String]) -> Value {
    json!({
        "id": u.id,
        "username": u.username,
        "name": u.name(),
        "email": u.email,
        "first_name": u.first_name,
        "middle_name": u.middle_name,
        "last_name": u.last_name,
        "title_before": u.title_before,
        "title_after": u.title_after,
        "phone": u.phone,
        "mobile": u.mobile,
        "roles": roles,
    })
}

/// The `projects/v2` object of a project; files go into `w`.
pub async fn project_object(
    ctx: &AppContext,
    w: &mut ArchiveWriter,
    p: &Project,
    scope: Scope,
) -> Result<Value, ApiError> {
    let all = scope != Scope::Report;
    let pid = p.id();
    let design = DesignService::load(ctx, p.row.design_id).await?;
    let fields = design.fields();
    let design_obj = design_object(ctx, w, &design).await?;
    let sections = ReportingService::load_sections(ctx, pid).await?;
    let findings = ReportingService::load_findings(ctx, pid).await?;
    let members = ProjectService::members(ctx, &[pid])
        .await?
        .remove(&pid)
        .unwrap_or_default();

    let mut user_ids: Vec<Uuid> = sections.iter().filter_map(|s| s.row.assignee_id).collect();
    user_ids.extend(findings.iter().filter_map(|f| f.row.assignee_id));

    let mut report_data = Map::new();
    let mut sections_json = Vec::new();
    let mut referenced: Vec<String> = Vec::new();
    for def in &fields.report_sections {
        let Some(s) = sections.iter().find(|s| s.row.section_key == def.id) else {
            continue;
        };
        let data = fielddata::defined_only(&def.fields, &s.data);
        files::strings_of(&Value::Object(data.clone()), &mut referenced);
        for (k, v) in &data {
            report_data.insert(k.clone(), v.clone());
        }
        sections_json.push((s, data));
    }
    let mut findings_json = Vec::new();
    for f in &findings {
        let data = match scope {
            Scope::Archive => f.data.clone(),
            _ => fielddata::defined_only(&fields.finding_fields, &f.data),
        };
        files::strings_of(&Value::Object(data.clone()), &mut referenced);
        findings_json.push((f, data));
    }

    // Notes, comments and fieldwork only with "all".
    let nb = Notebook::Project(Box::new(p.clone()));
    let notes = if all {
        tree_order(NoteService::load_all(ctx, &nb).await?)
    } else {
        Vec::new()
    };
    user_ids.extend(notes.iter().filter_map(|n| n.row.assignee_id));
    let comments = if all {
        axiom_db::comments::list(&ctx.db.pool, pid, None, None).await?
    } else {
        Vec::new()
    };
    let comment_ids: Vec<Uuid> = comments.iter().map(|c| c.id).collect();
    let answers = axiom_db::comments::answers(&ctx.db.pool, &comment_ids).await?;
    user_ids.extend(comments.iter().filter_map(|c| c.author_id));
    user_ids.extend(answers.iter().filter_map(|a| a.author_id));
    let users = ProjectService::load_users(ctx, &user_ids).await?;

    let texts: Vec<&str> = referenced.iter().map(String::as_str).collect();
    let wanted: HashSet<Uuid> = files::referenced(ctx, Owner::project(pid), &texts)
        .await?
        .iter()
        .map(|f| f.row.id)
        .collect();
    let mut file_lists = Vec::new();
    for (kind, dir) in [(FileKind::Image, "images"), (FileKind::File, "files")] {
        let list: Vec<files::StoredFile> = files::list(ctx, Owner::project(pid), kind)
            .await?
            .into_iter()
            .filter(|f| all || wanted.contains(&f.row.id))
            .collect();
        file_lists.push(super::write_files(ctx, w, pid, dir, &list).await?);
    }
    let files_list = file_lists.pop().unwrap_or_default();
    let images_list = file_lists.pop().unwrap_or_default();

    let mut members_json: Vec<Value> = members
        .iter()
        .map(|m| member_entry(&m.user, &m.roles))
        .collect();
    if let Some(Value::Array(imported)) = p.extra.get("imported_members") {
        members_json.extend(imported.iter().filter(|m| m.is_object()).cloned());
    }

    let mut obj = json!({
        "format": FORMAT,
        "id": pid,
        "created": p.row.created,
        "updated": p.row.updated,
        "name": p.name,
        "language": p.row.language,
        "tags": p.row.tags,
        "override_finding_order": p.row.override_finding_order,
        "project_type": design_obj,
        "members": members_json,
        "report_data": report_data,
        "sections": sections_json.iter().map(|(s, data)| json!({
            "id": s.row.section_key,
            "created": s.row.created,
            "updated": s.row.updated,
            "assignee": user_ref(&users, s.row.assignee_id),
            "status": s.row.status,
            "data": data,
        })).collect::<Vec<_>>(),
        "findings": findings_json.iter().map(|(f, data)| json!({
            "id": f.row.id,
            "created": f.row.created,
            "updated": f.row.updated,
            "assignee": user_ref(&users, f.row.assignee_id),
            "status": f.row.status,
            "order": f.row.position,
            "template": f.row.template_id,
            "data": data,
        })).collect::<Vec<_>>(),
        "images": images_list,
        "files": files_list,
    });
    let m = obj.as_object_mut().expect("object");
    let mut notes_json = Vec::with_capacity(notes.len());
    for n in &notes {
        notes_json.push(NoteService::export_json(ctx, &nb, n, &users).await?);
    }
    m.insert("notes".into(), Value::Array(notes_json));
    let mut comments_json = Vec::with_capacity(comments.len());
    for c in &comments {
        let mut list = Vec::new();
        for a in answers.iter().filter(|a| a.comment_id == c.id) {
            list.push(json!({
                "id": a.id,
                "created": a.created,
                "updated": a.updated,
                "user": user_ref(&users, a.author_id),
                "text": ctx.cipher.dec_str(&a.body)?,
            }));
        }
        comments_json.push(json!({
            "id": c.id,
            "created": c.created,
            "updated": c.updated,
            "user": user_ref(&users, c.author_id),
            "path": c.field_path,
            "text_range": c.text_range,
            "text_original": c.quoted.as_ref().map(|q| ctx.cipher.dec_str(q)).transpose()?,
            "text": ctx.cipher.dec_str(&c.body)?,
            // AXIOM extension: resolved comments stay resolved.
            "status": c.status,
            "answers": list,
        }));
    }
    m.insert("comments".into(), Value::Array(comments_json));
    if all {
        m.insert("fieldwork".into(), fieldwork_export(ctx, w, pid).await?);
    }
    if scope == Scope::Archive {
        if let (Some(Value::Object(data)), Some(Value::Object(kept))) =
            (m.get_mut("report_data"), p.extra.get("report_extra"))
        {
            for (k, v) in kept {
                data.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        m.insert(
            ONLY_ARCHIVED.into(),
            archive_object(ctx, p, &members).await?,
        );
    }
    Ok(obj)
}

/// Key of [`archive_object`] in the project object.
const ONLY_ARCHIVED: &str = "axiom_archive";

async fn archive_object(
    ctx: &AppContext,
    p: &Project,
    members: &[Member],
) -> Result<Value, ApiError> {
    let groups = axiom_db::projects::groups(&ctx.db.pool, &[p.id()]).await?;
    // Accounts that are members through a group only, with their groups.
    let through_groups: Map<String, Value> = members
        .iter()
        .filter(|m| !m.direct)
        .map(|m| (m.user.id.to_string(), json!(m.via_groups)))
        .collect();
    Ok(json!({
        "finished": p.row.finished,
        "replaced_values": p.extra.get(fielddata::REPLACED),
        "groups": groups.iter()
            .map(|g| json!({"id": g.group_id, "name": g.name, "roles": g.roles}))
            .collect::<Vec<_>>(),
        "through_groups": through_groups,
    }))
}

async fn fieldwork_export(
    ctx: &AppContext,
    w: &mut ArchiveWriter,
    pid: Uuid,
) -> Result<Value, ApiError> {
    let rows = axiom_db::fieldwork::list(&ctx.db.pool, pid).await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        if let Some(key) = &r.storage_key {
            let data = ctx.storages.files.get(key).await.map_err(|e| {
                ApiError::internal(format!("fieldwork file {} cannot be read: {e}", r.id))
            })?;
            w.add_file(&format!("{pid}-fieldwork/{}", r.id), &data);
        }
        out.push(json!({
            "id": r.id,
            "parent": r.parent_id,
            "kind": r.kind,
            "name": ctx.cipher.dec_str(&r.name)?,
            "size": r.size,
            "created": r.created,
        }));
    }
    Ok(Value::Array(out))
}

// ---------------------------------------------------------------------------------------
// import
// ---------------------------------------------------------------------------------------

/// A project read from an archive and checked, not stored yet.
struct ParsedProject {
    key: String,
    name: String,
    language: String,
    tags: Vec<String>,
    override_finding_order: bool,
    design: ParsedDesign,
    design_fields: DesignFields,
    /// Report field values: `report_data` with each section's `data` written over it.
    report_data: Map<String, Value>,
    sections: Vec<Value>,
    findings: Vec<Value>,
    notes: Vec<Value>,
    comments: Vec<Value>,
    members: Vec<Value>,
    images: Vec<(String, Vec<u8>)>,
    files: Vec<(String, Vec<u8>)>,
    /// `(item, content)`; folders have no content.
    fieldwork: Vec<(Value, Option<Vec<u8>>)>,
    /// What only archives have ([`archive_object`]).
    archived: Value,
}

fn parse(
    ctx: &AppContext,
    archive: &Archive,
    key: &str,
    obj: &Value,
) -> Result<ParsedProject, ApiError> {
    let name: String = str_of(obj, "name")
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or("Imported project")
        .chars()
        .take(255)
        .collect();
    let Some(pt) = obj.get("project_type").filter(|v| v.is_object()) else {
        return Err(bad(format!(
            "The project \"{name}\" has no design (project_type)."
        )));
    };
    let design_key = str_of(pt, "id").unwrap_or(key).to_string();
    let design = design_io::parse_design(ctx, archive, &design_key, pt)?;
    let design_fields =
        axiom_fields::DesignFields::from_design_json(&Value::Object(design.body.clone()))
            .map_err(|_| bad(format!("The design of \"{name}\" cannot be read.")))?;

    let mut report_data = map_of(obj.get("report_data"));
    let sections: Vec<Value> = list_of(obj, "sections")
        .iter()
        .filter(|s| s.is_object())
        .cloned()
        .collect();
    for s in &sections {
        if let Some(Value::Object(d)) = s.get("data") {
            for (k, v) in d {
                report_data.insert(k.clone(), v.clone());
            }
        }
    }
    let objects_in = |k: &str| -> Vec<Value> {
        list_of(obj, k)
            .iter()
            .filter(|v| v.is_object())
            .cloned()
            .collect()
    };
    let members = if format_of(obj) == "projects/v1" {
        objects_in("pentesters")
    } else {
        objects_in("members")
    };
    let mut fieldwork = Vec::new();
    let contents = archive.files_of(key, "fieldwork");
    for item in objects_in("fieldwork") {
        let content = match str_of(&item, "kind") {
            Some("folder") => None,
            _ => {
                let id = str_of(&item, "id").unwrap_or_default();
                let data = contents.get(id).map(|d| d.to_vec()).unwrap_or_default();
                if data.len() > MAX_FIELDWORK_FILE {
                    return Err(bad("A fieldwork file in the archive is too large."));
                }
                Some(data)
            }
        };
        fieldwork.push((item, content));
    }
    for (list, what) in [
        ("findings", "finding"),
        ("notes", "note"),
        ("comments", "comment"),
    ] {
        check_ids(&objects_in(list), what)?;
    }
    Ok(ParsedProject {
        archived: obj.get(ONLY_ARCHIVED).cloned().unwrap_or_default(),
        key: key.to_string(),
        language: language_of(obj, &format!("The project \"{name}\""))?,
        tags: tags_of(obj),
        override_finding_order: obj
            .get("override_finding_order")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        design,
        design_fields,
        report_data,
        findings: objects_in("findings"),
        notes: objects_in("notes"),
        comments: objects_in("comments"),
        images: files_in(archive, key, "images", obj, "images"),
        files: files_in(archive, key, "files", obj, "files"),
        sections,
        members,
        fieldwork,
        name,
    })
}

/// Imports the projects of an archive. Returns the new projects.
pub async fn import(
    ctx: &AppContext,
    caller: &Caller,
    data: impl AsRef<[u8]> + Send + 'static,
    opts: &ImportOptions,
) -> Result<Vec<Project>, ApiError> {
    if !opts.restore {
        caller.require_guest_rule(ctx, GuestRule::ImportProjects)?;
    }
    let limits = if opts.restore {
        Limits::none()
    } else {
        Limits::of(ctx)
    };
    let archive = tarball::open(data, limits).await?;
    let entries = objects(&archive, "projects")?;
    let mut parsed = Vec::with_capacity(entries.len());
    for e in &entries {
        parsed.push(parse(ctx, &archive, e.key, e.obj)?);
    }
    let mut created: Vec<Project> = Vec::new();
    let mut uploaded = Uploaded::default();
    for p in parsed {
        let mut state = Written::default();
        match store(ctx, caller, &mut uploaded, &mut state, p, opts).await {
            Ok(project) => created.push(project),
            Err(e) => {
                uploaded.undo(ctx).await;
                discard(ctx, &state).await;
                for p in &created {
                    discard(
                        ctx,
                        &Written {
                            project: Some(p.id()),
                            design: Some(p.row.design_id),
                            fieldwork_keys: axiom_db::fieldwork::file_keys(&ctx.db.pool, p.id())
                                .await
                                .unwrap_or_default(),
                        },
                    )
                    .await;
                }
                return Err(e);
            }
        }
    }
    for p in &created {
        after_import(ctx, caller, p).await?;
    }
    Ok(created)
}

/// What a project import wrote so far (for removing it again).
#[derive(Default)]
struct Written {
    project: Option<Uuid>,
    design: Option<Uuid>,
    fieldwork_keys: Vec<String>,
}

async fn discard(ctx: &AppContext, w: &Written) {
    for key in &w.fieldwork_keys {
        let _ = ctx.storages.files.delete(key).await;
    }
    if let Some(pid) = w.project {
        let _ = files::delete_owner(ctx, Owner::project(pid)).await;
        if let Err(e) = axiom_db::projects::delete(&ctx.db.pool, pid).await {
            tracing::warn!("import clean-up: project {pid}: {e}");
        }
        let _ = axiom_db::history::delete_project(&ctx.db.pool, pid).await;
    }
    if let Some(did) = w.design {
        design_io::discard(ctx, &[did]).await;
    }
}

/// An account for an archive user reference (`{id, username}` object or id): by id, then
/// by username.
async fn find_user(ctx: &AppContext, v: &Value) -> Result<Option<User>, ApiError> {
    if let Some(id) = ref_id(Some(v))
        && let Some(u) = UserService::get(ctx, id).await?
    {
        return Ok(Some(u));
    }
    match str_of(v, "username")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(name) => UserService::by_username(ctx, name).await,
        None => Ok(None),
    }
}

/// Archive user references (ids and usernames) → member ids.
struct MemberMap {
    by_id: HashMap<Uuid, Uuid>,
    by_name: HashMap<String, Uuid>,
    ids: HashSet<Uuid>,
}

impl MemberMap {
    fn resolve(&self, v: Option<&Value>) -> Option<Uuid> {
        let v = v?;
        if let Some(id) = ref_id(Some(v))
            && let Some(m) = self.by_id.get(&id)
        {
            return Some(*m);
        }
        str_of(v, "username").and_then(|n| self.by_name.get(&n.to_lowercase()).copied())
    }
}

/// Sets values of `user` fields that are not members to `null` (recursively).
fn clear_foreign_users(fields: &[Field], data: &mut Map<String, Value>, members: &HashSet<Uuid>) {
    for f in fields {
        if let Some(v) = data.get_mut(&f.id) {
            clear_value(f, v, members);
        }
    }
}

fn clear_value(f: &Field, v: &mut Value, members: &HashSet<Uuid>) {
    match f.field_type {
        FieldType::User => {
            let keep = v
                .as_str()
                .and_then(|s| Uuid::parse_str(s).ok())
                .is_some_and(|u| members.contains(&u));
            if !keep && !v.is_null() {
                *v = Value::Null;
            }
        }
        FieldType::Object => {
            if let Value::Object(m) = v {
                clear_foreign_users(f.property_list(), m, members);
            }
        }
        FieldType::List => {
            if let (Some(item), Value::Array(a)) = (&f.items, v) {
                for x in a {
                    clear_value(item, x, members);
                }
            }
        }
        _ => {}
    }
}

fn default_roles() -> Vec<String> {
    crate::public_settings::project_member_roles()
        .iter()
        .filter(|r| r.get("default").and_then(Value::as_bool) == Some(true))
        .filter_map(|r| r.get("role").and_then(Value::as_str).map(str::to_string))
        .collect()
}

fn roles_of(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for r in list_of(v, "roles").iter().filter_map(Value::as_str) {
        let r = r.trim();
        if !r.is_empty() && !out.iter().any(|x| x == r) {
            out.push(r.to_string());
        }
    }
    out
}

/// Rewrites `findings.<old>.…` comment paths to the new finding ids.
fn comment_path(path: &str, findings: &HashMap<String, Uuid>) -> String {
    if let Some(rest) = path.strip_prefix("findings.") {
        let (id, tail) = rest.split_once('.').unwrap_or((rest, ""));
        if let Some(new) = findings.get(id) {
            return if tail.is_empty() {
                format!("findings.{new}")
            } else {
                format!("findings.{new}.{tail}")
            };
        }
    }
    path.to_string()
}

/// One unused name per folder: `name`, `name (2)`, …
fn free_fieldwork_name(
    used: &mut HashSet<(Option<Uuid>, String)>,
    parent: Option<Uuid>,
    name: &str,
) -> String {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.len() <= 10 => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    let mut candidate = name.to_string();
    let mut n = 2;
    while used.contains(&(parent, candidate.to_lowercase())) {
        candidate = format!("{stem} ({n}){ext}");
        n += 1;
    }
    used.insert((parent, candidate.to_lowercase()));
    candidate
}

fn clean_fieldwork_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "unnamed".into()
    } else {
        cleaned.chars().take(255).collect()
    }
}

/// Projects and personal notes share the live connections: an id is one or the other.
async fn is_free(ctx: &AppContext, id: Uuid) -> Result<bool, ApiError> {
    let project = axiom_db::projects::find_by_id(&ctx.db.pool, id).await?;
    Ok(project.is_none() && UserService::get(ctx, id).await?.is_none())
}

/// The groups of an archived project that still exist, with their roles.
async fn groups_of(
    ctx: &AppContext,
    archived: &Value,
) -> Result<Vec<(Uuid, Vec<String>)>, ApiError> {
    let mut out = Vec::new();
    for g in list_of(archived, "groups") {
        if let Some(id) = ref_id(Some(g))
            && axiom_db::groups::get(&ctx.db.pool, id).await?.is_some()
        {
            out.push((id, roles_of(g)));
        }
    }
    Ok(out)
}

async fn store(
    ctx: &AppContext,
    caller: &Caller,
    uploaded: &mut Uploaded,
    written: &mut Written,
    mut p: ParsedProject,
    opts: &ImportOptions,
) -> Result<Project, ApiError> {
    let pool = &ctx.db.pool;
    let pid = match Uuid::parse_str(&p.key) {
        Ok(id) if opts.keep_ids && is_free(ctx, id).await? => id,
        _ => Uuid::new_v4(),
    };
    let did = Uuid::new_v4();
    let by = Some(caller.id());

    // Files first (their names may change), then the references follow.
    uploaded
        .store(
            ctx,
            Owner::design(did),
            FileKind::Asset,
            std::mem::take(&mut p.design.assets),
            by,
        )
        .await?;
    let images = uploaded
        .store(
            ctx,
            Owner::project(pid),
            FileKind::Image,
            std::mem::take(&mut p.images),
            by,
        )
        .await?;
    let other = uploaded
        .store(
            ctx,
            Owner::project(pid),
            FileKind::File,
            std::mem::take(&mut p.files),
            by,
        )
        .await?;

    // Members: accounts by id, then username; the rest is kept as imported members.
    let mut direct: Vec<(Uuid, Vec<String>)> = Vec::new();
    let mut imported_members: Vec<Value> = Vec::new();
    let mut map = MemberMap {
        by_id: HashMap::new(),
        by_name: HashMap::new(),
        ids: HashSet::new(),
    };
    let archived = if opts.restore {
        std::mem::take(&mut p.archived)
    } else {
        Value::Null
    };
    let groups = groups_of(ctx, &archived).await?;
    for m in &p.members {
        let through: Vec<Uuid> = ref_id(Some(m))
            .and_then(|id| {
                archived
                    .get("through_groups")?
                    .get(id.to_string())?
                    .as_array()
            })
            .map(|ids| ids.iter().filter_map(|g| ref_id(Some(g))).collect())
            .unwrap_or_default();
        // Whether somebody is still in the group is for the group to say.
        if groups.iter().any(|(id, _)| through.contains(id)) {
            continue;
        }
        match find_user(ctx, m).await? {
            Some(u) => {
                if let Some(old) = ref_id(Some(m)) {
                    map.by_id.insert(old, u.id);
                }
                map.by_id.insert(u.id, u.id);
                if let Some(n) = str_of(m, "username") {
                    map.by_name.insert(n.to_lowercase(), u.id);
                }
                map.by_name.insert(u.username.to_lowercase(), u.id);
                if !direct.iter().any(|(id, _)| *id == u.id) {
                    direct.push((u.id, roles_of(m)));
                }
            }
            None => imported_members.push(m.clone()),
        }
    }
    if !opts.restore && !direct.iter().any(|(id, _)| *id == caller.id()) {
        direct.push((caller.id(), default_roles()));
        map.by_id.insert(caller.id(), caller.id());
        map.by_name
            .insert(caller.user.username.to_lowercase(), caller.id());
    }
    map.ids = direct.iter().map(|(id, _)| *id).collect();
    let group_ids: Vec<Uuid> = groups.iter().map(|(id, _)| *id).collect();
    for (_, user) in axiom_db::groups::members(pool, &group_ids).await? {
        map.by_id.insert(user, user);
        map.ids.insert(user);
    }
    // Who wrote a comment is known also when they left the project before it was archived.
    let mut authors = map.by_id.clone();
    if opts.restore {
        let ids: Vec<Uuid> = p
            .comments
            .iter()
            .flat_map(|c| std::iter::once(c).chain(list_of(c, "answers")))
            .filter_map(|c| ref_id(c.get("user")))
            .collect();
        let known = ProjectService::load_users(ctx, &ids).await?;
        authors.extend(known.into_keys().map(|id| (id, id)));
    }
    let author = |v: Option<&Value>| {
        ref_id(v)
            .and_then(|id| authors.get(&id).copied())
            .or_else(|| map.resolve(v))
    };

    // Report data per section; values of fields the design does not define are kept.
    let links = crate::notes_io::renames(images, other, FileKind::Image);
    let fields = &p.design_fields;
    let mut extra = Map::new();
    // By the ids of the archive, until the findings have theirs.
    let mut replaced = Map::new();
    if let Some(Value::Object(kept)) = archived.get(fielddata::REPLACED) {
        replaced.insert(fielddata::REPLACED.into(), Value::Object(kept.clone()));
    }
    let mut merged = Value::Object(std::mem::take(&mut p.report_data));
    rewrite_refs(&mut merged, &links);
    let all: Vec<Field> = fields
        .report_sections
        .iter()
        .flat_map(|s| s.fields.iter().cloned())
        .collect();
    let mut kept = fielddata::take_kept(&mut replaced, "report");
    let mut merged = fielddata::migrate(&all, &map_of(Some(&merged)), &mut kept);
    fielddata::put_kept(&mut extra, "report", kept);
    clear_foreign_users(&all, &mut merged, &map.ids);
    let section_data: Vec<(String, Map<String, Value>)> = fields
        .report_sections
        .iter()
        .map(|def| {
            (
                def.id.clone(),
                fielddata::take_defined(&def.fields, &mut merged),
            )
        })
        .collect();
    if !merged.is_empty() {
        extra.insert("report_extra".into(), Value::Object(merged));
    }
    if !imported_members.is_empty() {
        extra.insert("imported_members".into(), Value::Array(imported_members));
    }

    // Project and its design copy in one transaction.
    let meta = PreparedDesign {
        scope: "project".into(),
        status: p.design.status.clone(),
        language: p.design.language.clone(),
        name: p.design.name.clone(),
        tags: p.design.tags.clone(),
        owner_id: None,
        project_id: Some(pid),
        source: "imported_dependency".into(),
    };
    let sealed_name = ctx.cipher.enc_str(&p.name)?;
    let mut tx = pool.begin().await.map_err(axiom_db::DbError::from)?;
    DesignService::insert_prepared(ctx, &mut *tx, did, &meta, &p.design.body).await?;
    // `extra` may still get `replaced_values` from findings; written at the end.
    axiom_db::projects::insert(
        &mut *tx,
        pid,
        &axiom_db::projects::ProjectWrite {
            name: &sealed_name,
            design_id: did,
            language: &p.language,
            tags: &p.tags,
            readonly: false,
            finished: None,
            override_finding_order: p.override_finding_order,
            copy_of_id: None,
            extra: None,
            source: "imported",
        },
    )
    .await?;
    tx.commit().await.map_err(axiom_db::DbError::from)?;
    written.project = Some(pid);
    written.design = Some(did);

    axiom_db::projects::set_members(pool, pid, &direct).await?;
    axiom_db::projects::set_groups(pool, pid, &groups).await?;

    // Sections.
    for (key, data) in section_data {
        let info = p.sections.iter().find(|s| str_of(s, "id") == Some(&key));
        let status = info
            .map(|s| super::status_of(ctx, s))
            .unwrap_or_else(|| "in-progress".into());
        let assignee = info.and_then(|s| map.resolve(s.get("assignee")));
        let sealed = ctx.cipher.enc_json(&Value::Object(data))?;
        axiom_db::sections::upsert(pool, pid, &key, &status, assignee, &sealed).await?;
    }

    // Findings keep their ids when free.
    let wanted: Vec<&str> = p.findings.iter().filter_map(|f| str_of(f, "id")).collect();
    let taken = axiom_db::findings::taken_ids(pool, &parse_ids(wanted.iter().copied())).await?;
    let finding_ids = assign_ids(wanted.iter().copied(), &taken);
    for f in &p.findings {
        let id = match str_of(f, "id").and_then(|k| finding_ids.get(k)) {
            Some(id) => *id,
            None => Uuid::new_v4(),
        };
        let mut data = Value::Object(map_of(f.get("data")));
        rewrite_refs(&mut data, &links);
        let old = str_of(f, "id").unwrap_or_default();
        let mut kept = fielddata::take_kept(&mut replaced, old);
        let mut data = fielddata::migrate(&fields.finding_fields, &map_of(Some(&data)), &mut kept);
        fielddata::put_kept(&mut extra, &id.to_string(), kept);
        clear_foreign_users(&fields.finding_fields, &mut data, &map.ids);
        let template = match ref_id(f.get("template")) {
            Some(t) if axiom_db::templates::get(pool, t).await?.is_some() => Some(t),
            _ => None,
        };
        let sealed = ctx.cipher.enc_json(&Value::Object(data))?;
        let status = super::status_of(ctx, f);
        axiom_db::findings::insert(
            pool,
            &axiom_db::findings::NewFinding {
                id,
                project_id: pid,
                status: &status,
                assignee_id: map.resolve(f.get("assignee")),
                template_id: template,
                position: f
                    .get("order")
                    .and_then(Value::as_i64)
                    .and_then(|o| i32::try_from(o).ok()),
                data: &sealed,
                created: time_of(f, "created"),
            },
        )
        .await?;
    }

    if !extra.is_empty() {
        let row = axiom_db::projects::find_by_id(pool, pid)
            .await?
            .ok_or_else(ApiError::not_found)?;
        let sealed_extra = ctx.cipher.enc_json(&Value::Object(extra))?;
        axiom_db::projects::update(
            pool,
            pid,
            &axiom_db::projects::ProjectWrite {
                name: &row.name,
                design_id: row.design_id,
                language: &row.language,
                tags: &row.tags,
                readonly: row.readonly,
                finished: row.finished,
                override_finding_order: row.override_finding_order,
                copy_of_id: row.copy_of_id,
                extra: Some(&sealed_extra),
                source: &row.source,
            },
        )
        .await?;
    }
    let project = ProjectService::load(ctx, pid).await?;

    // Notes keep their ids when free; the tree and the order follow the archive.
    if !p.notes.is_empty() {
        let wanted: Vec<&str> = p.notes.iter().filter_map(|n| str_of(n, "id")).collect();
        let taken = axiom_db::notes::taken_ids(pool, &parse_ids(wanted.iter().copied())).await?;
        let ids = assign_ids(wanted.iter().copied(), &taken);
        let mut list: Vec<NewNote> = Vec::with_capacity(p.notes.len());
        for n in &p.notes {
            let Some(id) = str_of(n, "id").and_then(|k| ids.get(k)) else {
                continue;
            };
            let drawing =
                (str_of(n, "type") == Some("excalidraw")).then(|| match n.get("excalidraw_data") {
                    Some(Value::Object(m)) => Value::Object(m.clone()),
                    _ => json!({"elements": []}),
                });
            list.push(NewNote {
                id: *id,
                parent: str_of(n, "parent").and_then(|k| ids.get(k)).copied(),
                order: n
                    .get("order")
                    .and_then(Value::as_f64)
                    .map(|o| o as i32)
                    .unwrap_or(1),
                title: str_of(n, "title")
                    .unwrap_or_default()
                    .chars()
                    .take(255)
                    .collect(),
                text: links.apply(str_of(n, "text").unwrap_or_default()),
                checked: n.get("checked").and_then(Value::as_bool),
                icon_emoji: str_of(n, "icon_emoji")
                    .filter(|e| !e.is_empty())
                    .map(|e| e.chars().take(32).collect()),
                assignee: map.resolve(n.get("assignee")),
                drawing,
            });
        }
        // Top-level notes in archive order (`insert_many` numbers them 1, 2, …).
        list.sort_by_key(|n| if n.parent.is_none() { n.order } else { 0 });
        let nb = Notebook::Project(Box::new(project.clone()));
        NoteService::insert_many(ctx, &nb, &Actor::User(caller), parents_first(list)).await?;
    }

    // Comments and answers keep their ids when free; finding paths follow the findings.
    if !p.comments.is_empty() {
        let mut wanted: Vec<&str> = p.comments.iter().filter_map(|c| str_of(c, "id")).collect();
        for c in &p.comments {
            wanted.extend(list_of(c, "answers").iter().filter_map(|a| str_of(a, "id")));
        }
        let taken = axiom_db::comments::taken_ids(pool, &parse_ids(wanted.iter().copied())).await?;
        let ids = assign_ids(wanted.iter().copied(), &taken);
        for c in &p.comments {
            let id = str_of(c, "id")
                .and_then(|k| ids.get(k))
                .copied()
                .unwrap_or_else(Uuid::new_v4);
            let Some(path) = str_of(c, "path") else {
                continue;
            };
            let path = comment_path(path, &finding_ids);
            let range = match c.get("text_range") {
                Some(Value::Object(r))
                    if r.get("from").is_some_and(Value::is_u64)
                        && r.get("to").is_some_and(Value::is_u64) =>
                {
                    Some(json!({"from": r["from"], "to": r["to"]}))
                }
                _ => None,
            };
            let quoted = str_of(c, "text_original")
                .map(|t| ctx.cipher.enc_str(t))
                .transpose()?;
            let body = ctx.cipher.enc_str(str_of(c, "text").unwrap_or_default())?;
            let status = match str_of(c, "status") {
                Some("resolved") => "resolved",
                _ => "open",
            };
            axiom_db::comments::insert(
                pool,
                &axiom_db::comments::NewComment {
                    id,
                    project_id: pid,
                    author_id: author(c.get("user")),
                    field_path: &path,
                    status,
                    text_range: range.as_ref(),
                    quoted: quoted.as_deref(),
                    body: &body,
                    created: time_of(c, "created"),
                },
            )
            .await?;
            for a in list_of(c, "answers") {
                let aid = str_of(a, "id")
                    .and_then(|k| ids.get(k))
                    .copied()
                    .unwrap_or_else(Uuid::new_v4);
                let body = ctx.cipher.enc_str(str_of(a, "text").unwrap_or_default())?;
                axiom_db::comments::insert_answer(
                    pool,
                    aid,
                    id,
                    author(a.get("user")),
                    &body,
                    time_of(a, "created"),
                )
                .await?;
            }
        }
    }

    // Fieldwork: folders before their contents.
    if !p.fieldwork.is_empty() {
        import_fieldwork(ctx, caller, written, pid, std::mem::take(&mut p.fieldwork)).await?;
    }
    if !opts.restore {
        return Ok(project);
    }
    // It was finished when it was archived.
    let finished = time_of(&archived, "finished").unwrap_or_else(chrono::Utc::now);
    axiom_db::projects::finish(pool, pid, finished).await?;
    ProjectService::load(ctx, pid).await
}

async fn import_fieldwork(
    ctx: &AppContext,
    caller: &Caller,
    written: &mut Written,
    pid: Uuid,
    items: Vec<(Value, Option<Vec<u8>>)>,
) -> Result<(), ApiError> {
    let known: HashSet<String> = items
        .iter()
        .filter(|(i, _)| str_of(i, "kind") == Some("folder"))
        .filter_map(|(i, _)| str_of(i, "id").map(str::to_string))
        .collect();
    let mut new_ids: HashMap<String, Uuid> = HashMap::new();
    let mut used: HashSet<(Option<Uuid>, String)> = HashSet::new();
    let mut rest = items;
    // Parents first; items whose parent never appears go to the top level.
    while !rest.is_empty() {
        let before = rest.len();
        let (ready, later): (Vec<_>, Vec<_>) =
            rest.into_iter()
                .partition(|(i, _)| match str_of(i, "parent") {
                    None => true,
                    Some(p) => !known.contains(p) || new_ids.contains_key(p),
                });
        rest = later;
        let stuck = ready.is_empty() && rest.len() == before;
        let batch = if stuck {
            std::mem::take(&mut rest)
        } else {
            ready
        };
        for (item, content) in batch {
            let parent = if stuck {
                None
            } else {
                str_of(&item, "parent")
                    .and_then(|p| new_ids.get(p))
                    .copied()
            };
            let name = free_fieldwork_name(
                &mut used,
                parent,
                &clean_fieldwork_name(str_of(&item, "name").unwrap_or("unnamed")),
            );
            let (kind, key, size) = match content {
                None => ("folder", None, 0i64),
                Some(data) => {
                    let key = axiom_storage::Storage::new_key();
                    ctx.storages
                        .files
                        .put(&key, &data)
                        .await
                        .map_err(ApiError::internal)?;
                    written.fieldwork_keys.push(key.clone());
                    ("file", Some(key), data.len() as i64)
                }
            };
            let sealed = ctx.cipher.enc_str(&name)?;
            let row = axiom_db::fieldwork::insert(
                &ctx.db.pool,
                &axiom_db::fieldwork::NewItem {
                    project_id: pid,
                    parent_id: parent,
                    kind,
                    name: &sealed,
                    name_hash: &fieldwork_name_digest(ctx, &name),
                    file: key.as_deref(),
                    size,
                    created_by_id: Some(caller.id()),
                },
            )
            .await?;
            if let Some(old) = str_of(&item, "id") {
                new_ids.insert(old.to_string(), row.id);
            }
        }
    }
    Ok(())
}

/// History, search and events for an imported project (after every part is stored).
async fn after_import(ctx: &AppContext, caller: &Caller, p: &Project) -> Result<(), ApiError> {
    history::record(
        ctx,
        HistoryEvent {
            kind: HistoryKind::Created,
            object: HistoryObject::Project,
            object_id: p.id().to_string(),
            project_id: Some(p.id()),
            user_id: Some(caller.id()),
            snapshot: json!({"name": p.name, "tags": p.row.tags, "language": p.row.language,
                              "project_type": p.row.design_id, "readonly": p.row.readonly}),
        },
    )
    .await;
    let design = DesignService::load(ctx, p.row.design_id).await?;
    let content = ReportingService::content(ctx, p, &design).await?;
    for (object, list) in [
        (HistoryObject::Section, &content.sections),
        (HistoryObject::Finding, &content.findings),
    ] {
        for item in list {
            history::record(
                ctx,
                HistoryEvent {
                    kind: HistoryKind::Created,
                    object,
                    object_id: item["id"].as_str().unwrap_or_default().to_string(),
                    project_id: Some(p.id()),
                    user_id: Some(caller.id()),
                    snapshot: item.clone(),
                },
            )
            .await;
        }
    }
    let added: Vec<Uuid> = ProjectService::member_ids(ctx, p.id()).await?;
    ProjectService::after_membership_change(ctx, caller, p, &added, &[]).await?;
    events::emit(
        ctx,
        "project.created",
        Some(p.id()),
        None,
        Some(caller.id()),
        json!({"imported": true}),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comment_paths_follow_findings() {
        let ids = HashMap::from([(
            "old".to_string(),
            Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap(),
        )]);
        assert_eq!(
            comment_path("findings.old.data.description", &ids),
            "findings.00000000-0000-4000-8000-000000000001.data.description"
        );
        assert_eq!(
            comment_path("sections.scope.data.x", &ids),
            "sections.scope.data.x"
        );
        assert_eq!(
            comment_path("findings.other.data.x", &ids),
            "findings.other.data.x"
        );
    }

    #[test]
    fn foreign_users_are_cleared() {
        let member = Uuid::new_v4();
        let fields = vec![
            Field::new("owner", FieldType::User, "Owner"),
            Field::list(
                "people",
                "People",
                Field::new("", FieldType::User, "Person"),
            ),
        ];
        let mut data = json!({"owner": Uuid::new_v4().to_string(),
                              "people": [member.to_string(), "x"]})
        .as_object()
        .unwrap()
        .clone();
        clear_foreign_users(&fields, &mut data, &HashSet::from([member]));
        assert_eq!(data["owner"], Value::Null);
        assert_eq!(data["people"], json!([member.to_string(), null]));
    }

    #[test]
    fn fieldwork_names_are_unique_per_folder() {
        let mut used = HashSet::new();
        assert_eq!(free_fieldwork_name(&mut used, None, "a.xml"), "a.xml");
        assert_eq!(free_fieldwork_name(&mut used, None, "A.xml"), "A (2).xml");
        assert_eq!(
            free_fieldwork_name(&mut used, Some(Uuid::nil()), "a.xml"),
            "a.xml"
        );
        assert_eq!(clean_fieldwork_name("../x/y"), "..xy");
        assert_eq!(clean_fieldwork_name(".."), "unnamed");
    }
}
