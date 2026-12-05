//! Model configurations from `AI_AGENT_MODELS` (a list of JSON objects).

use axiom_core::AppContext;
use serde_json::{Map, Value};

#[derive(Clone, Debug)]
pub struct ModelConfig {
    pub id: String,
    pub label: String,
    pub provider: String,
    pub model: String,
    pub api_key: String,
    pub base_url: Option<String>,
    /// `true`: this model reads images; a string: id of the model config used for images.
    pub vision_model: Option<Value>,
    pub hidden: bool,
    /// Every other key (`max_tokens`, `temperature`, `effort`, `thinking`, `fallbacks`,
    /// `extra_body`, `extra_headers`, …).
    pub extra: Map<String, Value>,
}

const KNOWN: &[&str] = &[
    "id",
    "label",
    "provider",
    "model",
    "api_key",
    "base_url",
    "vision_model",
    "hidden",
];

impl ModelConfig {
    pub fn parse(v: &Value) -> Option<Self> {
        let o = v.as_object()?;
        let s = |k: &str| o.get(k).and_then(Value::as_str).map(str::to_string);
        let model = s("model")?;
        let id = s("id").unwrap_or_else(|| model.clone());
        let base_url = s("base_url").filter(|u| !u.is_empty());
        let provider = s("provider").filter(|p| !p.is_empty()).unwrap_or_else(|| {
            let m = model.to_lowercase();
            if base_url.is_some() {
                "openai".into()
            } else if m.starts_with("claude") {
                "anthropic".into()
            } else if m.contains("mistral") || m.contains("magistral") || m.contains("codestral") {
                "mistral".into()
            } else if m.starts_with("deepseek") {
                "deepseek".into()
            } else {
                "openai".into()
            }
        });
        Some(Self {
            label: s("label").unwrap_or_else(|| id.clone()),
            id,
            provider: provider.to_lowercase(),
            model,
            api_key: s("api_key").unwrap_or_default(),
            base_url,
            vision_model: o
                .get("vision_model")
                .cloned()
                .filter(|v| !v.is_null() && *v != Value::Bool(false)),
            hidden: o.get("hidden").and_then(Value::as_bool).unwrap_or(false),
            extra: o
                .iter()
                .filter(|(k, _)| !KNOWN.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        })
    }

    pub fn is_anthropic(&self) -> bool {
        self.provider == "anthropic"
    }

    pub fn base_url(&self) -> String {
        let default = match self.provider.as_str() {
            "anthropic" => "https://api.anthropic.com",
            "deepseek" => "https://api.deepseek.com",
            "mistral" | "mistralai" => "https://api.mistral.ai/v1",
            "ollama" => "http://localhost:11434/v1",
            "openrouter" => "https://openrouter.ai/api/v1",
            "groq" => "https://api.groq.com/openai/v1",
            _ => "https://api.openai.com/v1",
        };
        self.base_url
            .clone()
            .unwrap_or_else(|| default.into())
            .trim_end_matches('/')
            .to_string()
    }

    pub fn public_json(&self) -> Value {
        serde_json::json!({"id": self.id, "label": self.label})
    }
}

/// Configured models (hidden ones only with `include_hidden`).
pub fn models(ctx: &AppContext, include_hidden: bool) -> Vec<ModelConfig> {
    ctx.config
        .get("AI_AGENT_MODELS")
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|m| match m {
                    Value::String(s) => serde_json::from_str::<Value>(s).ok(),
                    other => Some(other.clone()),
                })
                .filter_map(|v| ModelConfig::parse(&v))
                .filter(|m| include_hidden || !m.hidden)
                .collect()
        })
        .unwrap_or_default()
}

pub fn find(ctx: &AppContext, id: &str) -> Option<ModelConfig> {
    models(ctx, true).into_iter().find(|m| m.id == id)
}

/// The model to use for a thread: the requested one, else the first visible model.
pub fn resolve(ctx: &AppContext, id: Option<&str>) -> Option<ModelConfig> {
    match id {
        Some(id) => find(ctx, id),
        None => models(ctx, false).into_iter().next(),
    }
}

/// The model that reads images for `cfg`, if any.
pub fn vision_for(ctx: &AppContext, cfg: &ModelConfig) -> Option<ModelConfig> {
    match &cfg.vision_model {
        Some(Value::Bool(true)) => Some(cfg.clone()),
        Some(Value::String(id)) => find(ctx, id),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn provider_inference_and_extra() {
        let c = ModelConfig::parse(
            &json!({"id": "c", "model": "claude-opus-5-5", "api_key": "k", "effort": "high"}),
        )
        .unwrap();
        assert!(c.is_anthropic());
        assert_eq!(c.base_url(), "https://api.anthropic.com");
        assert_eq!(c.extra["effort"], "high");
        let o = ModelConfig::parse(&json!({"model": "llama3", "base_url": "http://x:8000/v1/"}))
            .unwrap();
        assert_eq!(
            (o.provider.as_str(), o.id.as_str(), o.base_url().as_str()),
            ("openai", "llama3", "http://x:8000/v1")
        );
    }
}
