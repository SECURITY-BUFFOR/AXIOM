//! Markdown-only documents (notes PDF export, spec S10): a fixed minimal template rendered
//! with the same pipeline as reports.

use serde_json::json;

use crate::host::Job;

/// One part of a markdown document (for example one note).
#[derive(Clone, Debug)]
pub struct MarkdownPart {
    /// Heading above the text; empty for none.
    pub title: String,
    /// Heading level 1–6 (nesting of notes).
    pub level: u8,
    pub text: String,
}

const TEMPLATE: &str = r#"<teleport to="head"><title>{{ data.document.title }}</title><meta name="axiom-filename" :content="data.document.filename"></teleport>
<section v-for="(part, index) in data.document.parts" :key="index" class="md-part">
  <component :is="'h' + part.level" v-if="part.title" class="md-part-title">{{ part.title }}</component>
  <markdown :text="part.text" />
</section>"#;

const STYLES: &str = r#"@import "/assets/global/base.css";
@page {
  size: A4;
  margin: 2cm 2cm 2.5cm 2cm;
  @bottom-right { content: counter(page) " / " counter(pages); font-size: 9pt; color: #666; }
}
.md-part-title { margin-top: 0.6em; }
.md-part + .md-part { margin-top: 1.5em; }
img { max-width: 100%; }
"#;

/// The job for a markdown document. `filename` becomes the download name (without `.pdf`).
pub fn markdown_job(
    title: &str,
    filename: &str,
    parts: &[MarkdownPart],
    language: Option<&str>,
) -> Job {
    let language = language.unwrap_or("en").to_string();
    Job {
        template: TEMPLATE.to_string(),
        styles: Some(STYLES.to_string()),
        data: json!({
            "document": {
                "title": title,
                "filename": filename,
                "parts": parts.iter().map(|p| json!({
                    "title": p.title,
                    "level": p.level.clamp(1, 6),
                    "text": p.text,
                })).collect::<Vec<_>>(),
            },
            "report": {"title": title, "language": language},
            "finding_groups": [],
            "pentesters": [],
        }),
        language: Some(language),
    }
}
