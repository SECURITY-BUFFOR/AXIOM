//! The dynamic settings of AXIOM itself (ids, types and defaults as documented in
//! `docs/configuration.md`, "Dynamic settings").

use axiom_fields::{Field, FieldType};
use serde_json::{Value, json};

use crate::setting::Setting;

fn boolean(id: &str, default: bool, help: &str) -> Field {
    Field::new(id, FieldType::Boolean, label_of(id))
        .with_default(json!(default))
        .with_help(help)
}

fn typed(id: &str, t: FieldType, default: Value, help: &str) -> Field {
    Field::new(id, t, label_of(id))
        .with_default(default)
        .with_help(help)
}

fn text_list(id: &str, default: Value, help: &str) -> Field {
    Field::list(id, label_of(id), Field::new("", FieldType::String, ""))
        .with_default(default)
        .with_help(help)
}

/// `GUEST_USERS_CAN_EDIT_PROJECTS` → `Guest users can edit projects`; abbreviations keep their
/// usual spelling (`AI_AGENT_ENABLED` → `AI agent enabled`).
fn label_of(id: &str) -> String {
    let words: Vec<String> = id
        .split('_')
        .filter(|w| !w.is_empty())
        .enumerate()
        .map(|(i, w)| match w {
            "AI" | "PDF" | "OIDC" | "URL" | "SSO" | "MFA" => w.to_string(),
            "PDFS" => "PDFs".to_string(),
            "OAUTH" => "OAuth".to_string(),
            _ => {
                let lower = w.to_lowercase();
                let mut chars = lower.chars();
                match (i, chars.next()) {
                    (0, Some(c)) => c.to_uppercase().chain(chars).collect(),
                    _ => lower,
                }
            }
        })
        .collect();
    words.join(" ")
}

