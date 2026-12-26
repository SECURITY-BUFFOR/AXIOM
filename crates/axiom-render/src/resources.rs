//! Resources a render may use: global assets (S02), design assets, project images and files.
//!
//! Every resource is addressed by its root-relative URL path (`/assets/global/base.css`,
//! `/assets/name/logo.png`, `/images/name/shot.png`, `/files/name/scan.txt`), stored decoded
//! (no percent escapes). Content is loaded lazily: a render only reads what the page requests
//! and what the final HTML references.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, LazyLock};

use bytes::Bytes;
use futures_util::future::BoxFuture;
use regex::Regex;
use sha2::{Digest, Sha256};
use tokio::sync::OnceCell;

include!(concat!(env!("OUT_DIR"), "/global_assets.rs"));

/// Loads the content of one resource.
pub type Loader = Arc<dyn Fn() -> BoxFuture<'static, Result<Vec<u8>, String>> + Send + Sync>;

struct Entry {
    content_type: String,
    /// Identifies the content for caching (for example the stored file id).
    tag: String,
    loader: Option<Loader>,
    data: OnceCell<Result<Bytes, String>>,
}

/// The resource set of one render.
#[derive(Default)]
pub struct Resources {
    entries: HashMap<String, Entry>,
}

/// Media type from a path's extension.
pub fn content_type_of(path: &str) -> String {
    let ext = path
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "tif" | "tiff" => "image/tiff",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "txt" | "log" => "text/plain",
        "csv" => "text/csv",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
    .to_string()
}

/// Decodes percent escapes of a URL path (invalid escapes are kept as written).
pub fn decode_path(path: &str) -> String {
    urlencoding::decode(path)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| path.to_string())
}

/// The percent-encoded form of a decoded path, as an URL parser writes it (each segment
/// encoded, `/` kept).
pub fn encode_path(path: &str) -> String {
    path.split('/')
        .map(|seg| urlencoding::encode(seg).into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

impl Resources {
    /// A set holding the global assets.
    pub fn new() -> Self {
        let mut r = Resources::default();
        for (name, data) in GLOBAL_ASSETS {
            r.add_bytes(
                &format!("/assets/global/{name}"),
                Bytes::from_static(data),
                "global",
            );
        }
        r
    }

    /// Adds (or replaces) a resource with known content.
    pub fn add_bytes(&mut self, path: &str, data: Bytes, tag: &str) {
        let cell = OnceCell::new_with(Some(Ok(data)));
        self.entries.insert(
            path.to_string(),
            Entry {
                content_type: content_type_of(path),
                tag: tag.to_string(),
                loader: None,
                data: cell,
            },
        );
    }

    /// Adds (or replaces) a resource loaded on first use.
    pub fn add_lazy(&mut self, path: &str, tag: &str, loader: Loader) {
        self.entries.insert(
            path.to_string(),
            Entry {
                content_type: content_type_of(path),
                tag: tag.to_string(),
                loader: Some(loader),
                data: OnceCell::new(),
            },
        );
    }

    pub fn contains(&self, path: &str) -> bool {
        self.entries.contains_key(path)
    }

    pub fn content_type(&self, path: &str) -> Option<&str> {
        self.entries.get(path).map(|e| e.content_type.as_str())
    }

    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    /// The content of a resource: `None` when unknown, `Some(Err)` when loading failed.
    pub async fn get(&self, path: &str) -> Option<Result<Bytes, String>> {
        let e = self.entries.get(path)?;
        let r = e
            .data
            .get_or_init(|| async {
                match &e.loader {
                    Some(load) => load().await.map(Bytes::from),
                    None => Err("no content".to_string()),
                }
            })
            .await;
        Some(r.clone())
    }

    /// Changes whenever a resource is added, removed or replaced by other content.
    pub fn fingerprint(&self) -> String {
        let sorted: BTreeMap<&str, &str> = self
            .entries
            .iter()
            .map(|(k, e)| (k.as_str(), e.tag.as_str()))
            .collect();
        let mut h = Sha256::new();
        for (k, t) in sorted {
            h.update(k.as_bytes());
            h.update([0]);
            h.update(t.as_bytes());
            h.update([0]);
        }
        hex(&h.finalize())
    }

    /// Paths of known resources referenced in `text` (HTML or CSS), decoded.
    pub fn referenced_in(&self, text: &str) -> BTreeSet<String> {
        static REF: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"/(?:assets/(?:global|name)|images/name|files/name)/[^\s"'()<>?#\\]+"#)
                .expect("reference pattern")
        });
        REF.find_iter(text)
            .map(|m| decode_path(&html_unescape(m.as_str())))
            .filter(|p| self.contains(p))
            .collect()
    }

    /// The resources for the PDF service: every path in `seed` plus everything the final
    /// HTML and the stylesheets among them reference, as `{url path: base64}` (each also
    /// under its percent-encoded spelling when that differs).
    pub async fn for_pdf_service(
        &self,
        html: &str,
        seed: impl IntoIterator<Item = String>,
    ) -> (BTreeMap<String, String>, Vec<String>) {
        use base64::Engine as _;
        let mut queue: Vec<String> = seed.into_iter().filter(|p| self.contains(p)).collect();
        queue.extend(self.referenced_in(html));
        queue.extend(
            self.paths()
                .filter(|p| p.starts_with("/assets/global/"))
                .map(str::to_string),
        );
        let mut done: BTreeSet<String> = BTreeSet::new();
        let mut out = BTreeMap::new();
        let mut failures = Vec::new();
        while let Some(path) = queue.pop() {
            if !done.insert(path.clone()) {
                continue;
            }
            match self.get(&path).await {
                Some(Ok(data)) => {
                    if self.content_type(&path) == Some("text/css") {
                        queue.extend(self.referenced_in(&String::from_utf8_lossy(&data)));
                    }
                    let b64 = base64::engine::general_purpose::STANDARD.encode(&data);
                    let encoded = encode_path(&path);
                    if encoded != path {
                        out.insert(encoded, b64.clone());
                    }
                    out.insert(path, b64);
                }
                Some(Err(e)) => failures.push(format!("{path}: {e}")),
                None => {}
            }
        }
        (out, failures)
    }
}

