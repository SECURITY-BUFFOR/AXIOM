//! Designs: `projecttypes/v2` export (with assets), `projecttypes/v1|v2` import.

use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{
    ArchiveWriter, Entry, ImportOptions, Uploaded, bad, files_in, flatten, language_of, list_of,
    objects, status_of, str_of, tags_of, write_files,
};
use crate::access::Caller;
use crate::design_defaults;
use crate::designs::{Design, DesignService, PreparedDesign, apply_body};
use crate::files::{self, FileKind, Owner};
use crate::tarball::{self, Archive, Limits};
use crate::{ApiError, AppContext};

pub const FORMAT: &str = "projecttypes/v2";

/// The `projecttypes/v2` object of a design; its assets are added to `w` under
/// `<id>-assets/`.
pub(crate) async fn design_object(
    ctx: &AppContext,
    w: &mut ArchiveWriter,
    d: &Design,
) -> Result<Value, ApiError> {
    let defs = d.fields().to_json();
    let assets = files::list(ctx, Owner::design(d.id()), FileKind::Asset).await?;
    let assets = write_files(ctx, w, d.id(), "assets", &assets).await?;
    let body = |key: &str, default: Value| d.body.get(key).cloned().unwrap_or(default);
    Ok(json!({
        "format": FORMAT,
        "id": d.id(),
        "created": d.row.created,
        "updated": d.row.updated,
        "name": d.row.name,
        "language": d.row.language,
        "status": d.row.status,
        "tags": d.row.tags,
        "report_sections": defs["report_sections"],
        "finding_fields": defs["finding_fields"],
        "finding_ordering": defs["finding_ordering"],
        "finding_grouping": defs["finding_grouping"],
        "default_notes": body("default_notes", json!([])),
        "report_template": body("report_template", json!("")),
        "report_styles": body("report_styles", json!("")),
        "report_preview_data": body("report_preview_data", json!({"report": {}, "findings": []})),
        "assets": assets,
    }))
}

/// Exports designs the caller can see (404 for any other id).
pub async fn export(ctx: &AppContext, caller: &Caller, ids: &[Uuid]) -> Result<Vec<u8>, ApiError> {
    let mut w = ArchiveWriter::start();
    for id in ids {
        let d = DesignService::get_readable(ctx, caller, *id).await?;
        let obj = design_object(ctx, &mut w, &d).await?;
        w.add_json(d.id(), obj).await;
    }
    w.finish().await
}

/// A design read from an archive, checked and ready to be stored.
pub(crate) struct ParsedDesign {
    /// Id in the archive (also the name of its assets folder).
    pub key: String,
    pub name: String,
    pub language: String,
    pub status: String,
    pub tags: Vec<String>,
    pub body: Map<String, Value>,
    pub assets: Vec<(String, Vec<u8>)>,
}

/// Reads and checks a `projecttypes/v1|v2` object: v1 field definitions become v2, the
/// definition is validated (errors name the archive), unknown keys are dropped.
pub(crate) fn parse_design(
    ctx: &AppContext,
    archive: &Archive,
    key: &str,
    obj: &Value,
) -> Result<ParsedDesign, ApiError> {
    let name: String = str_of(obj, "name")
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or("Imported design")
        .chars()
        .take(255)
        .collect();
    let fields = axiom_fields::parse_and_validate(obj).map_err(|e| {
        bad(format!(
            "The design \"{name}\" has invalid field definitions: {}",
            e.0.iter()
                .map(|x| format!("{}: {}", x.path, x.message))
                .collect::<Vec<_>>()
                .join("; ")
        ))
    })?;
    let mut input = Map::new();
    fields.write_into(&mut input);
    for (k, fallback) in [("report_template", json!("")), ("report_styles", json!(""))] {
        let v = match obj.get(k) {
            Some(Value::String(s)) => json!(s),
            _ => fallback,
        };
        input.insert(k.into(), v);
    }
    if let Some(Value::Object(p)) = obj.get("report_preview_data") {
        let mut p = p.clone();
        if p.get("report").is_some_and(|r| !r.is_object()) {
            p.insert("report".into(), json!({}));
        }
        if p.get("findings").is_some_and(|f| !f.is_array()) {
            p.insert("findings".into(), json!([]));
        }
        input.insert("report_preview_data".into(), Value::Object(p));
    }
    let notes: Vec<Value> = list_of(obj, "default_notes")
        .iter()
        .filter(|n| n.is_object())
        .cloned()
        .collect();
    input.insert("default_notes".into(), Value::Array(notes));
    let mut body = design_defaults::default_body();
    apply_body(&mut body, &input).map_err(|e| {
        bad(format!(
            "The design \"{name}\" cannot be read: {}",
            flatten(&e)
        ))
    })?;
    Ok(ParsedDesign {
        key: key.to_string(),
        language: language_of(obj, &format!("The design \"{name}\""))?,
        status: status_of(ctx, obj),
        tags: tags_of(obj),
        assets: files_in(archive, key, "assets", obj, "assets"),
        body,
        name,
    })
}