/// Every core setting, grouped as in the documentation.
pub fn core_settings() -> Vec<Setting> {
    let mut out = Vec::new();
    let mut group = |name: &str, fields: Vec<Field>| {
        out.extend(fields.into_iter().map(|f| Setting::new(f, name)));
    };

    group(
        "plugins",
        vec![text_list(
            "ENABLED_PLUGINS",
            json!(["scanimport", "mdexport"]),
            "Plugins that are switched on, by name or by plugin id. Changes take effect after a restart.",
        )],
    );

    group("other", vec![
        boolean(
            "ENABLE_PRIVATE_DESIGNS",
            false,
            "Lets users without the designer role create their own private designs, visible only to them. A project started from a private design gets its own copy, which the project members can see.",
        ),
        boolean(
            "COMPRESS_IMAGES",
            true,
            "Shrinks uploaded images to save space while keeping enough quality for printed reports.",
        ),
        boolean(
            "GENERATE_ACCESSIBLE_PDFS",
            false,
            "Produces tagged PDF/UA files that screen readers can navigate.",
        ),
        Field::list(
            "STATUS_DEFINITIONS",
            label_of("STATUS_DEFINITIONS"),
            Field::object("", "Status", vec![
                Field::new("id", FieldType::String, "Id"),
                Field::new("label", FieldType::String, "Label"),
                Field::new("icon", FieldType::String, "Icon"),
            ]),
        )
        .with_default(json!([
            {"id": "ready-for-review", "label": "Ready for review", "icon": "mdi-check"},
            {"id": "needs-improvement", "label": "Needs improvement", "icon": "mdi-exclamation-thick"}
        ]))
        .with_help(
            "Extra review states for sections and findings, each with an id, a label and an icon name. The states \"in-progress\" and \"finished\" always exist.",
        ),
    ]);

    group(
        "sharing",
        vec![
            boolean(
                "DISABLE_SHARING",
                false,
                "Turns off sharing of project notes through public links.",
            ),
            boolean(
                "SHARING_PASSWORD_REQUIRED",
                false,
                "Every shared note link must be protected by a password.",
            ),
            boolean(
                "SHARING_READONLY_REQUIRED",
                false,
                "Shared note links are always read-only, so nobody can edit notes through a public link.",
            ),
        ],
    );

    group(
        "language",
        vec![
            text_list(
                "PREFERRED_LANGUAGES",
                Value::Null,
                "Language codes offered in language menus, in display order. The first one is preselected for new items. Empty offers every supported language.",
            ),
            boolean(
                "SPELLCHECK_DICTIONARY_PER_USER",
                false,
                "Words added to the dictionary go into the personal dictionary of the user instead of the dictionary shared by everybody.",
            ),
            boolean(
                "SPELLCHECK_MODE_PICKY",
                false,
                "Asks the spell checker for its stricter style and grammar rules as well.",
            ),
            typed(
                "SPELLCHECK_LANGUAGETOOL_CONFIG",
                FieldType::Json,
                json!("{\"disabledRules\": \"TODO,TO_DO_HYPHEN\"}"),
                "LanguageTool options as JSON, sent with every check, for example to switch individual rules or rule categories on or off.",
            ),
        ],
    );

    let mut threshold = typed(
        "ARCHIVING_THRESHOLD",
        FieldType::Number,
        json!(2),
        "How many users with archive keys must take part to restore an archived project. The default of two keeps a four-eyes principle.",
    );
    threshold.minimum = Some(1.into());
    let mut archive_after = typed(
        "AUTOMATICALLY_ARCHIVE_PROJECTS_AFTER",
        FieldType::Number,
        Value::Null,
        "Number of days after which finished projects are archived automatically. Empty keeps them as they are.",
    );
    archive_after.minimum = Some(1.into());
    let mut delete_after = typed(
        "AUTOMATICALLY_DELETE_PROJECTS_AFTER",
        FieldType::Number,
        Value::Null,
        "Number of days after which finished and archived projects are deleted automatically. Empty never deletes them.",
    );
    delete_after.minimum = Some(1.into());
    group(
        "archiving",
        vec![
            threshold,
            boolean(
                "PROJECT_MEMBERS_CAN_ARCHIVE_PROJECTS",
                true,
                "Any member of a project may archive it and take part in restoring it. When off, only users with the archiver role can.",
            ),
            archive_after,
            delete_after,
        ],
    );

    group(
        "permissions",
        vec![
            boolean(
                "GUEST_USERS_CAN_EDIT_PROJECTS",
                true,
                "Guest users may change the content of projects they are a member of.",
            ),
            boolean(
                "GUEST_USERS_CAN_UPDATE_PROJECT_SETTINGS",
                true,
                "Guest users may change the settings of their projects, such as name, members and design.",
            ),
            boolean(
                "GUEST_USERS_CAN_CREATE_PROJECTS",
                true,
                "Guest users may start new projects.",
            ),
            boolean(
                "GUEST_USERS_CAN_DELETE_PROJECTS",
                true,
                "Guest users may delete projects they are a member of.",
            ),
            boolean(
                "GUEST_USERS_CAN_IMPORT_PROJECTS",
                false,
                "Guest users may import projects from archive files.",
            ),
            boolean(
                "GUEST_USERS_CAN_SEE_ALL_USERS",
                false,
                "Guest users may list every user of the instance, not only the members of their own projects.",
            ),
            boolean(
                "GUEST_USERS_CAN_SHARE_NOTES",
                false,
                "Guest users may create public links to project notes.",
            ),
        ],
    );

    out.extend([
        Setting::new(
            typed(
                "DEFAULT_AUTH_PROVIDER",
                FieldType::String,
                Value::Null,
                "Sign-in method used without asking when several are available; the login page sends users straight to it.",
            ),
            "auth",
        ),
        Setting::new(
            typed(
                "DEFAULT_REAUTH_PROVIDER",
                FieldType::String,
                Value::Null,
                "Sign-in method used when a user must confirm their identity again before a sensitive action.",
            ),
            "auth",
        ),
        Setting::new(
            typed(
                "OIDC_AUTHLIB_OAUTH_CLIENTS",
                FieldType::Json,
                Value::Null,
                "OpenID Connect providers as a JSON object keyed by provider id (client id, client secret, metadata URL and options).",
            ),
            "auth",
        )
        .secret(),
        Setting::new(
            boolean(
                "REMOTE_USER_AUTH_ENABLED",
                false,
                "Signs users in from a header set by an authenticating reverse proxy. Only safe when the proxy removes that header from client requests.",
            ),
            "auth",
        ),
        Setting::new(
            typed(
                "REMOTE_USER_AUTH_HEADER",
                FieldType::String,
                json!("Remote-User"),
                "Name of the request header that carries the user name for proxy sign-in.",
            ),
            "auth",
        ),
        Setting::new(
            boolean(
                "LOCAL_USER_AUTH_ENABLED",
                true,
                "Allows signing in with user name and password. Before turning it off, make sure every user has a single sign-on identity.",
            ),
            "auth",
        ),
        Setting::new(
            boolean(
                "FORGOT_PASSWORD_ENABLED",
                false,
                "Offers a password reset by email on the login page. Needs a mail server, password sign-in, and ALLOWED_HOSTS set to the real host name.",
            ),
            "auth",
        ),
    ]);

    let mut models = Field::list(
        "AI_AGENT_MODELS",
        label_of("AI_AGENT_MODELS"),
        Field::new("", FieldType::Json, "Model"),
    )
    .with_help(
        "Language models the assistant can use, one JSON object per model with provider, model name, endpoint and API key. OpenAI-compatible services, Anthropic, Mistral, DeepSeek and Ollama are supported.",
    );
    models.default = None;
    out.extend([
        Setting::new(
            boolean(
                "AI_AGENT_ENABLED",
                true,
                "Switches the AI assistant on or off for everybody. It also needs at least one configured model.",
            ),
            "ai_agent",
        ),
        Setting::new(models, "ai_agent"),
        Setting::new(
            typed(
                "AI_AGENT_DISCLAIMER",
                FieldType::String,
                json!("AI can make mistakes. Do not use without manual review."),
                "Notice shown next to the AI assistant.",
            ),
            "ai_agent",
        ),
        Setting::new(
            typed(
                "AI_AGENT_SYSTEM_PROMPT",
                FieldType::Markdown,
                Value::Null,
                "Additional instructions given to the AI assistant in every conversation.",
            ),
            "ai_agent",
        ),
    ]);
    out
}

#[cfg(test)]
mod label_tests {
    use super::label_of;

    #[test]
    fn labels_keep_abbreviations() {
        assert_eq!(
            label_of("GUEST_USERS_CAN_EDIT_PROJECTS"),
            "Guest users can edit projects"
        );
        assert_eq!(label_of("AI_AGENT_ENABLED"), "AI agent enabled");
        assert_eq!(
            label_of("GENERATE_ACCESSIBLE_PDFS"),
            "Generate accessible PDFs"
        );
        assert_eq!(
            label_of("OIDC_AUTHLIB_OAUTH_CLIENTS"),
            "OIDC authlib OAuth clients"
        );
    }
}
