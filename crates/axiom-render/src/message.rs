//! Messages of a render (template runtime, host and PDF service share one format).

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Debug,
    Info,
    Warning,
    Error,
}

/// `{level, message, details, location}`; `location` is kept as the producer wrote it
/// (`{type?, id?, name?, path?, line?, column?}` or null).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub level: Level,
    pub message: String,
    #[serde(default)]
    pub details: Option<String>,
    #[serde(default)]
    pub location: Option<Value>,
}

impl Message {
    pub fn new(level: Level, message: impl Into<String>, details: Option<String>) -> Self {
        Message {
            level,
            message: message.into(),
            details,
            location: None,
        }
    }

    pub fn error(message: impl Into<String>, details: impl Into<Option<String>>) -> Self {
        Self::new(Level::Error, message, details.into())
    }

    pub fn warning(message: impl Into<String>, details: impl Into<Option<String>>) -> Self {
        Self::new(Level::Warning, message, details.into())
    }

    pub fn is_error(&self) -> bool {
        self.level == Level::Error
    }

    /// Reads a message object; anything malformed becomes an error message carrying the raw
    /// value, so nothing is lost silently.
    pub fn from_value(v: &Value) -> Message {
        serde_json::from_value(v.clone())
            .unwrap_or_else(|_| Message::error("Unreadable render message", Some(v.to_string())))
    }
}

/// Removes exact duplicates, keeping the first occurrence.
pub fn dedupe(messages: Vec<Message>) -> Vec<Message> {
    let mut out: Vec<Message> = Vec::with_capacity(messages.len());
    for m in messages {
        if !out.contains(&m) {
            out.push(m);
        }
    }
    out
}

/// True when any message is an error (an error fails a publish, spec S05).
pub fn has_errors(messages: &[Message]) -> bool {
    messages.iter().any(Message::is_error)
}
