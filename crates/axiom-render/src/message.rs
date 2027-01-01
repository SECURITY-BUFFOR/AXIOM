//! Messages of a render (template runtime, host and PDF service share one format).

use std::collections::HashSet;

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
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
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

    /// An error only an administrator can do something about. The details, which can hold
    /// addresses and paths of the server, go to the log; the reader gets the number of the entry.
    pub fn for_administrators(message: &str, what: &str, details: &str) -> Self {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let reference = &id[..8];
        tracing::error!("{message} (reference {reference}): {details}");
        Self::error(
            message,
            format!(
                "{what} Tell your administrator: the log of the server has the details under the reference {reference}."
            ),
        )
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

const BUSY: &str = "The server is busy";

/// Too many other reports are being made. This says nothing about the report.
pub fn busy() -> Message {
    let details = "It is making other reports. Try again in a moment.";
    Message::error(BUSY, details.to_string())
}

pub fn is_busy(messages: &[Message]) -> bool {
    messages.iter().any(|m| m.message == BUSY)
}

/// This many errors and as many other messages of one render are kept. A script in a report can
/// make any number of them.
pub const MAX_MESSAGES: usize = 500;
const MAX_DETAILS: usize = 10_000;

/// Cuts text that is too long for a message.
pub fn shorten(text: &str) -> String {
    match text.char_indices().nth(MAX_DETAILS) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

/// Removes repeated messages, the first one stays, and what goes beyond [`MAX_MESSAGES`].
pub fn tidy(messages: Vec<Message>) -> Vec<Message> {
    let mut seen = HashSet::new();
    let (mut errors, mut others, mut omitted) = (0, 0, 0);
    let mut out = Vec::new();
    for mut m in messages {
        let count = if m.is_error() {
            &mut errors
        } else {
            &mut others
        };
        if *count == MAX_MESSAGES {
            omitted += 1;
            continue;
        }
        if let Some(d) = m.details.as_mut().filter(|d| d.len() > MAX_DETAILS) {
            *d = shorten(d);
        }
        if seen.insert(m.clone()) {
            *count += 1;
            out.push(m);
        }
    }
    if omitted > 0 {
        out.push(Message::new(
            Level::Info,
            "Further messages were omitted",
            Some(format!("{omitted} more")),
        ));
    }
    out
}

/// True when any message is an error (an error fails a publish, spec S05).
pub fn has_errors(messages: &[Message]) -> bool {
    messages.iter().any(Message::is_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_messages_are_cut_quickly() {
        let mut list: Vec<Message> = (0..100_000)
            .map(|i| Message::warning(format!("warning {}", i / 2), None))
            .collect();
        list.push(Message::error("the only error", Some("x".repeat(100_000))));
        let started = std::time::Instant::now();
        let out = tidy(list);
        assert!(started.elapsed().as_secs() < 2, "{:?}", started.elapsed());
        assert_eq!(out.len(), MAX_MESSAGES + 2);
        assert_eq!(out[1].message, "warning 1");
        assert!(has_errors(&out), "errors are not lost behind warnings");
        let error = out.iter().find(|m| m.is_error()).unwrap();
        assert!(error.details.as_ref().unwrap().len() < 20_000);
        assert_eq!(out.last().unwrap().message, "Further messages were omitted");
    }
}
