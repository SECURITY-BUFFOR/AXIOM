//! Turning scanner texts (plain text or small HTML fragments) into safe Markdown.

/// Deepest list level that is still indented further.
const MAX_LIST_DEPTH: usize = 10;

/// Characters that would start Markdown, raw HTML, a template expression (`{{ … }}`) or an
/// attribute block (`{#id key=value}`) inside running text. Reports evaluate expressions in
/// Markdown, and scanner results quote what the scanned hosts answered.
fn escape_inline(text: &str, out: &mut String) {
    for c in text.chars() {
        if matches!(
            c,
            '\\' | '`' | '*' | '_' | '<' | '>' | '[' | ']' | '|' | '{'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
}

/// Escapes a line of plain text; a leading `#`, `+`, `=` or number list marker is escaped too
/// so scanner text never turns into headings by accident. A leading `-` stays a list item.
fn escape_line(line: &str) -> String {
    let mut out = String::new();
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];
    out.push_str(indent);
    if trimmed.starts_with(['#', '+', '=']) {
        out.push('\\');
    }
    escape_inline(trimmed, &mut out);
    out
}

/// Plain scanner text as Markdown: paragraphs and line breaks kept, special characters
/// escaped.
pub fn plain(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let mut out = Vec::new();
    for line in text.lines() {
        out.push(escape_line(line.trim_end()));
    }
    tidy(&out.join("\n"))
}

/// Plain text (not Markdown) in which no `{{` is left, in case a design passes the field on to
/// `<markdown>`: consecutive opening braces are set apart by a space.
pub fn without_expressions(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c == '{' && out.ends_with('{') {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// A URL with its braces percent-encoded, so it cannot carry a template expression.
pub fn encode_braces(url: &str) -> String {
    url.replace('{', "%7B").replace('}', "%7D")
}

/// A fenced code block that the content cannot close.
pub fn code_block(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!(
        "{fence}\n{}\n{fence}",
        text.trim_matches('\n').replace("\r\n", "\n")
    )
}

/// Cuts a text to about `max` characters (at a char boundary) and says so.
pub fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max).collect();
    format!("{cut}\n[… shortened]")
}

/// At most one blank line in a row, no leading or trailing blank lines.
pub fn tidy(md: &str) -> String {
    let mut out = String::new();
    let mut blank = 0;
    for line in md.lines() {
        if line.trim().is_empty() {
            blank += 1;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank > 0 { "\n\n" } else { "\n" });
        }
        blank = 0;
        out.push_str(line.trim_end());
    }
    out
}

/// Decodes HTML character references (named ones that scanners use, and numeric ones).
pub fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest[..rest.len().min(12)].find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let decoded = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => {
                if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
                    u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                } else if let Some(dec) = name.strip_prefix('#') {
                    dec.parse::<u32>().ok().and_then(char::from_u32)
                } else {
                    None
                }
            }
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// One piece of an HTML fragment.
enum Token<'a> {
    Text(&'a str),
    /// Tag name (lowercase), closing?, raw attribute text.
    Tag(String, bool, &'a str),
}

fn tokenize(html: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    let mut rest = html;
    while !rest.is_empty() {
        match rest.find('<') {
            Some(0) => {
                // Comments and declarations are dropped.
                if rest.starts_with("<!--") {
                    rest = rest.find("-->").map_or("", |e| &rest[e + 3..]);
                    continue;
                }
                let Some(end) = rest.find('>') else {
                    out.push(Token::Text(rest));
                    break;
                };
                let before = rest;
                let inner = &rest[1..end];
                let after = &rest[end + 1..];
                let closing = inner.starts_with('/');
                let inner = inner.trim_start_matches('/');
                let name_end = inner
                    .find(|c: char| c.is_whitespace() || c == '/')
                    .unwrap_or(inner.len());
                let name = inner[..name_end].to_ascii_lowercase();
                if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric()) {
                    // Not a tag (e.g. "a < b"): the "<" is text.
                    out.push(Token::Text("<"));
                    rest = &before[1..];
                    continue;
                }
                rest = after;
                out.push(Token::Tag(name, closing, &inner[name_end..]));
            }
            Some(i) => {
                out.push(Token::Text(&rest[..i]));
                rest = &rest[i..];
            }
            None => {
                out.push(Token::Text(rest));
                break;
            }
        }
    }
    out
}

