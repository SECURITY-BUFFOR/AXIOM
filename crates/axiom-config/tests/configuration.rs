//! Dynamic configuration (S12): resolution, environment parsing, flags, updates, plugin
//! settings, and agreement with the reference in `settings.md`, which the documentation on the
//! website has, too.

use std::path::PathBuf;

use axiom_config::*;
use axiom_fields::{Field, FieldType};
use serde_json::{Map, Value, json};

fn docs_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/settings.md")
}

const DYNAMIC_HEADING: &str = "## Dynamic settings\n\n";

/// `(id, type, default cell)` of every row of the "Dynamic settings" tables.
fn documented_rows(docs: &str) -> Vec<(String, String, String)> {
    let start = docs
        .find(DYNAMIC_HEADING)
        .expect("Dynamic settings heading");
    docs[start..]
        .lines()
        .filter(|l| l.starts_with("| `"))
        .map(|l| {
            let cells: Vec<&str> = l.trim_matches('|').split(" | ").map(str::trim).collect();
            (
                cells[0].trim_matches('`').to_string(),
                cells[1].to_string(),
                cells[2].to_string(),
            )
        })
        .collect()
}

#[test]
fn every_documented_setting_exists_with_type_and_default() {
    let docs = std::fs::read_to_string(docs_path()).unwrap();
    let rows = documented_rows(&docs);
    assert_eq!(rows.len(), 34, "number of documented dynamic settings");
    let config = Configuration::default();
    for (id, ty, default) in &rows {
        let s = config
            .setting(id)
            .unwrap_or_else(|| panic!("{id} is not defined"));
        assert_eq!(s.field.field_type.as_str(), ty, "{id}: type");
        let want: Value = if default.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(default.trim_matches('`').replace("\\|", "|").as_str())
                .unwrap_or_else(|e| panic!("{id}: default {default}: {e}"))
        };
        assert_eq!(s.default_value(), want, "{id}: default");
        assert!(
            s.field.help_text.as_deref().is_some_and(|h| !h.is_empty()),
            "{id}: description"
        );
    }
    // Nothing undocumented.
    let documented: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    for s in core_settings().iter().filter(|s| !s.internal) {
        assert!(documented.contains(&s.id()), "{} is not documented", s.id());
    }
}

#[test]
fn the_reference_is_generated_from_the_definitions() {
    let path = docs_path();
    let docs = std::fs::read_to_string(&path).unwrap();
    let start = docs.find(DYNAMIC_HEADING).unwrap() + DYNAMIC_HEADING.len();
    let generated = core_settings_markdown();
    if std::env::var("AXIOM_UPDATE_CONFIG_DOCS").as_deref() == Ok("1") {
        std::fs::write(&path, format!("{}{}", &docs[..start], generated)).unwrap();
        return;
    }
    assert_eq!(
        &docs[start..],
        generated,
        "tests/settings.md is out of date; run this test with AXIOM_UPDATE_CONFIG_DOCS=1"
    );
}

#[test]
fn resolution_order_env_then_database_then_default() {
    let config = Configuration::with_env([("COMPRESS_IMAGES", "false")]);
    // Default.
    assert_eq!(
        config.get_with_source("ARCHIVING_THRESHOLD"),
        Some((json!(2), Source::Default))
    );
    // Database beats default.
    config.set_db_values([
        ("ARCHIVING_THRESHOLD", json!(3)),
        ("COMPRESS_IMAGES", json!(true)),
    ]);
    assert_eq!(
        config.get_with_source("ARCHIVING_THRESHOLD"),
        Some((json!(3), Source::Database))
    );
    // Environment beats database.
    assert_eq!(
        config.get_with_source("COMPRESS_IMAGES"),
        Some((json!(false), Source::Environment))
    );
    assert!(config.is_set_in_env("COMPRESS_IMAGES"));
    assert!(!config.is_set_in_env("ARCHIVING_THRESHOLD"));
    // Reloading replaces the database layer.
    config.set_db_values(Vec::<(String, Value)>::new());
    assert_eq!(config.source("ARCHIVING_THRESHOLD"), Some(Source::Default));
    assert_eq!(config.source("NOPE"), None);
    assert_eq!(config.get("NOPE"), Value::Null);
}

