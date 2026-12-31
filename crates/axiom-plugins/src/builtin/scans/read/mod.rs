//! Reading scanner exports: recognising the format and turning it into observations.

mod burp;
mod nessus;
mod nmap;
mod zap;

use roxmltree::{Document, Node, ParsingOptions};

use std::borrow::Cow;

use super::model::{Observation, Tool};
use super::text;

/// Deepest element nesting that is read; scanner exports stay far below it. Markup inside a
/// result is written back recursively ([`html_of`]), so the depth must have a bound.
const MAX_DEPTH: usize = 200;
/// Most elements and texts of an XML file; a scan of 200 MB has about half as many.
const MAX_NODES: u32 = 10_000_000;
/// Most places in one file. More than that cannot be shown or worked with.
const MAX_PLACES: usize = 300_000;
/// Longest name of a host or site, which is repeated for each of its results.
const MAX_NAME: usize = 300;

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
    #[error("The encoding {0} is not supported. Save the file as UTF-8.")]
    Encoding(String),
    #[error(
        "The file has more than {MAX_PLACES} results. Split the scan or leave out informational results."
    )]
    TooMany,
}

/// A recognised and read file.
#[derive(Debug)]
pub struct ReadFile {
    pub tool: Tool,
    pub observations: Vec<Observation>,
}

impl ReadFile {
    /// Number of results, counting every place.
    pub fn results(&self) -> usize {
        self.observations.iter().map(|o| o.places.len()).sum()
    }
}

/// The results of a file while it is read.
#[derive(Default)]
struct Results {
    observations: Vec<Observation>,
    places: usize,
}

impl Results {
    fn add(&mut self, o: Observation) -> Result<(), ReadError> {
        self.places += o.places.len();
        if self.places > MAX_PLACES {
            return Err(ReadError::TooMany);
        }
        self.observations.push(o);
        Ok(())
    }
}

/// Recognises the format by content (not by file name) and reads it.
pub fn read(data: &[u8]) -> Result<ReadFile, ReadError> {
    let mut file = read_export(data)?;
    // Titles, components and references are plain text, where nothing can be escaped.
    for o in &mut file.observations {
        o.title = text::without_expressions(&o.title);
        for p in &mut o.places {
            p.location = text::without_expressions(&p.location);
        }
        for r in &mut o.references {
            *r = text::encode_braces(r);
        }
    }
    Ok(file)
}

fn read_export(data: &[u8]) -> Result<ReadFile, ReadError> {
    let text = decode(data)?;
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
                observations: zap::read_json(&value)?,
            });
        }
        return Err(ReadError::Unknown);
    }
    if !text.starts_with('<') {
        return Err(ReadError::Unknown);
    }
    let xml = without_doctype(text);
    let doc = Document::parse_with_options(
        &xml,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: MAX_NODES,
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
        "NessusClientData_v2" => (Tool::Nessus, nessus::read(root)?),
        "nmaprun" => (Tool::Nmap, nmap::read(root)?),
        "issues" => (Tool::Burp, burp::read(root)?),
        "OWASPZAPReport" => (Tool::Zap, zap::read_xml(root)?),
        _ => return Err(ReadError::Unknown),
    };
    Ok(ReadFile { tool, observations })
}

/// The file as text: UTF-8, UTF-16 with its mark, or ISO-8859-1 when the file names it.
fn decode(data: &[u8]) -> Result<Cow<'_, str>, ReadError> {
    let utf16 = |unit: fn([u8; 2]) -> u16| {
        let units = data.chunks_exact(2).map(|b| unit([b[0], b[1]]));
        let chars = char::decode_utf16(units);
        chars
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect()
    };
    if data.starts_with(&[0xff, 0xfe]) {
        return Ok(Cow::Owned(utf16(u16::from_le_bytes)));
    }
    if data.starts_with(&[0xfe, 0xff]) {
        return Ok(Cow::Owned(utf16(u16::from_be_bytes)));
    }
    if let Ok(text) = std::str::from_utf8(data) {
        return Ok(Cow::Borrowed(text));
    }
    let encoding = declared_encoding(data).unwrap_or_default();
    match encoding.to_ascii_lowercase().as_str() {
        // Evidence may contain single bytes that belong to no letter.
        "" | "utf-8" | "utf8" | "us-ascii" => Ok(String::from_utf8_lossy(data)),
        "iso-8859-1" | "latin1" => Ok(data.iter().map(|b| char::from(*b)).collect()),
        _ => Err(ReadError::Encoding(encoding)),
    }
}

/// The encoding named in the XML declaration (`<?xml version="1.0" encoding="…"?>`).
fn declared_encoding(data: &[u8]) -> Option<String> {
    let start = String::from_utf8_lossy(&data[..data.len().min(200)]);
    let declaration = start
        .trim_start()
        .strip_prefix("<?xml")?
        .split("?>")
        .next()?;
    let value = declaration.split_once("encoding")?.1.trim_start();
    let value = value.strip_prefix('=')?.trim_start();
    let name = value.split(['"', '\'']).nth(1)?;
    Some(name.to_string())
}