fn html_unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    s.replace("&amp;", "&")
        .replace("&#39;", "'")
        .replace("&quot;", "\"")
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_assets_are_embedded() {
        let r = Resources::new();
        assert!(r.contains("/assets/global/base.css"));
        assert_eq!(r.content_type("/assets/global/base.css"), Some("text/css"));
    }

    #[test]
    fn references_are_found_decoded() {
        let mut r = Resources::new();
        r.add_bytes("/images/name/my shot.png", Bytes::from_static(b"x"), "1");
        r.add_bytes("/assets/name/logo.svg", Bytes::from_static(b"x"), "2");
        let html = r#"<img src="/images/name/my%20shot.png"><div style="background: url('/assets/name/logo.svg')"></div><img src="/images/name/missing.png">"#;
        let found = r.referenced_in(html);
        assert_eq!(
            found.into_iter().collect::<Vec<_>>(),
            vec!["/assets/name/logo.svg", "/images/name/my shot.png"]
        );
        assert_eq!(
            encode_path("/images/name/my shot.png"),
            "/images/name/my%20shot.png"
        );
    }

    #[tokio::test]
    async fn lazy_resources_load_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let mut r = Resources::new();
        r.add_lazy(
            "/files/name/a.txt",
            "f1",
            Arc::new(move || {
                c.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { Ok(b"hello".to_vec()) })
            }),
        );
        let fp = r.fingerprint();
        assert_eq!(r.get("/files/name/a.txt").await.unwrap().unwrap(), "hello");
        assert_eq!(r.get("/files/name/a.txt").await.unwrap().unwrap(), "hello");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(r.get("/files/name/b.txt").await.is_none());
        let (map, failures) = r
            .for_pdf_service("<a href=\"/files/name/a.txt\">", Vec::new())
            .await;
        assert!(failures.is_empty());
        assert!(map.contains_key("/files/name/a.txt"));
        assert!(map.contains_key("/assets/global/base.css"));
        r.add_bytes("/files/name/a.txt", Bytes::from_static(b"new"), "f2");
        assert_ne!(fp, r.fingerprint());
    }
}
