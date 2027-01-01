//! Notebook export and import in the `notes/v1` format (spec S09):
//! `{format, id, notes: [{id, created, updated, type, title, text, checked, icon_emoji, order,
//! parent, excalidraw_data, assignee}], images: [{id, created, updated, name}], files: [...]}`
//! with the contents in `<id>-images/<name>` and `<id>-files/<name>`.
//!
//! Export writes a whole notebook or one note with everything below it (that note becomes a
//! top-level note), with the images and files the notes reference (all of the notebook's with
//! `all_files`). Import gives every note a new id, keeps the tree, uploads images and files
//! (names that are taken get a suffix and the references in the texts follow), and appends the
//! imported top-level notes after the existing ones. Notes can also be imported as default
//! notes of a design: images become design assets referenced as `/assets/name/…`.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use uuid::Uuid;

use crate::access::Caller;
use crate::designs::DesignService;
use crate::file_links::Renames;
use crate::files::{self, FileKind, StoredFile};
use crate::notes::{Actor, NewNote, NoteService, Notebook, parents_first, subtree_ids, tree_order};
use crate::projects::ProjectService;
use crate::tarball::{self, ArchiveWriter, Limits};
use crate::{ApiError, AppContext};

pub const FORMAT: &str = "notes/v1";

fn file_entry(f: &StoredFile) -> Value {
    json!({"id": f.row.id, "created": f.row.created, "updated": f.row.updated, "name": f.name})
}

/// Exports a notebook (or the subtree of `root`) as a `.tar.gz`.
pub async fn export(
    ctx: &AppContext,
    nb: &Notebook,
    root: Option<Uuid>,
    all_files: bool,
) -> Result<Vec<u8>, ApiError> {
    let mut notes = NoteService::load_all(ctx, nb).await?;
    if let Some(r) = root {
        let pairs: Vec<(Uuid, Option<Uuid>)> =
            notes.iter().map(|n| (n.id(), n.row.parent_id)).collect();
        if !pairs.iter().any(|(id, _)| *id == r) {
            return Err(ApiError::not_found());
        }
        let ids = subtree_ids(&pairs, r);
        notes.retain(|n| ids.contains(&n.id()));
    }
    let notes = tree_order(notes);
    let assignees: Vec<Uuid> = notes.iter().filter_map(|n| n.row.assignee_id).collect();
    let users = ProjectService::load_users(ctx, &assignees).await?;
    let mut list = Vec::with_capacity(notes.len());
    for n in &notes {
        let mut v = NoteService::export_json(ctx, nb, n, &users).await?;
        if Some(n.id()) == root {
            v["parent"] = Value::Null;
        }
        list.push(v);
    }
    let texts: Vec<&str> = notes.iter().map(|n| n.text.as_str()).collect();
    let referenced: HashSet<Uuid> = files::referenced(ctx, nb.files_owner(), &texts)
        .await?
        .iter()
        .map(|f| f.row.id)
        .collect();
    let id = Uuid::new_v4();
    let mut w = ArchiveWriter::start();
    let mut lists = HashMap::new();
    for (kind, dir) in [(FileKind::Image, "images"), (FileKind::File, "files")] {
        let mut entries = Vec::new();
        for f in files::list(ctx, nb.files_owner(), kind).await? {
            if !all_files && !referenced.contains(&f.row.id) {
                continue;
            }
            let data = files::content(ctx, &f).await?;
            w.add_file(&format!("{id}-{dir}/{}", f.name), data).await;
            entries.push(file_entry(&f));
        }
        lists.insert(dir, entries);
    }
    w.add_json(
        id,
        json!({
            "format": FORMAT,
            "id": id,
            "notes": list,
            "images": lists.remove("images").unwrap_or_default(),
            "files": lists.remove("files").unwrap_or_default(),
        }),
    )
    .await;
    w.finish().await
}

/// Notes and files of an archive.
struct Parsed {
    notes: Vec<Value>,
    images: Vec<(String, Vec<u8>)>,
    files: Vec<(String, Vec<u8>)>,
}