/// The file without its document type declaration, which Burp writes. The parser then knows no
/// entities: a few KB of them can stand for many GB of text. Blanks take the place of the
/// declaration, so that errors name the right line.
fn without_doctype(xml: &str) -> Cow<'_, str> {
    let mut rest = xml;
    loop {
        rest = rest.trim_start();
        let end = if rest.starts_with("<!--") {
            "-->"
        } else if rest.starts_with("<?") {
            "?>"
        } else {
            break;
        };
        let Some(at) = rest.find(end) else { break };
        rest = &rest[at + end.len()..];
    }
    if !rest.starts_with("<!DOCTYPE") {
        return Cow::Borrowed(xml);
    }
    // Declarations of elements stand between brackets.
    let bracket = rest.find('[').filter(|b| !rest[..*b].contains('>'));
    let from = bracket.map_or(0, |b| b + rest[b..].find("]").unwrap_or(0));
    let Some(end) = rest[from..].find('>').map(|e| from + e + 1) else {
        return Cow::Borrowed(xml);
    };
    let start = xml.len() - rest.len();
    let blank = rest[..end].chars().map(|c| if c == '\n' { c } else { ' ' });
    let mut out = String::with_capacity(xml.len());
    out.push_str(&xml[..start]);
    out.extend(blank);
    out.push_str(&rest[end..]);
    Cow::Owned(out)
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

/// A name that is repeated for many results, cut to a length that names have.
fn short_name(name: &str) -> String {
    name.trim().chars().take(MAX_NAME).collect()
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
    fn entities_of_the_file_are_not_unpacked() {
        // Each reference stood for 100 KB: some KB of references became many GB of text.
        let xml = |doctype: &str| {
            format!(
                "<?xml version=\"1.0\"?><!-- <!DOCTYPE x> -->\n<!DOCTYPE issues [{doctype}<!ENTITY a \"{}\"><!ENTITY b \"{}\">]>\n\
                 <issues><issue><type>1</type><name>n</name><issueBackground>{}</issueBackground></issue></issues>",
                "x".repeat(1000),
                "&a;".repeat(100),
                "&b;".repeat(20)
            )
        };
        for doctype in [
            "",
            "<!-- ]> -->",
            "<!ATTLIST x y CDATA \"]>\">",
            "<?x ]> ?>",
        ] {
            let e = read(xml(doctype).as_bytes()).unwrap_err();
            assert!(matches!(e, ReadError::Invalid("XML", _)), "{e:?}");
        }
    }

    #[test]
    fn a_document_type_in_evidence_is_read() {
        let f = read(
            b"<issues><issue><type>1</type><name>XXE</name><issueDetail><![CDATA[<pre>&lt;!DOCTYPE a [&lt;!ENTITY b SYSTEM \"file:///etc/passwd\">]></pre>]]>\
              </issueDetail></issue></issues>",
        )
        .unwrap();
        assert_eq!(f.observations.len(), 1);
    }

    #[test]
    fn errors_name_the_line_of_the_file() {
        let e = read(b"<!DOCTYPE issues [\n<!ELEMENT issues (issue*)>\n]>\n<issues>\n</issue>")
            .unwrap_err();
        assert!(e.to_string().contains("5:1"), "{e}");
    }

    #[test]
    fn the_encoding_of_the_file_is_used() {
        let latin = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><issues><issue><type>1</type><name>Fu\xdfg\xe4nger</name></issue></issues>";
        assert_eq!(read(latin).unwrap().observations[0].title, "Fußgänger");
        let text = "<issues><issue><type>1</type><name>Łódź</name></issue></issues>";
        for (mark, bytes) in [
            (vec![0xff, 0xfe], u16::to_le_bytes as fn(u16) -> [u8; 2]),
            (vec![0xfe, 0xff], u16::to_be_bytes),
        ] {
            let file: Vec<u8> = mark
                .into_iter()
                .chain(text.encode_utf16().flat_map(bytes))
                .collect();
            assert_eq!(read(&file).unwrap().observations[0].title, "Łódź");
        }
        let other = b"<?xml version='1.0' encoding='KOI8-R'?><issues><issue><type>1</type><name>\xc1</name></issue></issues>";
        assert!(read(other).unwrap_err().to_string().contains("KOI8-R"));
        // Without a declaration, single broken bytes in evidence do no harm.
        let broken = b"<issues><issue><type>1</type><name>a\xffb</name></issue></issues>";
        assert_eq!(read(broken).unwrap().observations[0].title, "a\u{fffd}b");
    }

    /// Bytes of the texts of all results.
    fn text_size(f: &ReadFile) -> usize {
        f.observations
            .iter()
            .map(|o| o.title.len() + o.description.len() + o.remediation.len())
            .sum()
    }

    #[test]
    fn texts_are_kept_once_for_all_places() {
        let long = "a".repeat(1_000_000);
        let json = format!(
            "{{\"@version\":\"1\",\"site\":[{{\"alerts\":[{{\"pluginid\":\"1\",\"name\":\"x\",\"desc\":\"{long}\",\"instances\":[{}]}}]}}]}}",
            vec!["{}"; 100_000].join(",")
        );
        let xml = format!(
            "<OWASPZAPReport><site name=\"s\"><alerts><alertitem><pluginid>1</pluginid><name>x</name><desc>{long}</desc><instances>{}</instances>\
             </alertitem></alerts></site></OWASPZAPReport>",
            "<instance/>".repeat(100_000)
        );
        for file in [json, xml] {
            let f = read(file.as_bytes()).unwrap();
            assert_eq!(f.results(), 100_000);
            assert!(text_size(&f) < 2_000_000, "{} bytes", text_size(&f));
        }
    }

    #[test]
    fn too_many_results_and_endless_names_are_refused_or_cut() {
        let item = "<ReportItem pluginID=\"1\"/>";
        let file = |name: &str, n: usize| {
            let items = item.repeat(n);
            format!(
                "<NessusClientData_v2><Report><ReportHost name=\"{name}\">{items}</ReportHost></Report></NessusClientData_v2>"
            )
        };
        let e = read(file("a", MAX_PLACES + 1).as_bytes()).unwrap_err();
        assert!(matches!(e, ReadError::TooMany), "{e:?}");
        let f = read(file(&"a".repeat(100_000), 10).as_bytes()).unwrap();
        assert_eq!(f.observations[9].places[0].location, "a".repeat(MAX_NAME));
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