#[test]
fn stored_values_of_the_wrong_shape_are_ignored() {
    let config = Configuration::default();
    config.set_db_values([
        ("COMPRESS_IMAGES", json!("yes")),
        ("ENABLED_PLUGINS", json!("scanimport")),
        ("ARCHIVING_THRESHOLD", json!(0)),
    ]);
    assert!(config.get_bool("COMPRESS_IMAGES"));
    assert_eq!(
        config.get_str_list("ENABLED_PLUGINS"),
        ["scanimport", "mdexport"]
    );
    // Right shape but out of bounds: used, and reported.
    assert_eq!(config.get_u64("ARCHIVING_THRESHOLD"), Some(0));
    let problems = config.problems();
    assert_eq!(problems.len(), 3, "{problems:?}");
    assert!(
        problems
            .iter()
            .any(|p| p.starts_with("ARCHIVING_THRESHOLD"))
    );
}

#[test]
fn environment_values_are_parsed_by_type() {
    let bool_cases = [
        ("true", Some(true)),
        ("TRUE", Some(true)),
        ("1", Some(true)),
        ("yes", Some(true)),
        ("On", Some(true)),
        ("false", Some(false)),
        ("0", Some(false)),
        ("no", Some(false)),
        ("off", Some(false)),
        ("OFF", Some(false)),
        ("y", Some(true)),
        ("T", Some(true)),
        ("n", Some(false)),
        ("f", Some(false)),
        ("maybe", None),
        ("2", None),
    ];
    for (raw, want) in bool_cases {
        let config = Configuration::with_env([("DISABLE_SHARING", raw)]);
        match want {
            Some(b) => assert_eq!(
                config.get_with_source("DISABLE_SHARING"),
                Some((json!(b), Source::Environment)),
                "{raw}"
            ),
            None => {
                assert_eq!(
                    config.source("DISABLE_SHARING"),
                    Some(Source::Default),
                    "{raw}"
                );
                assert!(
                    config.env_problems(None)[0].starts_with("DISABLE_SHARING"),
                    "{raw}"
                );
            }
        }
    }

    type Case = (&'static str, &'static str, Option<Value>);
    let cases: Vec<Case> = vec![
        ("ARCHIVING_THRESHOLD", "3", Some(json!(3))),
        ("ARCHIVING_THRESHOLD", " 4 ", Some(json!(4))),
        (
            "AUTOMATICALLY_ARCHIVE_PROJECTS_AFTER",
            "30.5",
            Some(json!(30.5)),
        ),
        ("ARCHIVING_THRESHOLD", "three", None),
        ("ARCHIVING_THRESHOLD", "0", None),
        ("ENABLED_PLUGINS", "[\"a\", \"b\"]", Some(json!(["a", "b"]))),
        ("ENABLED_PLUGINS", "a, b,,c", Some(json!(["a", "b", "c"]))),
        ("ENABLED_PLUGINS", "[\"a\", 1]", None),
        ("ENABLED_PLUGINS", "[broken", None),
        (
            "STATUS_DEFINITIONS",
            "[{\"id\": \"x\", \"label\": \"X\", \"icon\": \"mdi-x\"}]",
            Some(json!([{"id": "x", "label": "X", "icon": "mdi-x"}])),
        ),
        ("STATUS_DEFINITIONS", "x,y", None),
        ("STATUS_DEFINITIONS", "{\"id\": \"x\"}", None),
        (
            "OIDC_AUTHLIB_OAUTH_CLIENTS",
            "{\"p\": {\"client_id\": \"c\"}}",
            Some(json!("{\"p\": {\"client_id\": \"c\"}}")),
        ),
        ("OIDC_AUTHLIB_OAUTH_CLIENTS", "{not json", None),
        ("REMOTE_USER_AUTH_HEADER", "X-User", Some(json!("X-User"))),
        (
            "AI_AGENT_SYSTEM_PROMPT",
            "Be *brief*.",
            Some(json!("Be *brief*.")),
        ),
        (
            "AI_AGENT_MODELS",
            "[{\"id\": \"m\"}]",
            Some(json!([{"id": "m"}])),
        ),
    ];
    for (id, raw, want) in cases {
        let config = Configuration::with_env([(id, raw)]);
        match want {
            Some(v) => {
                assert_eq!(
                    config.get_with_source(id),
                    Some((v, Source::Environment)),
                    "{id}={raw}"
                );
                assert!(config.env_problems(None).is_empty(), "{id}={raw}");
            }
            None => {
                assert!(!config.is_set_in_env(id), "{id}={raw}");
                assert_eq!(config.env_problems(None).len(), 1, "{id}={raw}");
            }
        }
    }
    // Empty values count as unset.
    let config = Configuration::with_env([("COMPRESS_IMAGES", "  ")]);
    assert_eq!(config.source("COMPRESS_IMAGES"), Some(Source::Default));
    assert!(config.env_problems(None).is_empty());
}