/// Removes designs written by a failed import (rows and assets).
pub(crate) async fn discard(ctx: &AppContext, ids: &[Uuid]) {
    for id in ids {
        if let Err(e) = axiom_db::designs::delete(&ctx.db.pool, *id).await {
            tracing::warn!("import clean-up: design {id}: {e}");
        }
        let _ = files::delete_owner(ctx, Owner::design(*id)).await;
    }
}

/// Imports the designs of an archive in `scope` (`global` or `private`; default: global for
/// designers, else private). Returns the new designs.
pub async fn import(
    ctx: &AppContext,
    caller: &Caller,
    data: impl AsRef<[u8]> + Send + 'static,
    scope: Option<&str>,
    opts: &ImportOptions,
) -> Result<Vec<Design>, ApiError> {
    let scope = match scope.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s.to_string(),
        None if caller.is_designer() => "global".into(),
        None => "private".into(),
    };
    DesignService::check_scope(ctx, caller, &scope)?;
    let mut archive = tarball::open(data, Limits::of(ctx)).await?;
    archive.normalize_line_breaks();
    let entries: Vec<Entry> = objects(&archive, "projecttypes")?;
    let mut parsed = Vec::with_capacity(entries.len());
    for e in &entries {
        parsed.push(parse_design(ctx, &archive, e.key, e.obj)?);
    }
    let mut created: Vec<Design> = Vec::new();
    let mut uploaded = Uploaded::default();
    for p in parsed {
        let id = choose_id(ctx, &p.key, opts).await?;
        let res = store(ctx, caller, &mut uploaded, id, &scope, p).await;
        match res {
            Ok(d) => created.push(d),
            Err(e) => {
                uploaded.undo(ctx).await;
                let mut ids: Vec<Uuid> = created.iter().map(Design::id).collect();
                ids.push(id);
                discard(ctx, &ids).await;
                return Err(e);
            }
        }
    }
    for d in &created {
        DesignService::record_created(ctx, caller, d).await;
    }
    Ok(created)
}

/// The archive's id when asked to keep it and free, otherwise a new one.
async fn choose_id(ctx: &AppContext, key: &str, opts: &ImportOptions) -> Result<Uuid, ApiError> {
    if opts.keep_ids
        && let Ok(id) = Uuid::parse_str(key)
        && axiom_db::designs::get(&ctx.db.pool, id).await?.is_none()
    {
        return Ok(id);
    }
    Ok(Uuid::new_v4())
}

async fn store(
    ctx: &AppContext,
    caller: &Caller,
    uploaded: &mut Uploaded,
    id: Uuid,
    scope: &str,
    p: ParsedDesign,
) -> Result<Design, ApiError> {
    uploaded
        .store(
            ctx,
            Owner::design(id),
            FileKind::Asset,
            p.assets,
            Some(caller.id()),
        )
        .await?;
    let meta = PreparedDesign {
        scope: scope.to_string(),
        status: p.status,
        language: p.language,
        name: p.name,
        tags: p.tags,
        owner_id: (scope == "private").then(|| caller.id()),
        project_id: None,
        source: "imported".into(),
    };
    DesignService::insert_prepared(ctx, &ctx.db.pool, id, &meta, &p.body).await
}
