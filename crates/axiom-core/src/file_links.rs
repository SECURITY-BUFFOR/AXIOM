//! Links to pictures and files in texts: `/images/name/<name>`, `/files/name/<name>` and, in
//! designs, `/assets/name/<name>`.
//!
//! Uploads get names that need no encoding ([`link_name`]). Files from older versions can have
//! blanks, brackets and quotes in their names, and the texts name them as they are or encoded
//! in one way or another. Whoever knows the files finds these links as well: [`Search`] says
//! which files are in use, [`Renames`] writes links to new names.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

use crate::files::{FileKind, StoredFile};

/// A link to a file whose name has no characters that end a link.
const PLAIN_NAME: &str = r#"[^\s)"'<>?#]+"#;

static REFERENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&pattern(PLAIN_NAME)).expect("pattern"));

fn pattern(name: &str) -> String {
    format!("/(images|files|assets)/name/({name})")
}

fn kind_of(folder: &str) -> FileKind {
    match folder {
        "images" => FileKind::Image,
        "assets" => FileKind::Asset,
        _ => FileKind::File,
    }
}

fn decoded(name: &str) -> String {
    urlencoding::decode(name).map_or_else(|_| name.to_string(), |s| s.into_owned())
}

/// `name` with letters, digits, `-`, `_` and `.` only, so that a link to it needs no encoding
/// and no character of it ends the link.
pub fn link_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        // Marks of letters that are written as letter and mark (file names of macOS).
        let mark = ('\u{300}'..='\u{36f}').contains(&c);
        if c.is_alphanumeric() || mark || matches!(c, '_' | '.') {
            if c == '.' && out.ends_with('-') {
                out.pop();
            }
            if c != '.' || !(out.is_empty() || out.ends_with('.')) {
                out.push(c);
            } else if out.is_empty() {
                out.push_str("file.");
            }
        } else if !out.is_empty() && !out.ends_with(['-', '.']) {
            out.push('-');
        }
    }
    match out.trim_end_matches(['-', '.']) {
        "" => "file".into(),
        name => name.to_string(),
    }
}

