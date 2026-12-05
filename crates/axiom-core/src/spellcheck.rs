//! Spell checking through a LanguageTool server (`SPELLCHECK_URL`).
//!
//! The editor sends its text as LanguageTool "annotation" data (prose as `text`, markdown
//! syntax as `markup`); AXIOM passes it on with the configured options
//! (`SPELLCHECK_LANGUAGETOOL_CONFIG`, `SPELLCHECK_MODE_PICKY`) and returns LanguageTool's
//! answer. Words added to the dictionary go into one dictionary shared by everybody, or into
//! a dictionary per user with `SPELLCHECK_DICTIONARY_PER_USER`. LanguageTool keeps dictionaries
//! per `username`; the `apiKey` sent with it is derived from `SECRET_KEY` so that a
//! LanguageTool server set up for AXIOM can tell AXIOM's requests apart.
//!
//! Without `SPELLCHECK_URL` the endpoints answer 503 `spellcheck_unavailable`; the public
//! settings tell the web interface not to offer spell checking then.

use std::time::Duration;

use serde_json::{Map, Value};

use crate::access::Caller;
use crate::{ApiError, AppContext};

/// Dictionary name of the shared dictionary.
const SHARED_DICTIONARY: &str = "languagetool";
const TIMEOUT: Duration = Duration::from_secs(30);
/// Longest word accepted for the dictionary.
const MAX_WORD_CHARS: usize = 100;

fn base_url(ctx: &AppContext) -> Result<String, ApiError> {
    ctx.settings
        .spellcheck_url
        .as_deref()
        .map(|u| u.trim_end_matches('/').to_string())
        .filter(|u| !u.is_empty())
        .ok_or_else(|| {
            ApiError::new(
                503,
                "Spell checking is not available: no LanguageTool server is configured (SPELLCHECK_URL).",
                "spellcheck_unavailable",
            )
        })
}

fn client() -> Result<reqwest::Client, ApiError> {
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .build()
        .map_err(ApiError::internal)
}

/// `(username, apiKey)` of the dictionary the caller uses.
fn dictionary(ctx: &AppContext, caller: &Caller) -> (String, String) {
    let username = if ctx.config.get_bool("SPELLCHECK_DICTIONARY_PER_USER") {
        format!("axiom-{}", caller.id())
    } else {
        SHARED_DICTIONARY.to_string()
    };
    let key = axiom_crypto::hash::hmac_sha3_256(
        ctx.settings.secret_key.as_bytes(),
        b"axiom languagetool api key",
    );
    let api_key = axiom_crypto::hash::hmac_sha3_256_hex(&key, username.as_bytes());
    (username, api_key)
}

/// Options from `SPELLCHECK_LANGUAGETOOL_CONFIG` (a JSON object, possibly given as text).
fn configured_options(ctx: &AppContext) -> Vec<(String, String)> {
    let raw = ctx.config.get("SPELLCHECK_LANGUAGETOOL_CONFIG");
    let obj = match raw {
        Value::String(s) => serde_json::from_str::<Value>(&s).unwrap_or(Value::Null),
        other => other,
    };
    let Value::Object(m) = obj else {
        return Vec::new();
    };
    m.into_iter()
        .filter_map(|(k, v)| {
            let v = match v {
                Value::String(s) => s,
                Value::Bool(b) => b.to_string(),
                Value::Number(n) => n.to_string(),
                Value::Array(a) => a
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(","),
                _ => return None,
            };
            Some((k, v))
        })
        .collect()
}

async fn post(ctx: &AppContext, path: &str, form: &[(String, String)]) -> Result<Value, ApiError> {
    let url = format!("{}{path}", base_url(ctx)?);
    let res = client()?.post(&url).form(form).send().await.map_err(|e| {
        tracing::warn!("spell checking: {e}");
        ApiError::new(
            502,
            "The spell checking server cannot be reached.",
            "spellcheck_failed",
        )
    })?;
    let status = res.status();
    let body = res.text().await.unwrap_or_default();
    if !status.is_success() {
        tracing::warn!("spell checking: LanguageTool answered {status}");
        return Err(ApiError::new(
            502,
            format!(
                "The spell checking server refused the request ({}).",
                status.as_u16()
            ),
            "spellcheck_failed",
        ));
    }
    serde_json::from_str(&body).map_err(|_| {
        ApiError::new(
            502,
            "The spell checking server sent an unreadable answer.",
            "spellcheck_failed",
        )
    })
}

/// Checks text: `{language, data: {annotation: [...]}}` (or `text`). Returns LanguageTool's
/// answer (`{matches: [...]}` …).
pub async fn check(
    ctx: &AppContext,
    caller: &Caller,
    body: &Map<String, Value>,
) -> Result<Value, ApiError> {
    let language = match body.get("language") {
        Some(Value::String(l)) if l == "auto" => l.clone(),
        Some(Value::String(l)) if crate::languages::is_known(l) => l.clone(),
        Some(Value::String(_)) => {
            return Err(ApiError::field(
                "language",
                "This language cannot be checked.",
            ));
        }
        _ => return Err(ApiError::field("language", "This field is required.")),
    };
    let mut form: Vec<(String, String)> = vec![("language".into(), language)];
    match (body.get("data"), body.get("text")) {
        (Some(Value::Object(d)), _) if d.get("annotation").is_some_and(Value::is_array) => {
            form.push(("data".into(), Value::Object(d.clone()).to_string()));
        }
        (None, Some(Value::String(t))) => form.push(("text".into(), t.clone())),
        _ => {
            return Err(ApiError::field(
                "data",
                "Expected {\"annotation\": [...]} with the text to check.",
            ));
        }
    }
    base_url(ctx)?;
    let (username, api_key) = dictionary(ctx, caller);
    form.push(("username".into(), username));
    form.push(("apiKey".into(), api_key));
    if ctx.config.get_bool("SPELLCHECK_MODE_PICKY") {
        form.push(("level".into(), "picky".into()));
    }
    for (k, v) in configured_options(ctx) {
        if !form.iter().any(|(x, _)| *x == k) {
            form.push((k, v));
        }
    }
    post(ctx, "/v2/check", &form).await
}

/// Adds one word to the dictionary (`{word}`).
pub async fn add_word(
    ctx: &AppContext,
    caller: &Caller,
    body: &Map<String, Value>,
) -> Result<Value, ApiError> {
    let word = match body.get("word") {
        Some(Value::String(w)) => w.trim().to_string(),
        _ => return Err(ApiError::field("word", "This field is required.")),
    };
    if word.is_empty() || word.chars().any(char::is_whitespace) {
        return Err(ApiError::field("word", "Enter a single word."));
    }
    if word.chars().count() > MAX_WORD_CHARS {
        return Err(ApiError::field("word", "The word is too long."));
    }
    base_url(ctx)?;
    let (username, api_key) = dictionary(ctx, caller);
    post(
        ctx,
        "/v2/words/add",
        &[
            ("word".into(), word),
            ("username".into(), username),
            ("apiKey".into(), api_key),
        ],
    )
    .await
}