#[test]
fn typed_getters() {
    let config = Configuration::default();
    config.set_db_values([
        (
            "OIDC_AUTHLIB_OAUTH_CLIENTS",
            json!("{\"azure\": {\"label\": \"Microsoft\"}}"),
        ),
        ("AI_AGENT_MODELS", json!(["{\"id\": \"a\"}", {"id": "b"}])),
        ("AUTOMATICALLY_DELETE_PROJECTS_AFTER", json!(90)),
    ]);
    assert!(config.get_bool("AI_AGENT_ENABLED"));
    assert!(!config.get_bool("ENABLE_PRIVATE_DESIGNS"));
    assert!(!config.get_bool("AI_AGENT_DISCLAIMER"));
    assert_eq!(
        config.get_str("REMOTE_USER_AUTH_HEADER").as_deref(),
        Some("Remote-User")
    );
    assert_eq!(config.get_str("DEFAULT_AUTH_PROVIDER"), None);
    assert_eq!(
        config.get_str_list("PREFERRED_LANGUAGES"),
        Vec::<String>::new()
    );
    assert_eq!(config.get_u64("ARCHIVING_THRESHOLD"), Some(2));
    assert_eq!(
        config.get_f64("AUTOMATICALLY_DELETE_PROJECTS_AFTER"),
        Some(90.0)
    );
    assert_eq!(config.get_u64("AUTOMATICALLY_ARCHIVE_PROJECTS_AFTER"), None);
    assert_eq!(
        config.get_json("OIDC_AUTHLIB_OAUTH_CLIENTS"),
        Some(json!({"azure": {"label": "Microsoft"}}))
    );
    assert_eq!(
        config.get_json("SPELLCHECK_LANGUAGETOOL_CONFIG"),
        Some(json!({"disabledRules": "TODO,TO_DO_HYPHEN"}))
    );
    assert_eq!(
        config.get("AI_AGENT_MODELS").as_array().map(Vec::len),
        Some(2)
    );

    #[derive(serde::Deserialize, PartialEq, Debug)]
    struct Status {
        id: String,
        label: String,
        icon: String,
    }
    let statuses: Vec<Status> = config.get_as("STATUS_DEFINITIONS").unwrap();
    assert_eq!(statuses[0].id, "ready-for-review");
    let clients: Map<String, Value> = config.get_as("OIDC_AUTHLIB_OAUTH_CLIENTS").unwrap();
    assert!(clients.contains_key("azure"));
}

