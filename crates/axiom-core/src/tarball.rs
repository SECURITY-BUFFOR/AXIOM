//! The archive container of exports (spec S09): a gzip-compressed tar with `<id>.json` per
//! exported object and plain-named files in `<id>-images/`, `<id>-files/`, `<id>-assets/`, …
//!
//! Reading is defensive: only regular files (and directories) are accepted, names must be
//! `<name>` or `<dir>/<name>` without `..` or absolute paths, and the number of entries, the
//! total unpacked size and the size of each JSON file are limited ([`Limits`]). Anything else
//! is a validation error and nothing has been written yet when it is reported.

use std::collections::HashMap;
use std::io::{self, Read, Write};

use chrono::{DateTime, Utc};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::ApiError;

/// Limits for reading an archive.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_entries: usize,
    pub max_total_bytes: u64,
    pub max_json_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits::from(axiom_config::ImportLimits::default())
    }
}

impl From<axiom_config::ImportLimits> for Limits {
    fn from(l: axiom_config::ImportLimits) -> Self {
        Limits {
            max_entries: l.max_entries,
            max_total_bytes: l.max_unpacked_bytes,
            max_json_bytes: l.max_json_bytes,
        }
    }
}

impl Limits {
    /// For archives this instance made and sealed itself.
    pub fn none() -> Self {
        Limits {
            max_entries: usize::MAX,
            max_total_bytes: u64::MAX,
            max_json_bytes: u64::MAX,
        }
    }

    /// The limits configured for this instance (`IMPORT_MAX_*`).
    pub fn of(ctx: &crate::AppContext) -> Self {
        Limits::from(ctx.settings.import_limits)
    }
}

/// Longest name, and longest list of extended attributes, of an entry.
const MAX_NAME_BYTES: u64 = 64 * 1024;

/// Most extended headers in front of one entry.
const MAX_EXTENDED: usize = 4;

fn invalid(msg: impl Into<String>) -> ApiError {
    ApiError::field("file", msg)
}

/// A read archive: the JSON objects (by id, in archive order) and the other files by path.
#[derive(Debug, Default)]
pub struct Archive {
    pub objects: Vec<(String, Value)>,
    pub files: HashMap<String, Vec<u8>>,
}

impl Archive {
    /// For content that somebody will edit.
    pub fn normalize_line_breaks(&mut self) {
        for (_, object) in &mut self.objects {
            crate::domain::normalize_line_breaks(object);
        }
    }

    /// The files of `<id>-<dir>/`, by name.
    pub fn files_of(&self, id: &str, dir: &str) -> HashMap<String, &[u8]> {
        let prefix = format!("{id}-{dir}/");
        self.files
            .iter()
            .filter_map(|(path, data)| {
                path.strip_prefix(&prefix)
                    .map(|name| (name.to_string(), data.as_slice()))
            })
            .collect()
    }
}

/// Reads an archive (see the module documentation for what is refused), without blocking other
/// requests.
pub async fn open(
    data: impl AsRef<[u8]> + Send + 'static,
    limits: Limits,
) -> Result<Archive, ApiError> {
    tokio::task::spawn_blocking(move || read(data.as_ref(), &limits))
        .await
        .map_err(ApiError::internal)?
}

fn damaged<E>(_: E) -> ApiError {
    invalid("The archive is damaged.")
}

fn content(entry: &mut impl Read, size: u64) -> Result<Vec<u8>, ApiError> {
    let mut buf = Vec::with_capacity(size.min(16 * 1024 * 1024) as usize);
    entry
        .take(size + 1)
        .read_to_end(&mut buf)
        .map_err(damaged)?;
    if buf.len() as u64 != size {
        return Err(damaged(()));
    }
    Ok(buf)
}

/// The name that an extended header gives the next entry.
fn long_name(kind: tar::EntryType, data: &[u8]) -> Result<Option<String>, ApiError> {
    if kind.is_gnu_longname() {
        let name = data.strip_suffix(b"\0").unwrap_or(data);
        return Ok(Some(String::from_utf8_lossy(name).into_owned()));
    }
    let mut name = None;
    for field in tar::PaxExtensions::new(data) {
        let field = field.map_err(damaged)?;
        if field.key_bytes() == b"path" {
            name = Some(String::from_utf8_lossy(field.value_bytes()).into_owned());
        }
    }
    Ok(name)
}

