//! Export and import of designs, finding templates and projects in the archive formats of
//! spec S09 (`projecttypes/v1|v2`, `templates/v1|v2`, `projects/v1|v2`; notes are in
//! [`crate::notes_io`]).
//!
//! Exports always write the v2 formats. Imports read v1 and v2, ignore unknown keys, and run
//! in two steps: every object of the archive is read and checked first (formats, field
//! definitions, languages), and only then written. When writing fails half way, what was
//! written is removed again, so a failed import leaves nothing behind.
//!
//! Ids: designs, templates and projects get new ids unless the caller asks to keep them (and
//! they are free). Findings, notes and comments keep the archive's ids when no other object
//! uses them yet, because the format addresses them inside their project (comment paths,
//! note parents); taken ids are replaced and the references follow.

pub mod designs;
pub mod projects;
pub mod templates;

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::file_links::Renames;
use crate::files::{self, FileKind, Owner, StoredFile};
use crate::tarball::Archive;
use crate::{ApiError, AppContext};

pub use crate::tarball::ArchiveWriter;

/// Options of an import.
#[derive(Clone, Debug, Default)]
pub struct ImportOptions {
    /// Keep the archive's ids of designs, templates and projects when they are free.
    pub keep_ids: bool,
    /// Restoring an archived project (not a user import): the guest import rule does not
    /// apply, and the importing user is not added as a member (members come from the archive).
    pub restore: bool,
}

/// A validation error about the uploaded archive (`{"file": [message]}`).
pub(crate) fn bad(msg: impl Into<String>) -> ApiError {
    ApiError::field("file", msg)
}

