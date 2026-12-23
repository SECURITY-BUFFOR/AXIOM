//! Reading scanner exports: recognising the format and turning it into observations.

mod burp;
mod nessus;
mod nmap;
mod zap;

use roxmltree::{Document, Node, ParsingOptions};

use super::model::{Observation, Tool};
use super::text;

/// Deepest element nesting that is read; scanner exports stay far below it. Markup inside a
/// result is written back recursively ([`html_of`]), so the depth must have a bound.
const MAX_DEPTH: usize = 200;

/// Why a file could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    #[error("The file is empty.")]
    Empty,
    #[error(
        "Unknown file format. Upload a Nessus .nessus file, Nmap XML (-oX), a Burp Suite XML issue export or an OWASP ZAP XML/JSON report."
    )]
    Unknown,
    #[error("The file is not valid {0}: {1}")]
    Invalid(&'static str, String),
}

/// A recognised and read file.
#[derive(Debug)]
pub struct ReadFile {
    pub tool: Tool,
    pub observations: Vec<Observation>,
}

/// Recognises the format by content (not by file name) and reads it.
pub fn read(data: &[u8]) -> Result<ReadFile, ReadError> {
    let mut file = read_export(data)?;
    // Titles, components and references are plain text, where nothing can be escaped.
    for o in &mut file.observations {
        o.title = text::without_expressions(&o.title);
        o.location = text::without_expressions(&o.location);
        for r in &mut o.references {
            *r = text::encode_braces(r);
        }
    }
    Ok(file)
}

fn read_export(data: &[u8]) -> Result<ReadFile, ReadError> {
    let text = String::from_utf8_lossy(data);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if text.is_empty() {
        return Err(ReadError::Empty);
    }
    if text.starts_with('{') || text.starts_with('[') {
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|e| ReadError::Invalid("JSON", e.to_string()))?;
        if zap::is_json_report(&value) {
            return Ok(ReadFile {
                tool: Tool::Zap,
                observations: zap::read_json(&value),
            });
        }
        return Err(ReadError::Unknown);
    }
    if !text.starts_with('<') {
        return Err(ReadError::Unknown);
    }
    let doc = Document::parse_with_options(
        text,
        ParsingOptions {
            // Burp exports carry an internal DTD; roxmltree never loads external entities.
            allow_dtd: true,
            ..ParsingOptions::default()
        },
    )
    .map_err(|e| ReadError::Invalid("XML", e.to_string()))?;
    if nested_deeper_than(&doc, MAX_DEPTH) {
        return Err(ReadError::Invalid(
            "XML",
            format!("elements are nested more than {MAX_DEPTH} levels deep"),
        ));
    }
    let root = doc.root_element();
    let (tool, observations) = match root.tag_name().name() {
        "NessusClientData_v2" => (Tool::Nessus, nessus::read(root)),
        "nmaprun" => (Tool::Nmap, nmap::read(root)),
        "issues" => (Tool::Burp, burp::read(root)),
        "OWASPZAPReport" => (Tool::Zap, zap::read_xml(root)),
        _ => return Err(ReadError::Unknown),
    };
    Ok(ReadFile { tool, observations })
}

/// Whether elements nest deeper than `max` (without recursion).
fn nested_deeper_than(doc: &Document, max: usize) -> bool {
    let mut level: Vec<Node> = vec![doc.root_element()];
    for _ in 0..max {
        level = level
            .iter()
            .flat_map(|n| n.children())
            .filter(Node::is_element)
            .collect();
        if level.is_empty() {
            return false;
        }
    }
    true
}

// ---- XML helpers shared by the readers ----

/// Child elements named `name`.
fn children<'a, 'i>(node: Node<'a, 'i>, name: &'a str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children()
        .filter(move |c| c.is_element() && c.tag_name().name() == name)
}

fn child<'a, 'i>(node: Node<'a, 'i>, name: &'a str) -> Option<Node<'a, 'i>> {
    children(node, name).next()
}