fn read(data: &[u8], limits: &Limits) -> Result<Archive, ApiError> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(data));
    // Raw entries: otherwise the reader takes long names into memory whatever their size.
    let entries = archive
        .entries()
        .map_err(|_| invalid("The file is not a valid archive (.tar.gz)."))?
        .raw(true);
    let mut out = Archive::default();
    let (mut count, mut extended, mut total) = (0usize, 0usize, 0u64);
    let mut next_name: Option<String> = None;
    for entry in entries {
        let mut entry = entry.map_err(damaged)?;
        let size = entry.header().size().map_err(damaged)?;
        total = total.saturating_add(size);
        if total > limits.max_total_bytes {
            return Err(invalid("The archive is too large when unpacked."));
        }
        let kind = entry.header().entry_type();
        let for_next = kind.is_gnu_longname() || kind.is_pax_local_extensions();
        if for_next || kind.is_pax_global_extensions() {
            extended += 1;
            if size > MAX_NAME_BYTES || extended > MAX_EXTENDED {
                return Err(invalid("The archive contains an invalid name."));
            }
            if for_next {
                next_name = long_name(kind, &content(&mut entry, size)?)?.or(next_name);
            }
            continue;
        }
        extended = 0;
        count += 1;
        if count > limits.max_entries {
            return Err(invalid("The archive has too many entries."));
        }
        let name = next_name.take();
        if kind.is_dir() {
            continue;
        }
        if !(kind.is_file() || kind == tar::EntryType::Continuous) {
            return Err(invalid("The archive contains links or special files."));
        }
        let raw = match name {
            Some(name) => name,
            None => String::from_utf8_lossy(&entry.header().path_bytes()).into_owned(),
        };
        let path = raw.trim_start_matches("./").to_string();
        let parts: Vec<&str> = path.split('/').collect();
        if path.is_empty()
            || path.starts_with('/')
            || parts.len() > 2
            || parts
                .iter()
                .any(|p| p.is_empty() || *p == "." || *p == ".." || p.contains(['\\', '\0']))
        {
            return Err(invalid(format!(
                "The archive contains an invalid path: {raw}"
            )));
        }
        let is_json = parts.len() == 1 && path.ends_with(".json");
        if is_json && size > limits.max_json_bytes {
            return Err(invalid("A JSON file in the archive is too large."));
        }
        let buf = content(&mut entry, size)?;
        if is_json {
            let id = path.trim_end_matches(".json").to_string();
            let v: Value = serde_json::from_slice(&buf)
                .map_err(|e| invalid(format!("{path} is not valid JSON: {e}")))?;
            out.objects.push((id, v));
        } else if parts.len() == 2 {
            out.files.insert(path, buf);
        }
        // Other top-level files are ignored.
    }
    if out.objects.is_empty() {
        return Err(invalid("The archive contains no exported objects."));
    }
    Ok(out)
}

/// What an archive has at a path.
enum Content {
    File(Vec<u8>),
    Json(Value),
    Folder,
}

struct Entry {
    path: String,
    modified: DateTime<Utc>,
    content: Content,
}

/// Writes an archive. A thread of its own packs what comes, so that other requests go on.
pub struct ArchiveWriter {
    entries: mpsc::Sender<Entry>,
    packing: JoinHandle<io::Result<Vec<u8>>>,
}

impl ArchiveWriter {
    pub fn start() -> Self {
        // One that waits: files are read as fast as they are packed.
        let (entries, receive) = mpsc::channel(1);
        ArchiveWriter {
            entries,
            packing: tokio::task::spawn_blocking(move || pack(receive)),
        }
    }

    async fn add(&mut self, path: String, modified: DateTime<Utc>, content: Content) {
        let entry = Entry {
            path,
            modified,
            content,
        };
        // When the packing has failed, `finish` says why.
        let _ = self.entries.send(entry).await;
    }

    /// Adds a file at `path` (`<name>` or `<dir>/<name>`).
    pub async fn add_file(&mut self, path: &str, data: impl Into<Vec<u8>>) {
        let content = Content::File(data.into());
        self.add(path.to_string(), Utc::now(), content).await;
    }

    /// Adds something that says when it was changed; without `data` a folder.
    pub async fn add_dated(&mut self, path: String, changed: DateTime<Utc>, data: Option<Vec<u8>>) {
        let content = data.map_or(Content::Folder, Content::File);
        self.add(path, changed, content).await;
    }

    /// Adds `<id>.json`.
    pub async fn add_json(&mut self, id: Uuid, v: Value) {
        self.add(format!("{id}.json"), Utc::now(), Content::Json(v))
            .await;
    }

    pub async fn finish(self) -> Result<Vec<u8>, ApiError> {
        drop(self.entries);
        let packed = self.packing.await.map_err(ApiError::internal)?;
        packed.map_err(ApiError::internal)
    }
}