/// Objects without an id, or with the id of another one, have no place in the archive.
pub(crate) fn check_ids(list: &[Value], what: &str) -> Result<(), ApiError> {
    let mut seen = HashSet::new();
    for v in list {
        match str_of(v, "id") {
            None => return Err(bad(format!("A {what} in the archive has no id."))),
            Some(id) if !seen.insert(id.to_lowercase()) => {
                return Err(bad(format!(
                    "The archive contains two {what}s with the id {id}."
                )));
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// The `format` of an exported object (`""` when missing).
pub(crate) fn format_of(v: &Value) -> &str {
    v.get("format").and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

pub(crate) fn list_of<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// A timestamp of the archive (`created`), when it parses.
pub(crate) fn time_of(v: &Value, key: &str) -> Option<DateTime<Utc>> {
    str_of(v, key)
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&Utc))
}

/// Tags: the strings of a list, trimmed, unique, at most 255 characters each.
pub(crate) fn tags_of(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in list_of(v, "tags").iter().filter_map(Value::as_str) {
        let t: String = t.trim().chars().take(255).collect();
        if !t.is_empty() && !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// A report language of the archive; unknown codes are refused.
pub(crate) fn language_of(v: &Value, what: &str) -> Result<String, ApiError> {
    match str_of(v, "language") {
        None | Some("") => Ok("en-US".into()),
        Some(code) if crate::languages::is_known(code) => Ok(code.to_string()),
        Some(code) => Err(bad(format!(
            "{what} uses the language \"{code}\", which this instance does not offer."
        ))),
    }
}

/// A review status of the archive; statuses this instance does not define become
/// `in-progress` (statuses are configured per instance).
pub(crate) fn status_of(ctx: &AppContext, v: &Value) -> String {
    match str_of(v, "status") {
        Some(s) if crate::domain::status_ids(ctx).iter().any(|x| x == s) => s.to_string(),
        _ => "in-progress".into(),
    }
}

/// The id of a referenced object, given as id or as object with an `id` (users).
pub(crate) fn ref_id(v: Option<&Value>) -> Option<Uuid> {
    match v? {
        Value::String(s) => Uuid::parse_str(s).ok(),
        Value::Object(m) => m
            .get("id")
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok()),
        _ => None,
    }
}

/// The contents of `<id>-<dir>/`: files listed in the object's `<list_key>` first (in that
/// order), then any other file of the directory by name.
pub(crate) fn files_in(
    archive: &Archive,
    id: &str,
    dir: &str,
    obj: &Value,
    list_key: &str,
) -> Vec<(String, Vec<u8>)> {
    let stored = archive.files_of(id, dir);
    let mut names: Vec<String> = Vec::new();
    for name in list_of(obj, list_key)
        .iter()
        .filter_map(|f| str_of(f, "name"))
    {
        if stored.contains_key(name) && !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    let mut extra: Vec<String> = stored
        .keys()
        .filter(|k| !names.contains(k))
        .cloned()
        .collect();
    extra.sort();
    names.extend(extra);
    names
        .into_iter()
        .filter_map(|n| stored.get(&n).map(|d| (n.clone(), d.to_vec())))
        .collect()
}

/// `{id, created, updated, name}` of a stored file.
pub(crate) fn file_entry(f: &StoredFile) -> Value {
    json!({"id": f.row.id, "created": f.row.created, "updated": f.row.updated, "name": f.name})
}

/// Adds the files to the archive under `<id>-<dir>/<name>` and returns their entries.
pub(crate) async fn write_files(
    ctx: &AppContext,
    w: &mut ArchiveWriter,
    id: Uuid,
    dir: &str,
    list: &[StoredFile],
) -> Result<Vec<Value>, ApiError> {
    let mut entries = Vec::with_capacity(list.len());
    for f in list {
        let data = files::content(ctx, f).await?;
        w.add_file(&format!("{id}-{dir}/{}", f.name), data).await;
        entries.push(file_entry(f));
    }
    Ok(entries)
}

/// Files uploaded during an import, removed again when the import fails.
#[derive(Default)]
pub(crate) struct Uploaded {
    by_owner: Vec<(Owner, Vec<StoredFile>)>,
}

impl Uploaded {
    /// Stores the files for `owner` (names that are taken are numbered, images are checked)
    /// and returns old name → stored name.
    pub(crate) async fn store(
        &mut self,
        ctx: &AppContext,
        owner: Owner,
        kind: FileKind,
        items: Vec<(String, Vec<u8>)>,
        by: Option<Uuid>,
    ) -> Result<HashMap<String, String>, ApiError> {
        let mut done = Vec::new();
        let res = crate::notes_io::upload_all(ctx, owner, kind, items, by, &mut done).await;
        self.by_owner.push((owner, done));
        res.map_err(|e| {
            // Name the archive as the culprit (e.g. a non-image in the images folder).
            if e.status == 400 {
                bad(format!(
                    "A file in the archive was refused: {}",
                    flatten(&e)
                ))
            } else {
                e
            }
        })
    }

    pub(crate) async fn undo(&self, ctx: &AppContext) {
        for (owner, done) in &self.by_owner {
            crate::notes_io::undo(ctx, *owner, done).await;
        }
    }
}

/// The messages of an error body as one line.
pub(crate) fn flatten(e: &ApiError) -> String {
    let mut texts = Vec::new();
    files::strings_of(&e.body, &mut texts);
    texts.retain(|t| t != "invalid");
    texts.join(" ")
}

/// Rewrites links to pictures and files in every string of `v`.
pub(crate) fn rewrite_refs(v: &mut Value, links: &Renames) {
    if links.is_empty() {
        return;
    }
    match v {
        Value::String(s) => {
            if s.contains("/name/") {
                *s = links.apply(s);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| rewrite_refs(x, links)),
        Value::Object(m) => m.values_mut().for_each(|x| rewrite_refs(x, links)),
        _ => {}
    }
}

/// Ids for archive objects: the archive's id when it is a UUID that is not `taken` and not
/// used twice in the archive, otherwise a new one.
pub(crate) fn assign_ids<'a>(
    wanted: impl Iterator<Item = &'a str>,
    taken: &[Uuid],
) -> HashMap<String, Uuid> {
    let taken: HashSet<Uuid> = taken.iter().copied().collect();
    let mut used: HashSet<Uuid> = HashSet::new();
    let mut out = HashMap::new();
    for w in wanted {
        if out.contains_key(w) {
            continue;
        }
        let id = match Uuid::parse_str(w) {
            Ok(u) if !taken.contains(&u) && !used.contains(&u) => u,
            _ => Uuid::new_v4(),
        };
        used.insert(id);
        out.insert(w.to_string(), id);
    }
    out
}

/// The UUIDs among archive id strings (to ask the database which are taken).
pub(crate) fn parse_ids<'a>(wanted: impl Iterator<Item = &'a str>) -> Vec<Uuid> {
    wanted.filter_map(|w| Uuid::parse_str(w).ok()).collect()
}

/// An object of the archive with the id it is stored under.
pub(crate) struct Entry<'a> {
    pub key: &'a str,
    pub obj: &'a Value,
}

/// The archive's objects whose format starts with `family/` (`projecttypes`, `templates`,
/// `projects`); any other object is refused.
pub(crate) fn objects<'a>(archive: &'a Archive, family: &str) -> Result<Vec<Entry<'a>>, ApiError> {
    let mut out = Vec::new();
    for (key, obj) in &archive.objects {
        let format = format_of(obj);
        if !obj.is_object() {
            return Err(bad(format!("{key}.json is not an object.")));
        }
        match format.split_once('/') {
            Some((f, "v1" | "v2")) if f == family => out.push(Entry { key, obj }),
            _ if format.is_empty() => {
                return Err(bad(format!("{key}.json has no format.")));
            }
            _ => {
                return Err(bad(format!(
                    "Unsupported format \"{format}\" (expected {family}/v1 or {family}/v2)."
                )));
            }
        }
    }
    Ok(out)
}

/// Object members of a JSON object as a map (empty for anything else).
pub(crate) fn map_of(v: Option<&Value>) -> Map<String, Value> {
    match v {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_kept_when_free() {
        let a = "00000000-0000-4000-8000-000000000001";
        let b = "00000000-0000-4000-8000-000000000002";
        let taken = vec![Uuid::parse_str(b).unwrap()];
        let ids = assign_ids([a, b, "not-a-uuid", a].into_iter(), &taken);
        assert_eq!(ids[a].to_string(), a);
        assert_ne!(ids[b].to_string(), b);
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn references_follow_renamed_files() {
        let images = HashMap::from([("a.png".to_string(), "a-2.png".to_string())]);
        let mut v = json!({"t": "![x](/images/name/a.png)", "l": ["/images/name/a.png"], "n": 3});
        rewrite_refs(
            &mut v,
            &crate::notes_io::renames(images, HashMap::new(), FileKind::Image),
        );
        assert_eq!(v["t"], "![x](/images/name/a-2.png)");
        assert_eq!(v["l"][0], "/images/name/a-2.png");
    }

    #[test]
    fn objects_of_other_kinds_are_refused() {
        let archive = Archive {
            objects: vec![("x".into(), json!({"format": "templates/v2"}))],
            files: HashMap::new(),
        };
        assert!(objects(&archive, "projecttypes").is_err());
        assert_eq!(objects(&archive, "templates").unwrap().len(), 1);
        let archive = Archive {
            objects: vec![("x".into(), json!({"format": "templates/v9"}))],
            files: HashMap::new(),
        };
        assert!(objects(&archive, "templates").is_err());
    }
}