/// Value of an attribute in a tag's raw attribute text.
fn attribute(attrs: &str, name: &str) -> Option<String> {
    let lower = attrs.to_ascii_lowercase();
    let mut from = 0;
    while let Some(pos) = lower[from..].find(name) {
        let at = from + pos;
        from = at + name.len();
        let before_ok = at == 0 || lower.as_bytes()[at - 1].is_ascii_whitespace();
        let after = lower[from..].trim_start();
        if !before_ok || !after.starts_with('=') {
            continue;
        }
        let value_start = attrs.len() - after.len() + 1;
        let v = attrs[value_start..].trim_start();
        let value = if let Some(q) = v.chars().next().filter(|c| *c == '"' || *c == '\'') {
            v[1..].split(q).next().unwrap_or("")
        } else {
            v.split(|c: char| c.is_whitespace()).next().unwrap_or("")
        };
        return Some(decode_entities(value));
    }
    None
}

/// Links (`href`) in an HTML fragment, in order, without duplicates.
pub fn links(html: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in tokenize(html) {
        if let Token::Tag(name, false, attrs) = t
            && name == "a"
            && let Some(h) = attribute(attrs, "href")
            && (h.starts_with("http://") || h.starts_with("https://"))
            && !out.contains(&h)
        {
            out.push(h);
        }
    }
    out
}

/// Text content of an HTML fragment (entities decoded, tags dropped).
pub fn html_text(html: &str) -> String {
    let mut out = String::new();
    for t in tokenize(html) {
        match t {
            Token::Text(s) => out.push_str(&decode_entities(s)),
            Token::Tag(name, _, _) if is_block(&name) || name == "br" => out.push('\n'),
            Token::Tag(..) => {}
        }
    }
    out
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "p" | "div"
            | "ul"
            | "ol"
            | "li"
            | "table"
            | "tr"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "pre"
            | "blockquote"
    )
}