fn pack(mut entries: mpsc::Receiver<Entry>) -> io::Result<Vec<u8>> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut tar = tar::Builder::new(gz);
    while let Some(entry) = entries.blocking_recv() {
        let mut header = tar::Header::new_gnu();
        header.set_mtime(entry.modified.timestamp().max(0) as u64);
        header.set_mode(0o644);
        let data = match entry.content {
            Content::File(data) => data,
            Content::Json(v) => serde_json::to_vec_pretty(&v)?,
            Content::Folder => {
                header.set_entry_type(tar::EntryType::Directory);
                header.set_mode(0o755);
                Vec::new()
            }
        };
        header.set_size(data.len() as u64);
        tar.append_data(&mut header, entry.path, data.as_slice())?;
    }
    let mut gz = tar.into_inner()?;
    gz.flush()?;
    gz.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn round_trip() {
        let id = Uuid::new_v4();
        let mut w = ArchiveWriter::start();
        w.add_json(id, json!({"format": "notes/v1"})).await;
        w.add_file(&format!("{id}-images/a.png"), b"png").await;
        let data = w.finish().await.unwrap();
        let a = read(&data, &Limits::default()).unwrap();
        assert_eq!(a.objects[0].0, id.to_string());
        assert_eq!(a.files_of(&id.to_string(), "images")["a.png"], b"png");
    }

    #[tokio::test]
    async fn others_go_on_while_an_archive_is_packed() {
        let noise = |n: u32| n.wrapping_mul(2_654_435_761).to_le_bytes();
        let noise: Vec<u8> = (0..1_000_000).flat_map(noise).collect();
        let packed = async {
            let mut w = ArchiveWriter::start();
            w.add_file("a/noise.bin", noise).await;
            w.finish().await.unwrap()
        };
        let mut turns = 0;
        let others = async {
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                turns += 1;
            }
        };
        tokio::select! { _ = packed => {}, () = others => {} }
        assert!(turns > 3, "{turns}");
    }

    #[tokio::test]
    async fn refuses_garbage_and_limits() {
        assert!(read(b"not an archive", &Limits::default()).is_err());
        let mut w = ArchiveWriter::start();
        w.add_json(Uuid::new_v4(), json!({})).await;
        w.add_file("x/y.bin", &[0; 100]).await;
        let data = w.finish().await.unwrap();
        let tight = Limits {
            max_total_bytes: 50,
            ..Limits::default()
        };
        assert!(read(&data, &tight).is_err());
        let few = Limits {
            max_entries: 1,
            ..Limits::default()
        };
        assert!(read(&data, &few).is_err());
    }

    fn raw_archive(entries: &[(tar::EntryType, &str, u64, Vec<u8>)]) -> Vec<u8> {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        for (kind, name, size, data) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_size(*size);
            h.set_entry_type(*kind);
            h.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            h.set_cksum();
            gz.write_all(h.as_bytes()).unwrap();
            gz.write_all(data).unwrap();
            gz.write_all(&vec![0; data.len().next_multiple_of(512) - data.len()])
                .unwrap();
        }
        gz.write_all(&[0; 1024]).unwrap();
        gz.finish().unwrap()
    }

    fn pax(key: &str, value: &str) -> Vec<u8> {
        let rest = format!(" {key}={value}\n");
        let mut len = rest.len() + 1;
        while len != rest.len() + len.to_string().len() {
            len = rest.len() + len.to_string().len();
        }
        format!("{len}{rest}").into_bytes()
    }

    #[test]
    fn long_names_of_both_kinds_are_read() {
        use tar::EntryType as Kind;
        let gnu = format!("x-images/{}.png", "a".repeat(150));
        let other = format!("x-images/{}.png", "ü".repeat(80));
        let name = pax("path", &other);
        let data = raw_archive(&[
            (Kind::Regular, "x.json", 2, b"{}".to_vec()),
            (
                Kind::GNULongName,
                "././@LongLink",
                gnu.len() as u64 + 1,
                [gnu.as_bytes(), b"\0"].concat(),
            ),
            (Kind::Regular, "short", 1, b"1".to_vec()),
            (Kind::XHeader, "PaxHeader", name.len() as u64, name),
            (Kind::Regular, "short", 1, b"2".to_vec()),
            (Kind::Regular, "x-images/b.png", 1, b"3".to_vec()),
        ]);
        let a = read(&data, &Limits::default()).unwrap();
        assert_eq!(a.files[&gnu], b"1");
        assert_eq!(a.files[&other], b"2");
        assert_eq!(a.files["x-images/b.png"], b"3");
    }

    #[test]
    fn what_is_not_a_file_counts_as_well() {
        use tar::EntryType as Kind;
        let limits = Limits {
            max_total_bytes: 1024 * 1024,
            ..Limits::default()
        };
        const SIZE: usize = 3 * 1024 * 1024;
        let long = "a".repeat(SIZE);
        let long = [
            (Kind::GNULongName, long.clone().into_bytes()),
            (Kind::XHeader, pax("comment", &long)),
            (Kind::XGlobalHeader, pax("comment", &long)),
            (Kind::Directory, vec![0; SIZE]),
        ];
        for (kind, data) in long {
            let archive = raw_archive(&[
                (Kind::Regular, "x.json", 2, b"{}".to_vec()),
                (kind, "x-images", data.len() as u64, data),
                (Kind::Regular, "x-images/b.png", 1, b"3".to_vec()),
            ]);
            assert!(read(&archive, &limits).is_err(), "{kind:?}");
        }
    }

    #[test]
    fn refuses_parent_paths() {
        let enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut b = tar::Builder::new(enc);
        let mut h = tar::Header::new_gnu();
        h.set_size(2);
        h.set_entry_type(tar::EntryType::Regular);
        // Write the name bytes directly: the builder itself refuses `..`.
        h.as_old_mut().name[..10].copy_from_slice(b"../x.json\0");
        h.set_cksum();
        b.append(&h, &b"{}"[..]).unwrap();
        let data = b.into_inner().unwrap().finish().unwrap();
        assert!(read(&data, &Limits::default()).is_err());
    }
}
