//! Client of the WeasyPrint PDF service (`pdf-sidecar/server.py`):
//! `POST /render {html, resources, html_meta, accessible_pdf, password}` →
//! `{pdf (base64|null), messages, timings}`.

use std::collections::BTreeMap;
use std::time::Duration;

use base64::Engine as _;
use serde::Serialize;
use serde_json::Value;

use crate::message::Message;

#[derive(Serialize)]
pub struct Request<'a> {
    pub html: &'a str,
    /// `{url path: base64}`.
    pub resources: BTreeMap<String, String>,
    pub html_meta: &'a BTreeMap<String, String>,
    pub accessible_pdf: bool,
    pub password: Option<&'a str>,
}

pub struct Response {
    pub pdf: Option<Vec<u8>>,
    pub messages: Vec<Message>,
    /// Seconds per stage (`weasyprint`, `postprocess`).
    pub timings: BTreeMap<String, f64>,
}

/// Sends one document; `Err` when the service cannot be reached or answers nonsense.
pub async fn render(
    http: &reqwest::Client,
    base_url: &str,
    request: &Request<'_>,
    timeout: Duration,
) -> Result<Response, String> {
    let url = format!("{}/render", base_url.trim_end_matches('/'));
    let res = http
        .post(&url)
        .timeout(timeout.max(Duration::from_secs(1)))
        .json(request)
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                format!("The PDF service at {base_url} did not answer in time.")
            } else {
                format!("The PDF service at {base_url} (PDF_SIDECAR_URL) could not be reached: {e}")
            }
        })?;
    let status = res.status();
    if !status.is_success() {
        let body = res.text().await.unwrap_or_default();
        return Err(format!(
            "The PDF service answered {status}: {}",
            body.chars().take(500).collect::<String>()
        ));
    }
    let body: Value = res
        .json()
        .await
        .map_err(|e| format!("The PDF service sent an unreadable answer: {e}"))?;
    let pdf = match body.get("pdf").and_then(Value::as_str) {
        Some(b64) => Some(
            base64::engine::general_purpose::STANDARD
                .decode(b64)
                .map_err(|e| format!("The PDF service sent an unreadable PDF: {e}"))?,
        ),
        None => None,
    };
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .map(|l| l.iter().map(Message::from_value).collect())
        .unwrap_or_default();
    let timings = body
        .get("timings")
        .and_then(Value::as_object)
        .map(|t| {
            t.iter()
                .filter_map(|(k, v)| v.as_f64().map(|f| (k.clone(), f)))
                .collect()
        })
        .unwrap_or_default();
    Ok(Response {
        pdf,
        messages,
        timings,
    })
}