/// All text inside an element (CDATA included), not trimmed.
fn text_of(node: Node) -> String {
    node.descendants()
        .filter(Node::is_text)
        .filter_map(|n| n.text())
        .collect()
}

/// Trimmed text of the first child element `name` (empty when missing).
fn child_text(node: Node, name: &str) -> String {
    child(node, name)
        .map(|c| text_of(c).trim().to_string())
        .unwrap_or_default()
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The HTML an element carries: its text when the HTML was escaped or wrapped in CDATA,
/// otherwise its child elements written back as markup.
fn html_of(node: Node) -> String {
    fn write(node: Node, out: &mut String) {
        for c in node.children() {
            if c.is_text() {
                out.push_str(&escape_xml(c.text().unwrap_or_default()));
            } else if c.is_element() {
                let name = c.tag_name().name();
                out.push('<');
                out.push_str(name);
                for a in c.attributes() {
                    out.push_str(&format!(
                        " {}=\"{}\"",
                        a.name(),
                        escape_xml(a.value()).replace('"', "&quot;")
                    ));
                }
                out.push('>');
                write(c, out);
                out.push_str(&format!("</{name}>"));
            }
        }
    }
    if node.children().any(|c| c.is_element()) {
        let mut out = String::new();
        write(node, &mut out);
        out
    } else {
        text_of(node)
    }
}

fn child_html(node: Node, name: &str) -> String {
    child(node, name).map(html_of).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_formats() {
        assert!(matches!(read(b""), Err(ReadError::Empty)));
        assert!(matches!(read(b"hello"), Err(ReadError::Unknown)));
        assert!(matches!(
            read(b"<html><body/></html>"),
            Err(ReadError::Unknown)
        ));
        assert!(matches!(read(b"{\"a\": 1}"), Err(ReadError::Unknown)));
        assert!(matches!(
            read(b"<nmaprun><host>"),
            Err(ReadError::Invalid("XML", _))
        ));
        assert!(matches!(read(b"{nope"), Err(ReadError::Invalid("JSON", _))));
        let nmap = read(b"\xef\xbb\xbf  <?xml version=\"1.0\"?><nmaprun/>").unwrap();
        assert_eq!(nmap.tool, Tool::Nmap);
        assert!(nmap.observations.is_empty());
    }

    /// A Burp export whose issue background nests `depth` elements.
    fn nested_burp(depth: usize) -> String {
        format!(
            "<issues><issue><type>1</type><name>n</name><issueBackground>{}x{}</issueBackground></issue></issues>",
            "<b>".repeat(depth),
            "</b>".repeat(depth)
        )
    }

    #[test]
    fn deeply_nested_markup_is_refused() {
        // Every level used to take stack space: such a file ended the whole process.
        for text in [
            nested_burp(100_000),
            format!(
                "<nmaprun>{}{}</nmaprun>",
                "<a>".repeat(100_000),
                "</a>".repeat(100_000)
            ),
        ] {
            let e = read(text.as_bytes()).unwrap_err();
            assert!(matches!(e, ReadError::Invalid("XML", _)), "{e:?}");
        }
    }

    #[test]
    fn ordinary_nesting_is_read() {
        let f = read(nested_burp(100).as_bytes()).unwrap();
        assert!(f.observations[0].description.contains('x'));
    }

    #[test]
    fn html_of_escaped_and_raw_markup() {
        let doc = Document::parse("<r><a>&lt;p&gt;x &amp; y&lt;/p&gt;</a><b><p class=\"c\">x &amp; <i>y</i></p></b><c><![CDATA[<p>z</p>]]></c></r>").unwrap();
        let r = doc.root_element();
        assert_eq!(child_html(r, "a"), "<p>x & y</p>");
        assert_eq!(child_html(r, "b"), "<p class=\"c\">x &amp; <i>y</i></p>");
        assert_eq!(child_html(r, "c"), "<p>z</p>");
        assert_eq!(child_text(r, "missing"), "");
    }
}