/// An HTML fragment as Markdown. Handles the markup scanners use (paragraphs, line breaks,
/// lists, emphasis, links, code); other tags are dropped and their text kept. Text is escaped,
/// so the result never contains raw HTML.
pub fn html(html: &str) -> String {
    let mut out = String::new();
    let mut lists: Vec<(bool, usize)> = Vec::new(); // (ordered, counter)
    let mut pre = 0usize;
    let mut pre_text = String::new();
    let mut link: Option<(String, usize)> = None; // (href, start of text in out)
    for t in tokenize(html) {
        match t {
            Token::Text(s) => {
                let s = decode_entities(s);
                if pre > 0 {
                    pre_text.push_str(&s);
                    continue;
                }
                let mut collapsed = String::new();
                let mut space = false;
                for ch in s.chars() {
                    if ch.is_whitespace() {
                        space = true;
                        continue;
                    }
                    if space {
                        collapsed.push(' ');
                        space = false;
                    }
                    collapsed.push(ch);
                }
                if space {
                    collapsed.push(' ');
                }
                escape_inline(&collapsed, &mut out);
            }
            Token::Tag(name, closing, attrs) => match (name.as_str(), closing) {
                ("pre", false) => {
                    pre += 1;
                }
                ("pre", true) if pre > 0 => {
                    pre -= 1;
                    if pre == 0 {
                        out.push_str("\n\n");
                        out.push_str(&code_block(&pre_text));
                        out.push_str("\n\n");
                        pre_text.clear();
                    }
                }
                (_, _) if pre > 0 => {
                    if name == "br" {
                        pre_text.push('\n');
                    }
                }
                ("br", _) => out.push('\n'),
                ("p" | "div" | "table" | "blockquote", _) => out.push_str("\n\n"),
                ("tr", true) => out.push('\n'),
                ("td" | "th", true) => out.push(' '),
                ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", false) => out.push_str("\n\n**"),
                ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", true) => out.push_str("**\n\n"),
                ("ul", false) => {
                    lists.push((false, 0));
                    out.push('\n');
                }
                ("ol", false) => {
                    lists.push((true, 0));
                    out.push('\n');
                }
                ("ul" | "ol", true) => {
                    lists.pop();
                    out.push_str("\n\n");
                }
                ("li", false) => {
                    let depth = lists.len().saturating_sub(1).min(MAX_LIST_DEPTH);
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str(&"  ".repeat(depth));
                    match lists.last_mut() {
                        Some((true, n)) => {
                            *n += 1;
                            out.push_str(&format!("{n}. "));
                        }
                        _ => out.push_str("- "),
                    }
                }
                ("li", true) => out.push('\n'),
                ("b" | "strong", _) => out.push_str("**"),
                ("i" | "em", _) => out.push('*'),
                ("code" | "tt", _) => out.push('`'),
                ("a", false) => {
                    link = attribute(attrs, "href")
                        .filter(|h| {
                            h.starts_with("http://")
                                || h.starts_with("https://")
                                || h.starts_with("mailto:")
                        })
                        .map(|h| (h, out.len()));
                }
                ("a", true) => {
                    if let Some((href, start)) = link.take() {
                        let label = out[start..].trim().to_string();
                        out.truncate(start);
                        let plain_label = label.replace('\\', "");
                        let is_url = plain_label == href;
                        let href = encode_braces(&href);
                        if label.is_empty() || is_url {
                            out.push_str(&format!("<{}>", href.replace(['<', '>', ' '], "")));
                        } else {
                            out.push_str(&format!(
                                "[{label}]({})",
                                href.replace('(', "%28")
                                    .replace(')', "%29")
                                    .replace(' ', "%20")
                            ));
                        }
                    }
                }
                _ => {}
            },
        }
    }
    if pre > 0 && !pre_text.is_empty() {
        out.push_str("\n\n");
        out.push_str(&code_block(&pre_text));
    }
    // Lines inside a paragraph start without the space left from collapsed whitespace.
    let lines: Vec<&str> = out.lines().map(|l| l.trim_end_matches(' ')).collect();
    let joined = lines
        .iter()
        .map(|l| {
            let t = l.trim_start();
            let indent =
                if t.starts_with("- ") || t.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                    &l[..l.len() - t.len()]
                } else {
                    ""
                };
            let mut line = t.to_string();
            while line.contains("  ") {
                line = line.replace("  ", " ");
            }
            format!("{indent}{line}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    tidy(&joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_escaped() {
        assert_eq!(
            plain("Use <b>x</b> and *y*\n\n\n# not a heading\r\n- item"),
            "Use \\<b\\>x\\</b\\> and \\*y\\*\n\n\\# not a heading\n- item"
        );
    }

    #[test]
    fn code_blocks_cannot_be_closed() {
        assert_eq!(code_block("a"), "```\na\n```");
        assert_eq!(code_block("x ```` y"), "`````\nx ```` y\n`````");
    }

    #[test]
    fn entities() {
        assert_eq!(
            decode_entities("a &amp; b &lt;c&gt; &#65;&#x42; &bogus; &"),
            "a & b <c> AB &bogus; &"
        );
    }

    #[test]
    fn html_to_markdown() {
        let md = html(
            "<p>The <b>value</b> of the   <i>q</i> parameter is copied into the page.</p>\
             <p>Fix:<br>encode output</p><ul><li>one</li><li>two <code>&lt;x&gt;</code></li></ul>\
             <p>See <a href=\"https://example.org/a\">the guide</a> and \
             <a href=\"https://example.org/b\">https://example.org/b</a>.</p>\
             <script>alert(1)</script><pre>GET / HTTP/1.1\nHost: x</pre>",
        );
        assert_eq!(
            md,
            "The **value** of the *q* parameter is copied into the page.\n\n\
             Fix:\nencode output\n\n- one\n- two `\\<x\\>`\n\n\
             See [the guide](https://example.org/a) and <https://example.org/b>.\n\n\
             alert(1)\n\n```\nGET / HTTP/1.1\nHost: x\n```"
        );
        assert!(!md.contains("<script"));
    }

    #[test]
    fn ordered_lists_and_links() {
        assert_eq!(html("<ol><li>a</li><li>b</li></ol>"), "1. a\n2. b");
        assert_eq!(
            links(
                "<a href='https://x.test/1'>1</a> <a href=\"javascript:x\">2</a> <A HREF=https://x.test/1>"
            ),
            vec!["https://x.test/1"]
        );
        assert_eq!(html_text("<p>a &amp; b</p><p>c</p>").trim(), "a & b\n\nc");
        assert_eq!(html("1 < 2 and 3 > 2"), "1 \\< 2 and 3 \\> 2");
    }

    #[test]
    fn nested_lists_do_not_multiply_the_text() {
        // The indentation grew with the depth: 160 KB of nested lists became 400 MB.
        let md = html(&"<ul><li>x".repeat(20_000));
        assert!(md.len() < 2_000_000, "{} bytes", md.len());
        assert_eq!(html("<ul><li>a<ul><li>b</li></ul></li></ul>"), "- a\n  - b");
    }

    #[test]
    fn truncates() {
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("abcdef", 3), "abc\n[… shortened]");
    }
}
