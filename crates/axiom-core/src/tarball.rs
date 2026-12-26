//! The archive container of exports (spec S09): a gzip-compressed tar with `<id>.json` per
//! exported object and plain-named files in `<id>-images/`, `<id>-files/`, `<id>-assets/`, …
//!
//! Reading is defensive: only regular files (and directories) are accepted, names must be
//! `<name>` or `<dir>/<name>` without `..` or absolute paths, and the number of entries, the
//! total unpacked size and the size of each JSON file are limited ([`Limits`]). Anything else
//! is a validation error and nothing has been written yet when it is reported.

use std::collections::HashMap;
use std::io::{Read, Write};

use serde_json::Value;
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
    /// The limits configured for this instance (`IMPORT_MAX_*`).
    pub fn of(ctx: &crate::AppContext) -> Self {
        Limits::from(ctx.settings.import_limits)
    }
}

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

/// Reads an archive (see the module documentation for what is refused).
pub fn read(data: &[u8], limits: &Limits) -> Result<Archive, ApiError> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(data));
    let entries = archive
        .entries()
        .map_err(|_| invalid("The file is not a valid archive (.tar.gz)."))?;
    let mut out = Archive::default();
    let (mut count, mut total) = (0usize, 0u64);
    for entry in entries {
        let mut entry = entry.map_err(|_| invalid("The archive is damaged."))?;
        count += 1;
        if count > limits.max_entries {
            return Err(invalid("The archive has too many entries."));
        }
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            continue;
        }
        if !(kind.is_file() || kind == tar::EntryType::Continuous) {
            return Err(invalid("The archive contains links or special files."));
        }
        let raw = entry
            .path()
            .map_err(|_| invalid("The archive contains an invalid name."))?
            .to_string_lossy()
            .into_owned();
        let path = raw.trim_start_matches("./").to_string();
        let parts: Vec<&str> = path.split('/').collect();
        if path.is_empty()
            || path.starts_with('/')
            || parts.len() > 2
            || parts
                .iter()
                .any(|p| p.is_empty() || *p == "." || *p == ".." || p.contains('\\'))
        {
            return Err(invalid(format!(
                "The archive contains an invalid path: {raw}"
            )));
        }
        let size = entry.header().size().unwrap_or(0);
        let is_json = parts.len() == 1 && path.ends_with(".json");
        if is_json && size > limits.max_json_bytes {
            return Err(invalid("A JSON file in the archive is too large."));
        }
        total = total.saturating_add(size);
        if total > limits.max_total_bytes {
            return Err(invalid("The archive is too large when unpacked."));
        }
        let mut buf = Vec::with_capacity(size.min(16 * 1024 * 1024) as usize);
        (&mut entry)
            .take(size + 1)
            .read_to_end(&mut buf)
            .map_err(|_| invalid("The archive is damaged."))?;
        if buf.len() as u64 > size {
            return Err(invalid("The archive is damaged."));
        }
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

/// Writes an archive.
pub struct ArchiveWriter {
    builder: tar::Builder<flate2::write::GzEncoder<Vec<u8>>>,
    error: Option<std::io::Error>,
}

impl Default for ArchiveWriter {
    fn default() -> Self {
        let enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut builder = tar::Builder::new(enc);
        builder.mode(tar::HeaderMode::Deterministic);
        ArchiveWriter {
            builder,
            error: None,
        }
    }
}

impl ArchiveWriter {
    /// Adds a file at `path` (`<name>` or `<dir>/<name>`).
    pub fn add_file(&mut self, path: &str, data: &[u8]) {
        if self.error.is_some() {
            return;
        }
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_mtime(chrono::Utc::now().timestamp().max(0) as u64);
        if let Err(e) = self.builder.append_data(&mut header, path, data) {
            self.error = Some(e);
        }
    }

    /// Adds `<id>.json`.
    pub fn add_json(&mut self, id: Uuid, v: &Value) {
        let data = serde_json::to_vec_pretty(v).unwrap_or_default();
        self.add_file(&format!("{id}.json"), &data);
    }

    pub fn finish(self) -> Result<Vec<u8>, ApiError> {
        if let Some(e) = self.error {
            return Err(ApiError::internal(e));
        }
        let mut enc = self.builder.into_inner().map_err(ApiError::internal)?;
        enc.flush().map_err(ApiError::internal)?;
        enc.finish().map_err(ApiError::internal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn round_trip() {
        let id = Uuid::new_v4();
        let mut w = ArchiveWriter::default();
        w.add_json(id, &json!({"format": "notes/v1"}));
        w.add_file(&format!("{id}-images/a.png"), b"png");
        let data = w.finish().unwrap();
        let a = read(&data, &Limits::default()).unwrap();
        assert_eq!(a.objects[0].0, id.to_string());
        assert_eq!(a.files_of(&id.to_string(), "images")["a.png"], b"png");
    }

    #[test]
    fn refuses_garbage_and_limits() {
        assert!(read(b"not an archive", &Limits::default()).is_err());
        let mut w = ArchiveWriter::default();
        w.add_json(Uuid::new_v4(), &json!({}));
        w.add_file("x/y.bin", &[0; 100]);
        let data = w.finish().unwrap();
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
