//! Finding templates for issues: by tag `import:<tool>:<check id>` first, then by title.
//!
//! When several templates match, the most used one wins (then the newest).

use std::collections::HashMap;

use axiom_core::access::Caller;
use axiom_core::pagination::PageRequest;
use axiom_core::templates::{Template, TemplateService};
use axiom_core::{ApiError, AppContext};
use axiom_db::templates::TemplateListFilter;
use serde_json::Value;

use super::model::{Issue, normalise};

/// Tag prefix for templates written for this importer.
pub const TAG_PREFIX: &str = "import";

/// How a template was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MatchedBy {
    Tag(String),
    Title,
}

/// Tags that link a template to an issue, preferred first.
pub fn tags_for(issue: &Issue) -> Vec<String> {
    let tool = issue.tool.key();
    issue
        .check_ids
        .iter()
        .map(|id| format!("{TAG_PREFIX}:{tool}:{id}").to_lowercase())
        .collect()
}

/// The tag to give a template so it is used for an issue.
pub fn suggested_tag(issue: &Issue) -> String {
    format!("{TAG_PREFIX}:{}:{}", issue.tool.key(), issue.check_ids[0])
}

/// The template library, loaded once per request.
pub struct Library {
    /// Most used first.
    templates: Vec<Template>,
    /// The first template with a tag or a title.
    tags: HashMap<String, usize>,
    titles: HashMap<String, usize>,
}

impl Library {
    pub async fn load(ctx: &AppContext, caller: &Caller) -> Result<Self, ApiError> {
        let filter = TemplateListFilter {
            ordering: Some("-usage".into()),
            ..Default::default()
        };
        let page = TemplateService::list(
            ctx,
            caller,
            &filter,
            PageRequest {
                offset: 0,
                limit: 1_000_000,
            },
        )
        .await?;
        Ok(Self::new(page.items))
    }

    pub fn new(templates: Vec<Template>) -> Self {
        let mut tags = HashMap::new();
        let mut titles = HashMap::new();
        for (i, t) in templates.iter().enumerate() {
            for tag in &t.row.tags {
                tags.entry(tag.trim().to_lowercase()).or_insert(i);
            }
            let names = t.translations.iter().filter_map(|tr| tr.data.get("title"));
            for title in names.filter_map(Value::as_str) {
                titles.entry(normalise(title)).or_insert(i);
            }
        }
        Self {
            templates,
            tags,
            titles,
        }
    }

    pub fn find(&self, issue: &Issue) -> Option<(&Template, MatchedBy)> {
        for tag in tags_for(issue) {
            if let Some(i) = self.tags.get(&tag) {
                return Some((&self.templates[*i], MatchedBy::Tag(tag)));
            }
        }
        let title = Some(normalise(&issue.title)).filter(|t| !t.is_empty())?;
        let i = self.titles.get(&title)?;
        Some((&self.templates[*i], MatchedBy::Title))
    }
}

#[cfg(test)]
mod tests {
    use axiom_core::templates::Translation;
    use axiom_cvss::Level;
    use axiom_db::templates::{TemplateRow, TranslationRow};
    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::builtin::scans::model::Tool;

    fn template(tags: &[&str], title: &str) -> Template {
        let id = Uuid::new_v4();
        let now = chrono::Utc::now();
        Template {
            row: TemplateRow {
                id,
                created: now,
                updated: now,
                tags: tags.iter().map(|t| t.to_string()).collect(),
                usage_count: 0,
                search_dirty: false,
                source: "created".into(),
                copy_of_id: None,
            },
            translations: vec![Translation {
                row: TranslationRow {
                    id: Uuid::new_v4(),
                    template_id: id,
                    created: now,
                    updated: now,
                    language: "en-US".into(),
                    is_main: true,
                    status: "finished".into(),
                    data: Vec::new(),
                },
                data: json!({"title": title}).as_object().unwrap().clone(),
            }],
        }
    }

    fn issue(ids: &[&str], title: &str) -> Issue {
        Issue {
            key: String::new(),
            tool: Tool::Zap,
            check_ids: ids.iter().map(|s| s.to_string()).collect(),
            title: title.into(),
            level: Level::Low,
            cvss: None,
            locations: vec![],
            summary: String::new(),
            description: String::new(),
            remediation: String::new(),
            references: vec![],
            evidence: vec![],
        }
    }

    #[test]
    fn tags_before_titles() {
        let lib = Library::new(vec![
            template(&["web"], "Missing CSP header"),
            template(&["scanimport:zap:10038-2"], "Former tag"),
            template(&["import:zap:10038"], "Plugin tagged"),
            template(&["Import:ZAP:10038-1"], "Tagged variant"),
        ]);
        let (t, by) = lib
            .find(&issue(&["10038-1", "10038"], "Missing CSP header"))
            .unwrap();
        assert_eq!(by, MatchedBy::Tag("import:zap:10038-1".into()));
        assert_eq!(t.translations[0].data["title"], "Tagged variant");
        let (t, by) = lib.find(&issue(&["10038-2", "10038"], "x")).unwrap();
        // The former importer's tag prefix is not recognised; the next check id is.
        assert_eq!(by, MatchedBy::Tag("import:zap:10038".into()));
        assert_eq!(t.translations[0].data["title"], "Plugin tagged");
        assert!(lib.find(&issue(&["10038-2"], "Former tag x")).is_none());
        let (t, by) = lib.find(&issue(&["1"], "missing  CSP\nheader")).unwrap();
        assert_eq!(by, MatchedBy::Title);
        assert_eq!(t.row.tags, vec!["web"]);
        assert!(lib.find(&issue(&["1"], "Other")).is_none());
        assert_eq!(
            suggested_tag(&issue(&["10038-1", "10038"], "")),
            "import:zap:10038-1"
        );
    }
}