async fn parse(
    ctx: &AppContext,
    data: impl AsRef<[u8]> + Send + 'static,
) -> Result<Parsed, ApiError> {
    let mut archive = tarball::open(data, Limits::of(ctx)).await?;
    archive.normalize_line_breaks();
    let mut out = Parsed {
        notes: Vec::new(),
        images: Vec::new(),
        files: Vec::new(),
    };
    for (id, obj) in &archive.objects {
        if obj.get("format").and_then(Value::as_str) != Some(FORMAT) {
            return Err(ApiError::field(
                "file",
                format!("Unsupported format (expected {FORMAT})."),
            ));
        }
        let Some(notes) = obj.get("notes").and_then(Value::as_array) else {
            return Err(ApiError::field("file", "The archive has no notes."));
        };
        out.notes.extend(notes.iter().cloned());
        for (dir, target) in [("images", &mut out.images), ("files", &mut out.files)] {
            let stored = archive.files_of(id, dir);
            let listed: Vec<String> = obj
                .get(dir)
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|f| f.get("name").and_then(Value::as_str).map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            // Files listed in the JSON first, then any other file of the directory.
            let mut names = listed;
            let mut extra: Vec<String> = stored
                .keys()
                .filter(|k| !names.contains(k))
                .cloned()
                .collect();
            extra.sort();
            names.extend(extra);
            for name in names {
                if let Some(data) = stored.get(&name) {
                    target.push((name, data.to_vec()));
                }
            }
        }
    }
    crate::import_export::check_ids(&out.notes, "note")?;
    Ok(out)
}

/// Uploads files under their names (numbered when taken); returns old name → new name. `done`
/// gets every stored file, also when a later one fails.
pub(crate) async fn upload_all(
    ctx: &AppContext,
    owner: files::Owner,
    kind: FileKind,
    items: Vec<(String, Vec<u8>)>,
    by: Option<Uuid>,
    done: &mut Vec<StoredFile>,
) -> Result<HashMap<String, String>, ApiError> {
    let mut names = HashMap::new();
    for (name, data) in items {
        let upload = files::Upload {
            name: Some(name.clone()),
            filename: Some(name.clone()),
            data,
        };
        let f = files::upload(ctx, owner, kind, upload, by).await?;
        names.insert(name, f.name.clone());
        done.push(f);
    }
    Ok(names)
}

pub(crate) async fn undo(ctx: &AppContext, owner: files::Owner, done: &[StoredFile]) {
    for f in done {
        let _ = files::delete(ctx, owner, f.kind(), f.row.id).await;
    }
}

fn assignee_of(v: &Value) -> Option<Uuid> {
    let s = match v.get("assignee") {
        Some(Value::String(s)) => Some(s.as_str()),
        Some(Value::Object(m)) => m.get("id").and_then(Value::as_str),
        _ => None,
    };
    s.and_then(|s| Uuid::parse_str(s).ok())
}

/// Links to the uploaded files: old name → new name, pictures as `image_kind`.
pub(crate) fn renames(
    images: HashMap<String, String>,
    other: HashMap<String, String>,
    image_kind: FileKind,
) -> Renames {
    let images = images
        .into_iter()
        .map(|(a, b)| ((FileKind::Image, a), (image_kind, b)));
    let other = other
        .into_iter()
        .map(|(a, b)| ((FileKind::File, a), (FileKind::File, b)));
    Renames::new(images.chain(other))
}