/// Whether [`referenced_names`] finds a link to `name` as it is written in the text.
fn is_plain(name: &str) -> bool {
    !name.contains(|c: char| c.is_whitespace() || r#")"'<>?#%"#.contains(c))
}

/// How texts write a name that is not plain, the longest first.
fn spellings(name: &str) -> Vec<String> {
    let encoded = urlencoding::encode(name).into_owned();
    // What browsers do (`encodeURIComponent`, `encodeURI`) leaves some characters as they are.
    let mut component = encoded.clone();
    for (code, c) in [
        ("%21", "!"),
        ("%27", "'"),
        ("%28", "("),
        ("%29", ")"),
        ("%2A", "*"),
    ] {
        component = component.replace(code, c);
    }
    let mut all = vec![
        encoded,
        component,
        name.replace(' ', "%20"),
        name.to_string(),
    ];
    all.sort_by_key(|s| std::cmp::Reverse(s.len()));
    all.dedup();
    all
}

fn links(text: &str) -> impl Iterator<Item = (FileKind, String)> {
    REFERENCE
        .captures_iter(text)
        .map(|c| (kind_of(&c[1]), decoded(&c[2])))
}

/// Names of images and files that a text links to, as far as a pattern can tell. Names with
/// blanks and brackets need [`Search`].
pub fn referenced_names(text: &str) -> Vec<(FileKind, String)> {
    links(text).filter(|(k, _)| *k != FileKind::Asset).collect()
}

/// Looks for links to some files in texts.
pub struct Search {
    open: Vec<StoredFile>,
    found: Vec<StoredFile>,
}

impl Search {
    /// Looks for links to `files`.
    pub fn new(files: Vec<StoredFile>) -> Self {
        Search {
            open: files,
            found: Vec::new(),
        }
    }

    pub fn read(&mut self, text: &str) {
        if self.open.is_empty() || !text.contains("/name/") {
            return;
        }
        let names: HashSet<(FileKind, String)> = links(text).collect();
        let (found, open): (Vec<_>, Vec<_>) = self.open.drain(..).partition(|f| {
            names.contains(&(f.kind(), f.name.clone()))
                || (!is_plain(&f.name)
                    && spellings(&f.name)
                        .iter()
                        .any(|s| text.contains(&format!("{}{s}", f.kind().resource_prefix()))))
        });
        self.found.extend(found);
        self.open = open;
    }

    /// Whether every file was found.
    pub fn is_done(&self) -> bool {
        self.open.is_empty()
    }

    /// The files that a text links to.
    pub fn found(self) -> Vec<StoredFile> {
        self.found
    }

    /// The files that no text links to.
    pub fn left(self) -> Vec<StoredFile> {
        self.open
    }
}

/// New names of files, for the links to them.
pub struct Renames {
    links: HashMap<(FileKind, String), String>,
    pattern: Regex,
}

impl Renames {
    /// From (kind, old name) to (kind, new name).
    pub fn new(names: impl IntoIterator<Item = ((FileKind, String), (FileKind, String))>) -> Self {
        let mut links = HashMap::new();
        let mut odd = Vec::new();
        for ((kind, old), (new_kind, new)) in names {
            if kind == new_kind && old == new {
                continue;
            }
            let link = format!(
                "{}{}",
                new_kind.resource_prefix(),
                urlencoding::encode(&new)
            );
            if is_plain(&old) {
                links.insert((kind, old), link);
            } else {
                for s in spellings(&old) {
                    odd.push(regex::escape(&s));
                    links.insert((kind, s), link.clone());
                }
                links.insert((kind, old), link);
            }
        }
        odd.sort_by_key(|s| std::cmp::Reverse(s.len()));
        odd.push(PLAIN_NAME.to_string());
        Renames {
            links,
            pattern: Regex::new(&pattern(&odd.join("|"))).unwrap_or_else(|_| REFERENCE.clone()),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.links.is_empty()
    }

    pub fn apply(&self, text: &str) -> String {
        if self.is_empty() || !text.contains("/name/") {
            return text.to_string();
        }
        self.pattern
            .replace_all(text, |c: &regex::Captures| {
                let kind = kind_of(&c[1]);
                let as_written = self.links.get(&(kind, c[2].to_string()));
                as_written
                    .or_else(|| self.links.get(&(kind, decoded(&c[2]))))
                    .cloned()
                    .unwrap_or_else(|| c[0].to_string())
            })
            .into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn renames(names: &[(FileKind, &str, FileKind, &str)]) -> Renames {
        Renames::new(
            names
                .iter()
                .map(|(k, a, l, b)| ((*k, a.to_string()), (*l, b.to_string()))),
        )
    }

    #[test]
    fn names_of_uploads_fit_into_links() {
        for (name, safe) in [
            ("shot.png", "shot.png"),
            ("a (1)'s %20.png", "a-1-s-20.png"),
            ("Übersicht 2.png", "Übersicht-2.png"),
            ("U\u{308}bersicht.png", "U\u{308}bersicht.png"),
            ("..png", "file.png"),
            ("(1).png", "1.png"),
            ("((.png", "file.png"),
            ("---", "file"),
            ("a - b.tar.gz", "a-b.tar.gz"),
        ] {
            assert_eq!(link_name(name), safe, "{name}");
            assert!(is_plain(&link_name(name)));
        }
    }

    #[test]
    fn references_are_found() {
        let r = referenced_names("![a](/images/name/a%20b.png) and [f](/files/name/x.txt \"t\")");
        assert_eq!(
            r,
            vec![
                (FileKind::Image, "a b.png".to_string()),
                (FileKind::File, "x.txt".to_string())
            ]
        );
    }

    #[test]
    fn links_follow_new_names() {
        let to_design = renames(&[
            (FileKind::Image, "a.png", FileKind::Asset, "a-2.png"),
            (FileKind::File, "x y.txt", FileKind::File, "x y-2.txt"),
        ]);
        assert_eq!(
            to_design.apply(
                "![a](/images/name/a.png) ![b](/images/name/a.png.bak) [f](/files/name/x%20y.txt)"
            ),
            "![a](/assets/name/a-2.png) ![b](/images/name/a.png.bak) [f](/files/name/x%20y-2.txt)"
        );
        // Each link once, also when a new name is the old name of another file.
        let chain = renames(&[
            (FileKind::Image, "a (1).png", FileKind::Image, "a-1.png"),
            (FileKind::Image, "a-1.png", FileKind::Image, "a-1-2.png"),
            (FileKind::Image, "a", FileKind::Image, "wrong"),
        ]);
        assert_eq!(
            chain.apply("![](/images/name/a (1).png) ![](/images/name/a%20(1).png) ![](/images/name/a%20%281%29.png) ![](/images/name/a-1.png)"),
            "![](/images/name/a-1.png) ![](/images/name/a-1.png) ![](/images/name/a-1.png) ![](/images/name/a-1-2.png)"
        );
        assert!(renames(&[(FileKind::Image, "a", FileKind::Image, "a")]).is_empty());
    }
}
