//! Finding templates: `templates/v2` export (with images), `templates/v1|v2` import.

use std::collections::HashMap;

use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{
    ArchiveWriter, ImportOptions, Uploaded, bad, files_in, format_of, list_of, objects,
    rewrite_refs, status_of, str_of, tags_of, write_files,
};
use crate::access::Caller;
use crate::files::{self, FileKind, Owner};
use crate::tarball::{self, Limits};
use crate::templates::{ImportedTranslation, Template, TemplateService};
use crate::{ApiError, AppContext};

pub const FORMAT: &str = "templates/v2";

/// Exports templates (every signed-in user reads templates).
pub async fn export(ctx: &AppContext, ids: &[Uuid]) -> Result<Vec<u8>, ApiError> {
    let mut w = ArchiveWriter::start();
    for id in ids {
        let t = TemplateService::load(ctx, *id).await?;
        let images = files::list(ctx, Owner::template(t.id()), FileKind::Image).await?;
        let images = write_files(ctx, &mut w, t.id(), "images", &images).await?;
        let translations: Vec<Value> = t
            .translations
            .iter()
            .map(|tr| {
                json!({
                    "id": tr.row.id,
                    "created": tr.row.created,
                    "updated": tr.row.updated,
                    "language": tr.row.language,
                    "is_main": tr.row.is_main,
                    "status": tr.row.status,
                    "data": tr.data,
                })
            })
            .collect();
        w.add_json(
            t.id(),
            json!({
                "format": FORMAT,
                "id": t.id(),
                "created": t.row.created,
                "updated": t.row.updated,
                "tags": t.row.tags,
                "translations": translations,
                "images": images,
            }),
        )
        .await;
    }
    w.finish().await
}

struct ParsedTemplate {
    key: String,
    tags: Vec<String>,
    translations: Vec<ImportedTranslation>,
    images: Vec<(String, Vec<u8>)>,
}

fn translation(ctx: &AppContext, v: &Value, n: usize) -> Result<ImportedTranslation, ApiError> {
    let language = match str_of(v, "language") {
        Some(code) if crate::languages::is_known(code) => code.to_string(),
        Some(code) => {
            return Err(bad(format!(
                "Template {n}: the language \"{code}\" is not offered on this instance."
            )));
        }
        None => "en-US".into(),
    };
    let data = match v.get("data") {
        Some(Value::Object(m)) => m.clone(),
        None | Some(Value::Null) => Map::new(),
        Some(_) => return Err(bad(format!("Template {n}: data must be an object."))),
    };
    Ok(ImportedTranslation {
        language,
        is_main: v.get("is_main").and_then(Value::as_bool).unwrap_or(false),
        status: status_of(ctx, v),
        data,
    })
}

fn parse(
    ctx: &AppContext,
    archive: &crate::tarball::Archive,
    key: &str,
    obj: &Value,
    n: usize,
) -> Result<ParsedTemplate, ApiError> {
    let mut translations = if format_of(obj) == "templates/v1" {
        let mut t = translation(ctx, obj, n)?;
        t.is_main = true;
        vec![t]
    } else {
        list_of(obj, "translations")
            .iter()
            .map(|t| translation(ctx, t, n))
            .collect::<Result<Vec<_>, _>>()?
    };
    if translations.is_empty() {
        return Err(bad(format!("Template {n} has no translations.")));
    }
    let mut seen: Vec<&str> = Vec::new();
    for t in &translations {
        if seen.contains(&t.language.as_str()) {
            return Err(bad(format!(
                "Template {n} has two translations in {}.",
                t.language
            )));
        }
        seen.push(&t.language);
    }
    // Exactly one main translation: the first one marked, else the first one.
    let main = translations.iter().position(|t| t.is_main).unwrap_or(0);
    for (i, t) in translations.iter_mut().enumerate() {
        t.is_main = i == main;
    }
    if !translations[main]
        .data
        .get("title")
        .and_then(Value::as_str)
        .is_some_and(|t| !t.trim().is_empty())
    {
        return Err(bad(format!(
            "Template {n}: the main translation has no title."
        )));
    }
    Ok(ParsedTemplate {
        key: key.to_string(),
        tags: tags_of(obj),
        images: files_in(archive, key, "images", obj, "images"),
        translations,
    })
}

/// Removes templates written by a failed import.
async fn discard(ctx: &AppContext, ids: &[Uuid]) {
    for id in ids {
        if let Err(e) = axiom_db::templates::delete(&ctx.db.pool, *id).await {
            tracing::warn!("import clean-up: template {id}: {e}");
        }
        let _ = files::delete_owner(ctx, Owner::template(*id)).await;
    }
}

/// Imports the templates of an archive (template editors). Returns the new templates.
pub async fn import(
    ctx: &AppContext,
    caller: &Caller,
    data: impl AsRef<[u8]> + Send + 'static,
    opts: &ImportOptions,
) -> Result<Vec<Template>, ApiError> {
    if !caller.is_template_editor() {
        return Err(ApiError::denied());
    }
    let mut archive = tarball::open(data, Limits::of(ctx)).await?;
    archive.normalize_line_breaks();
    let entries = objects(&archive, "templates")?;
    let mut parsed = Vec::with_capacity(entries.len());
    for (i, e) in entries.iter().enumerate() {
        parsed.push(parse(ctx, &archive, e.key, e.obj, i + 1)?);
    }
    let mut created: Vec<Template> = Vec::new();
    let mut uploaded = Uploaded::default();
    for p in parsed {
        let id = match Uuid::parse_str(&p.key) {
            Ok(id)
                if opts.keep_ids && axiom_db::templates::get(&ctx.db.pool, id).await?.is_none() =>
            {
                id
            }
            _ => Uuid::new_v4(),
        };
        match store(ctx, caller, &mut uploaded, id, p).await {
            Ok(t) => created.push(t),
            Err(e) => {
                uploaded.undo(ctx).await;
                let mut ids: Vec<Uuid> = created.iter().map(Template::id).collect();
                ids.push(id);
                discard(ctx, &ids).await;
                return Err(e);
            }
        }
    }
    Ok(created)
}

async fn store(
    ctx: &AppContext,
    caller: &Caller,
    uploaded: &mut Uploaded,
    id: Uuid,
    mut p: ParsedTemplate,
) -> Result<Template, ApiError> {
    let names = uploaded
        .store(
            ctx,
            Owner::template(id),
            FileKind::Image,
            std::mem::take(&mut p.images),
            Some(caller.id()),
        )
        .await?;
    let links = crate::notes_io::renames(names, HashMap::new(), FileKind::Image);
    for t in &mut p.translations {
        let mut v = Value::Object(std::mem::take(&mut t.data));
        rewrite_refs(&mut v, &links);
        if let Value::Object(m) = v {
            t.data = m;
        }
    }
    TemplateService::insert_imported(ctx, caller, id, &p.tags, p.translations).await
}