fn request(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

#[test]
fn updates_are_validated() {
    let config = Configuration::with_env([("LOCAL_USER_AUTH_ENABLED", "true")]);
    type Case = (
        Value,
        Result<Vec<(&'static str, Option<Value>)>, Vec<&'static str>>,
    );
    let cases: Vec<Case> = vec![
        (
            json!({"COMPRESS_IMAGES": false}),
            Ok(vec![("COMPRESS_IMAGES", Some(json!(false)))]),
        ),
        (
            json!({"COMPRESS_IMAGES": null}),
            Ok(vec![("COMPRESS_IMAGES", None)]),
        ),
        (
            json!({"COMPRESS_IMAGES": "false"}),
            Err(vec!["COMPRESS_IMAGES"]),
        ),
        (
            json!({"ARCHIVING_THRESHOLD": 0}),
            Err(vec!["ARCHIVING_THRESHOLD"]),
        ),
        (
            json!({"ARCHIVING_THRESHOLD": 5}),
            Ok(vec![("ARCHIVING_THRESHOLD", Some(json!(5)))]),
        ),
        (
            json!({"ENABLED_PLUGINS": ["a", 2]}),
            Err(vec!["ENABLED_PLUGINS"]),
        ),
        (
            json!({"STATUS_DEFINITIONS": [{"id": "x", "label": "X", "icon": 3}]}),
            Err(vec!["STATUS_DEFINITIONS"]),
        ),
        (
            json!({"SPELLCHECK_LANGUAGETOOL_CONFIG": "{oops"}),
            Err(vec!["SPELLCHECK_LANGUAGETOOL_CONFIG"]),
        ),
        (
            json!({"SPELLCHECK_LANGUAGETOOL_CONFIG": "{\"level\": \"picky\"}"}),
            Ok(vec![(
                "SPELLCHECK_LANGUAGETOOL_CONFIG",
                Some(json!("{\"level\": \"picky\"}")),
            )]),
        ),
        (json!({"NOT_A_SETTING": 1}), Err(vec!["NOT_A_SETTING"])),
        (
            json!({"LOCAL_USER_AUTH_ENABLED": false}),
            Err(vec!["LOCAL_USER_AUTH_ENABLED"]),
        ),
        (
            json!({"REMOTE_USER_AUTH_ENABLED": true}),
            Ok(vec![("REMOTE_USER_AUTH_ENABLED", Some(json!(true)))]),
        ),
        (
            json!({"OIDC_AUTHLIB_OAUTH_CLIENTS": SECRET_PLACEHOLDER}),
            Ok(vec![]),
        ),
        (
            json!({"COMPRESS_IMAGES": true, "NOT_A_SETTING": 1, "ARCHIVING_THRESHOLD": "2"}),
            Err(vec!["NOT_A_SETTING", "ARCHIVING_THRESHOLD"]),
        ),
    ];
    for (req, want) in cases {
        let got = config.validate_update(&request(req.clone()));
        match (got, want) {
            (Ok(changes), Ok(want)) => {
                let got: Vec<(&str, Option<Value>)> = changes
                    .iter()
                    .map(|c| (c.id.as_str(), c.value.clone()))
                    .collect();
                assert_eq!(got, want, "{req}");
            }
            (Err(errors), Err(want)) => {
                let ids: Vec<&str> = errors.0.iter().map(|e| e.setting_id()).collect();
                assert_eq!(ids, want, "{req}");
                let fields = errors.to_field_errors();
                for id in want {
                    assert!(
                        fields[id][0].as_str().is_some_and(|m| !m.is_empty()),
                        "{req}"
                    );
                }
            }
            (got, want) => panic!("{req}: got {got:?}, want {want:?}"),
        }
    }
    // Validation does not change anything.
    assert_eq!(config.source("COMPRESS_IMAGES"), Some(Source::Default));
}

#[test]
fn update_applies_changes_and_reset_returns_to_default() {
    let config = Configuration::default();
    let changes = config
        .update(&request(
            json!({"ENABLE_PRIVATE_DESIGNS": true, "PREFERRED_LANGUAGES": ["de-DE", "en-US"]}),
        ))
        .unwrap();
    assert_eq!(changes.len(), 2);
    assert!(config.get_bool("ENABLE_PRIVATE_DESIGNS"));
    assert_eq!(
        config.get_str_list("PREFERRED_LANGUAGES"),
        ["de-DE", "en-US"]
    );
    config
        .update(&request(json!({"ENABLE_PRIVATE_DESIGNS": null})))
        .unwrap();
    assert!(!config.get_bool("ENABLE_PRIVATE_DESIGNS"));
    // A failed update applies nothing.
    assert!(
        config
            .update(&request(
                json!({"COMPRESS_IMAGES": false, "ARCHIVING_THRESHOLD": "x"})
            ))
            .is_err()
    );
    assert!(config.get_bool("COMPRESS_IMAGES"));
}

#[test]
fn remote_user_settings_come_from_the_database_too() {
    let config = Configuration::default();
    config.set_db_values([
        ("REMOTE_USER_AUTH_ENABLED", json!(true)),
        ("REMOTE_USER_AUTH_HEADER", json!("X-Proxy-User")),
    ]);
    assert!(config.get_bool("REMOTE_USER_AUTH_ENABLED"));
    assert_eq!(
        config.get_str("REMOTE_USER_AUTH_HEADER").as_deref(),
        Some("X-Proxy-User")
    );
    let config = Configuration::with_env([("REMOTE_USER_AUTH_ENABLED", "on")]);
    assert!(config.get_bool("REMOTE_USER_AUTH_ENABLED"));
}

#[test]
fn env_only_settings_ignore_database_values() {
    let config = Configuration::default();
    config
        .register_plugin_settings(
            "envonly-id",
            "envonly",
            vec![
                Field::new("PLUGIN_ENVONLY_FLAG", FieldType::Boolean, "Flag")
                    .with_default(json!(false))
                    .with_extra_info("env_only", json!(true)),
            ],
        )
        .unwrap();
    config.set_db_values([("PLUGIN_ENVONLY_FLAG", json!(true))]);
    assert!(!config.get_bool("PLUGIN_ENVONLY_FLAG"));
    assert_eq!(
        config
            .validate_update(
                &json!({"PLUGIN_ENVONLY_FLAG": true})
                    .as_object()
                    .unwrap()
                    .clone()
            )
            .map_err(|e| e.0),
        Err(vec![ConfigError::EnvironmentOnly(
            "PLUGIN_ENVONLY_FLAG".into()
        )])
    );
    let config = Configuration::with_env([("PLUGIN_ENVONLY_FLAG", "on")]);
    config
        .register_plugin_settings(
            "envonly-id",
            "envonly",
            vec![
                Field::new("PLUGIN_ENVONLY_FLAG", FieldType::Boolean, "Flag")
                    .with_default(json!(false))
                    .with_extra_info("env_only", json!(true)),
            ],
        )
        .unwrap();
    assert!(config.get_bool("PLUGIN_ENVONLY_FLAG"));
}

#[test]
fn api_views_hide_secrets_and_internal_settings() {
    let config = Configuration::with_env([("DISABLE_SHARING", "yes")]);
    config.set_db_values([(
        "OIDC_AUTHLIB_OAUTH_CLIENTS",
        json!("{\"p\": {\"client_secret\": \"s3cr3t\"}}"),
    )]);
    let values = config.values_json();
    assert_eq!(
        values["OIDC_AUTHLIB_OAUTH_CLIENTS"],
        json!(SECRET_PLACEHOLDER)
    );
    assert!(!Value::Object(values.clone()).to_string().contains("s3cr3t"));
    assert_eq!(values["DISABLE_SHARING"], json!(true));
    assert_eq!(values.len(), 34);

    let def = config.definition_json();
    let core = def["core"].as_array().unwrap();
    assert_eq!(core.len(), 34);
    assert_eq!(def["plugins"], json!([]));
    let entry = |id: &str| core.iter().find(|e| e["id"] == id).unwrap().clone();
    let sharing = entry("DISABLE_SHARING");
    assert_eq!(
        (sharing["set_in_env"].clone(), sharing["read_only"].clone()),
        (json!(true), json!(true))
    );
    assert_eq!(sharing["type"], json!("boolean"));
    assert_eq!(sharing["group"], json!("sharing"));
    let remote = entry("REMOTE_USER_AUTH_ENABLED");
    assert_eq!(
        (
            remote["set_in_env"].clone(),
            remote["read_only"].clone(),
            remote["env_only"].clone()
        ),
        (json!(false), json!(false), json!(false))
    );
    assert_eq!(entry("OIDC_AUTHLIB_OAUTH_CLIENTS")["secret"], json!(true));
    assert_eq!(
        entry("STATUS_DEFINITIONS")["items"]["properties"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    // An unset secret shows as unset, not as the placeholder.
    let fresh = Configuration::default();
    assert_eq!(
        fresh.values_json()["OIDC_AUTHLIB_OAUTH_CLIENTS"],
        Value::Null
    );
}

#[test]
fn plugin_settings() {
    let config = Configuration::with_env([("PLUGIN_DEMO_LIMIT", "7")]);
    // Values stored before the plugin registers are kept and used afterwards.
    config.set_db_values([("PLUGIN_DEMO_GREETING", json!("Howdy"))]);
    assert_eq!(config.get("PLUGIN_DEMO_GREETING"), Value::Null);

    let fields = vec![
        Field::new("PLUGIN_DEMO_GREETING", FieldType::String, "Greeting")
            .with_default(json!("Hello")),
        Field::new("PLUGIN_DEMO_LIMIT", FieldType::Number, "Limit").with_default(json!(1)),
        Field::new("PLUGIN_DEMO_TOKEN", FieldType::String, "Token")
            .with_extra_info("secret", json!(true)),
        Field::new("PLUGIN_DEMO_STATE", FieldType::Json, "State")
            .with_extra_info("internal", json!(true)),
    ];
    config
        .register_plugin_settings("demo-id", "demo", fields.clone())
        .unwrap();
    assert_eq!(
        config.get_str("PLUGIN_DEMO_GREETING").as_deref(),
        Some("Howdy")
    );
    assert_eq!(
        config.get_with_source("PLUGIN_DEMO_LIMIT"),
        Some((json!(7), Source::Environment))
    );
    let token = config.setting("PLUGIN_DEMO_TOKEN").unwrap();
    assert!(token.secret && token.plugin.as_deref() == Some("demo-id") && token.group == "demo");
    assert!(config.setting("PLUGIN_DEMO_STATE").unwrap().internal);

    let def = config.definition_json();
    let ids: Vec<&str> = def["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "PLUGIN_DEMO_GREETING",
            "PLUGIN_DEMO_LIMIT",
            "PLUGIN_DEMO_TOKEN"
        ]
    );
    assert!(!config.values_json().contains_key("PLUGIN_DEMO_STATE"));
    assert!(
        config
            .validate_update(&request(json!({"PLUGIN_DEMO_STATE": "{}"})))
            .is_err()
    );
    assert!(
        config
            .validate_update(&request(json!({"PLUGIN_DEMO_GREETING": "Hi"})))
            .is_ok()
    );

    // Registering again replaces the plugin's settings.
    config
        .register_plugin_settings("demo-id", "demo", fields[..1].to_vec())
        .unwrap();
    assert!(config.setting("PLUGIN_DEMO_LIMIT").is_none());
    assert!(!config.is_set_in_env("PLUGIN_DEMO_LIMIT"));

    // Clashes and invalid definitions are rejected.
    let clash = vec![Field::new("COMPRESS_IMAGES", FieldType::Boolean, "x")];
    assert!(matches!(
        config.register_plugin_settings("other", "o", clash),
        Err(ConfigError::InvalidDefinition(_))
    ));
    let taken = vec![Field::new("PLUGIN_DEMO_GREETING", FieldType::String, "x")];
    assert!(
        config
            .register_plugin_settings("other", "o", taken)
            .is_err()
    );
    let invalid = vec![Field::new("bad id", FieldType::String, "x")];
    assert!(
        config
            .register_plugin_settings("other", "o", invalid)
            .is_err()
    );
    let no_choices = vec![Field::new("PLUGIN_X", FieldType::Enum, "x")];
    assert!(
        config
            .register_plugin_settings("other", "o", no_choices)
            .is_err()
    );
    assert!(config.setting("COMPRESS_IMAGES").unwrap().plugin.is_none());
}

#[test]
fn setting_flags_round_trip_through_plain_fields() {
    for s in core_settings() {
        let back = Setting::from_field(s.to_field(), "ignored");
        assert_eq!(back.group, s.group);
        assert_eq!(
            (
                back.env_only,
                back.secret,
                back.internal,
                back.plugin.clone()
            ),
            (s.env_only, s.secret, s.internal, s.plugin.clone())
        );
    }
    // Core setting definitions are valid fields.
    let fields: Vec<Field> = core_settings().into_iter().map(|s| s.field).collect();
    axiom_fields::validate_field_list(&fields, "core").unwrap();
}

#[test]
fn configuration_is_shared_between_threads() {
    let config = std::sync::Arc::new(Configuration::default());
    let handles: Vec<_> = (0..4)
        .map(|i| {
            let c = config.clone();
            std::thread::spawn(move || {
                c.set_db_values([("ARCHIVING_THRESHOLD", json!(i + 1))]);
                c.get_u64("ARCHIVING_THRESHOLD").unwrap()
            })
        })
        .collect();
    for h in handles {
        assert!((1..=4).contains(&h.join().unwrap()));
    }
}
