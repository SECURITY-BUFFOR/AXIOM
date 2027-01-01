//! Turning scanner texts (plain text or small HTML fragments) into safe Markdown.

use std::collections::HashSet;

/// Deepest list level that is still indented further.
const MAX_LIST_DEPTH: usize = 10;

/// Longest character reference that is looked for (`&#x1F600;`, `&nbsp;`; the longest name in HTML
/// has 31 letters).
const MAX_REFERENCE: usize = 33;

/// Where the character reference that starts `text` (with its `&`) has its `;`.
fn reference_end(text: &str) -> Option<usize> {
    // Counted in bytes: the text may be cut inside a letter here, but never at a `;`.
    let end = text.bytes().take(MAX_REFERENCE).position(|b| b == b';')?;
    let name = &text[1..end];
    let name = name.strip_prefix('#').unwrap_or(name);
    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(end)
}

/// Characters that would start Markdown, raw HTML, a character reference, a template expression
/// (`{{ … }}`) or an attribute block (`{#id key=value}`) inside running text. Reports evaluate
/// expressions in Markdown, and scanner results quote what the scanned hosts answered.
fn escape_inline(text: &str, out: &mut String) {
    for (i, c) in text.char_indices() {
        if matches!(
            c,
            '\\' | '`' | '*' | '_' | '<' | '>' | '[' | ']' | '|' | '{'
        ) || (c == '&' && reference_end(&text[i..]).is_some())
        {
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

/// Text as code inside a line, which its content cannot end.
fn inline_code(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let runs = text.split(|c| c != '`').map(str::len);
    match runs.max().unwrap_or(0) {
        _ if text.is_empty() => String::new(),
        0 => format!("`{text}`"),
        longest => {
            let fence = "`".repeat(longest + 1);
            format!("{fence} {text} {fence}")
        }
    }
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
        let Some(end) = reference_end(rest) else {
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

/// Longest tag name that is recognised.
const MAX_TAG_NAME: usize = 20;

/// Name (lowercase), closing? and the text behind the name, when `text` starts with a tag.
fn tag_name(text: &str) -> Option<(String, bool, &str)> {
    let inner = text.strip_prefix('<')?;
    let name = inner.trim_start_matches('/');
    let end = name
        .bytes()
        .take(MAX_TAG_NAME + 1)
        .position(|b| !b.is_ascii_alphanumeric())
        .filter(|end| *end > 0)?;
    let rest = &name[end..];
    rest.starts_with(|c: char| c.is_whitespace() || c == '/' || c == '>')
        .then(|| {
            let closing = inner.starts_with('/');
            (name[..end].to_ascii_lowercase(), closing, rest)
        })
}

/// The pieces of an HTML fragment. They are not collected: a file may consist of `<` only.
struct Tokens<'a>(&'a str);

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        // Comments are dropped.
        while self.0.starts_with("<!--") {
            self.0 = self.0.find("-->").map_or("", |e| &self.0[e + 3..]);
        }
        let html = self.0;
        // The name comes first: only a tag is worth looking for its end.
        if let Some((name, closing, rest)) = tag_name(html) {
            let Some(end) = rest.find('>') else {
                self.0 = "";
                return Some(Token::Text(html));
            };
            self.0 = &rest[end + 1..];
            return Some(Token::Tag(name, closing, &rest[..end]));
        }
        // A `<` that starts no tag is text (e.g. "a < b").
        let first = html.chars().next()?.len_utf8();
        let end = html[first..].find('<').map_or(html.len(), |i| first + i);
        self.0 = &html[end..];
        Some(Token::Text(&html[..end]))
    }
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
    unique(Tokens(html).filter_map(|t| {
        match t {
            Token::Tag(name, false, attrs) if name == "a" => attribute(attrs, "href")
                .filter(|h| h.starts_with("http://") || h.starts_with("https://")),
            _ => None,
        }
    }))
}

/// The texts in the order in which they come first, each once.
pub fn unique(texts: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    texts
        .into_iter()
        .filter(|t| seen.insert(t.clone()))
        .collect()
}

/// Text content of an HTML fragment (entities decoded, tags dropped).
pub fn html_text(html: &str) -> String {
    let mut out = String::new();
    for t in Tokens(html) {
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

fn push_code(out: &mut String, code: Option<String>) {
    let code = inline_code(&code.unwrap_or_default());
    // Two pieces of code side by side would be read as one, with a wrong end.
    if !code.is_empty() && out.ends_with('`') {
        out.push(' ');
    }
    out.push_str(&code);
}

/// An HTML fragment as Markdown. Handles the markup scanners use (paragraphs, line breaks,
/// lists, emphasis, links, code); other tags are dropped and their text kept. Text is escaped,
/// so the result never contains raw HTML.
pub fn html(html: &str) -> String {
    let mut out = String::new();
    let mut lists: Vec<(bool, usize)> = Vec::new(); // (ordered, counter)
    let mut pre = 0usize;
    let mut pre_text = String::new();
    let mut code: Option<String> = None;
    let mut link: Option<(String, usize)> = None; // (href, start of text in out)
    for t in Tokens(html) {
        match t {
            Token::Text(s) => {
                let s = decode_entities(s);
                if pre > 0 {
                    pre_text.push_str(&s);
                    continue;
                }
                if let Some(code) = &mut code {
                    code.push_str(&s);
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
                ("code" | "tt", false) if code.is_none() => code = Some(String::new()),
                ("code" | "tt", true) => push_code(&mut out, code.take()),
                // Code has no markup inside, only words that belong apart.
                (name, _) if code.is_some() => {
                    if let Some(code) = &mut code
                        && (is_block(name) || name == "br")
                    {
                        code.push(' ');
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
    push_code(&mut out, code);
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
    fn letters_of_several_bytes_after_an_ampersand() {
        for n in 0..=14 {
            let s = format!("&{}ü x", "a".repeat(n));
            assert_eq!(decode_entities(&s), s);
        }
        assert_eq!(decode_entities("&quot;Łódź jest"), "\"Łódź jest");
        assert_eq!(decode_entities("&amp; abcdeü"), "& abcdeü");
        assert_eq!(decode_entities("&nbsp;12345’"), " 12345’");
    }

    #[test]
    fn a_long_run_of_angle_brackets_is_read_at_once() {
        let start = std::time::Instant::now();
        let md = html(&format!("{}>", "<".repeat(1_000_000)));
        assert_eq!(md.len(), 2 * 1_000_001);
        assert!(start.elapsed().as_secs() < 3, "{:?}", start.elapsed());
    }

    #[test]
    fn code_is_shown_as_it_is() {
        assert_eq!(html("<code>&lt;x&gt; a_b</code>"), "`<x> a_b`");
        assert_eq!(html("<code>{{ 7*7 }}</code>"), "`{{ 7*7 }}`");
        // The content cannot end the code, neither alone nor together with its neighbour.
        assert_eq!(html("<code>a`b</code>"), "`` a`b ``");
        assert_eq!(
            html("<code>a</code><code>x`{{ 7*7 }}</code>"),
            "`a` `` x`{{ 7*7 }} ``"
        );
        assert_eq!(html("a`<code>b</code>`c"), "a\\` `b`\\`c");
        assert_eq!(html("x<code> </code>y <code>open"), "xy `open`");
        assert_eq!(html("<code>a<p>b</p><b>c</b></code>"), "`a b c`");
    }

    #[test]
    fn references_that_were_encoded_twice_stay_visible() {
        assert_eq!(
            html("<p>&amp;lt;script&amp;gt; &amp; b</p>"),
            "\\&lt;script\\&gt; & b"
        );
        assert_eq!(
            plain("&#60; &copy; a & b; R&D"),
            "\\&#60; \\&copy; a & b; R&D"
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
             Fix:\nencode output\n\n- one\n- two `<x>`\n\n\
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