/// New notes from archive notes (new ids, parents mapped, references rewritten).
fn prepare(notes: &[Value], links: &Renames, members: &HashSet<Uuid>) -> Vec<NewNote> {
    let ids: HashMap<String, Uuid> = notes
        .iter()
        .filter_map(|n| n.get("id").and_then(Value::as_str))
        .map(|id| (id.to_string(), Uuid::new_v4()))
        .collect();
    let s = |n: &Value, k: &str| {
        n.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let list = notes
        .iter()
        .filter_map(|n| {
            let id = *ids.get(n.get("id")?.as_str()?)?;
            let drawing =
                (n.get("type").and_then(Value::as_str) == Some("excalidraw")).then(|| {
                    match n.get("excalidraw_data") {
                        Some(Value::Object(m)) => Value::Object(m.clone()),
                        _ => json!({"elements": []}),
                    }
                });
            Some(NewNote {
                id,
                parent: n
                    .get("parent")
                    .and_then(Value::as_str)
                    .and_then(|p| ids.get(p))
                    .copied(),
                order: n.get("order").and_then(Value::as_f64).unwrap_or(1.0) as i32,
                title: s(n, "title").chars().take(255).collect(),
                text: links.apply(&s(n, "text")),
                checked: n.get("checked").and_then(Value::as_bool),
                icon_emoji: n
                    .get("icon_emoji")
                    .and_then(Value::as_str)
                    .filter(|e| !e.is_empty())
                    .map(|e| e.chars().take(32).collect()),
                assignee: assignee_of(n).filter(|a| members.contains(a)),
                drawing,
            })
        })
        .collect();
    parents_first(list)
}

/// Imports a `notes/v1` archive into a notebook; returns the imported notes.
pub async fn import(
    ctx: &AppContext,
    nb: &Notebook,
    actor: &Actor<'_>,
    data: impl AsRef<[u8]> + Send + 'static,
) -> Result<Vec<Value>, ApiError> {
    let parsed = parse(ctx, data).await?;
    let owner = nb.files_owner();
    let by = actor.user_id();
    let mut done = Vec::new();
    let images = match upload_all(ctx, owner, FileKind::Image, parsed.images, by, &mut done).await {
        Ok(m) => m,
        Err(e) => {
            undo(ctx, owner, &done).await;
            return Err(e);
        }
    };
    let other = match upload_all(ctx, owner, FileKind::File, parsed.files, by, &mut done).await {
        Ok(m) => m,
        Err(e) => {
            undo(ctx, owner, &done).await;
            return Err(e);
        }
    };
    let members: HashSet<Uuid> = match nb.project() {
        Some(p) => ProjectService::member_ids(ctx, p.id())
            .await?
            .into_iter()
            .collect(),
        None => HashSet::new(),
    };
    let links = renames(images, other, FileKind::Image);
    let prepared = prepare(&parsed.notes, &links, &members);
    let inserted = match NoteService::insert_many(ctx, nb, actor, prepared).await {
        Ok(n) => n,
        Err(e) => {
            undo(ctx, owner, &done).await;
            return Err(e);
        }
    };
    let jc = NoteService::json_context(ctx, nb, &inserted).await?;
    Ok(inserted.iter().map(|n| jc.json(n)).collect())
}

/// Imports a `notes/v1` archive as additional default notes of a design; images become design
/// assets. Returns the new default notes.
pub async fn import_into_design(
    ctx: &AppContext,
    caller: &Caller,
    design_id: Uuid,
    data: impl AsRef<[u8]> + Send + 'static,
) -> Result<Vec<Value>, ApiError> {
    let design = DesignService::get_writable(ctx, caller, design_id).await?;
    let parsed = parse(ctx, data).await?;
    let owner = files::Owner::design(design.id());
    let mut done = Vec::new();
    let images = match upload_all(
        ctx,
        owner,
        FileKind::Asset,
        parsed.images,
        Some(caller.id()),
        &mut done,
    )
    .await
    {
        Ok(m) => m,
        Err(e) => {
            undo(ctx, owner, &done).await;
            return Err(e);
        }
    };
    let links = renames(images, HashMap::new(), FileKind::Asset);
    let prepared = prepare(&parsed.notes, &links, &HashSet::new());
    let mut defaults: Vec<Value> = design
        .body
        .get("default_notes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut top = defaults
        .iter()
        .filter(|n| n.get("parent").is_none_or(Value::is_null))
        .count() as i32;
    let mut added = Vec::with_capacity(prepared.len());
    for n in prepared {
        let order = if n.parent.is_none() {
            top += 1;
            top
        } else {
            n.order
        };
        added.push(json!({
            "id": n.id,
            "parent": n.parent,
            "order": order,
            "title": n.title,
            "text": n.text,
            "checked": n.checked,
            "icon_emoji": n.icon_emoji,
        }));
    }
    defaults.extend(added.iter().cloned());
    let mut patch = serde_json::Map::new();
    patch.insert("default_notes".into(), Value::Array(defaults));
    if let Err(e) = DesignService::update(ctx, caller, design.id(), &patch).await {
        undo(ctx, owner, &done).await;
        return Err(e);
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_prepared() {
        let notes = vec![
            json!({"id": "c", "parent": "r", "title": "Child", "order": 1}),
            json!({"id": "r", "parent": null, "title": "Root", "text": "![](/images/name/a.png)",
                   "type": "text", "icon_emoji": ""}),
        ];
        let images = HashMap::from([("a.png".to_string(), "a-2.png".to_string())]);
        let links = renames(images, HashMap::new(), FileKind::Image);
        let out = prepare(&notes, &links, &HashSet::new());
        assert_eq!(out[0].title, "Root");
        assert_eq!(out[1].parent, Some(out[0].id));
        assert_eq!(out[0].text, "![](/images/name/a-2.png)");
        assert_eq!(out[0].icon_emoji, None);
    }
}
