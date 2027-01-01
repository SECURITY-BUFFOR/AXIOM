//! Client of the WeasyPrint PDF service (`pdf-sidecar/server.py`):
//! `POST /render {html, resources, html_meta, accessible_pdf, password}` →
//! `{pdf (base64|null), messages, timings}`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::display::Base64Display;
use base64::engine::general_purpose::{GeneralPurpose, STANDARD};
use bytes::Bytes;
use reqwest::StatusCode;
use serde::{Serialize, Serializer};
use serde_json::Value;

use crate::host::HtmlResult;
use crate::message::{self, Message};

/// Limit of a service that does not name its own.
const DEFAULT_MAX_REQUEST: usize = 256 << 20;
/// Time beside the layout: the service first finishes other documents (two minutes at most), and
/// a large document needs some seconds on its way.
const WAIT: Duration = Duration::from_secs(150);

const FAILED: &str = "PDF rendering failed";

/// A document for the service.
pub struct Document {
    pub html: Arc<HtmlResult>,
    /// Content by URL path.
    pub resources: BTreeMap<String, Bytes>,
    pub accessible_pdf: bool,
    pub password: Option<String>,
}

impl Document {
    fn json(&self) -> Vec<u8> {
        #[derive(Serialize)]
        struct Request<'a> {
            html: &'a str,
            resources: BTreeMap<&'a str, Base64<'a>>,
            html_meta: &'a BTreeMap<String, String>,
            accessible_pdf: bool,
            password: Option<&'a str>,
        }
        let request = Request {
            html: &self.html.html,
            resources: self
                .resources
                .iter()
                .map(|(path, data)| (path.as_str(), Base64(data)))
                .collect(),
            html_meta: &self.html.meta,
            accessible_pdf: self.accessible_pdf,
            password: self.password.as_deref(),
        };
        serde_json::to_vec(&request).expect("serialisable document")
    }
}

/// Written straight into the request: the pictures of a report can be large, and a text of each
/// would need the same memory again.
struct Base64<'a>(&'a [u8]);

impl Serialize for Base64<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&Base64Display::<GeneralPurpose>::new(self.0, &STANDARD))
    }
}

pub struct Response {
    pub pdf: Option<Vec<u8>>,
    pub messages: Vec<Message>,
    /// Seconds per stage (`weasyprint`, `postprocess`).
    pub timings: BTreeMap<String, f64>,
}

pub fn too_large(max_bytes: usize) -> Message {
    Message::error(
        FAILED,
        format!(
            "The report is too large: together with its pictures and files it needs more than the {} MB that the PDF service takes. Use fewer or smaller pictures.",
            max_bytes >> 20
        ),
    )
}

fn fault(what: &str, base_url: &str, details: impl std::fmt::Display) -> Message {
    let details = format!("PDF service at {base_url} (PDF_SIDECAR_URL): {details}");
    Message::for_administrators(FAILED, what, &details)
}

fn unreachable(base_url: &str, e: &reqwest::Error) -> Message {
    let what = if e.is_timeout() {
        "The PDF service did not answer in time."
    } else {
        "The PDF service could not be reached."
    };
    fault(what, base_url, format!("{e:?}"))
}

/// The size of the largest request the service takes.
pub async fn max_request(http: &reqwest::Client, base_url: &str) -> Result<usize, Box<Message>> {
    let answer = http
        .get(format!("{}/healthz", base_url.trim_end_matches('/')))
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| unreachable(base_url, &e))?;
    let named = answer.headers().get("X-Max-Request-Bytes");
    Ok(named
        .and_then(|v| v.to_str().ok()?.parse().ok())
        .unwrap_or(DEFAULT_MAX_REQUEST))
}

/// Has one document laid out, which may take `limit`.
pub async fn render(
    http: &reqwest::Client,
    base_url: &str,
    document: Document,
    limit: Duration,
) -> Result<Response, Box<Message>> {
    let nonsense = |details: String| fault("The PDF service does not work.", base_url, details);
    let limit = limit.max(Duration::from_secs(1));
    // Large documents take a while to write and to read. Other requests go on meanwhile.
    let body = tokio::task::spawn_blocking(move || document.json())
        .await
        .map_err(|e| nonsense(e.to_string()))?;
    let answer = http
        .post(format!("{}/render", base_url.trim_end_matches('/')))
        .header("X-Time-Limit", limit.as_secs())
        .header("Content-Type", "application/json")
        .timeout(limit + WAIT)
        .body(body)
        .send()
        .await
        .map_err(|e| unreachable(base_url, &e))?;
    let status = answer.status();
    let body = answer
        .bytes()
        .await
        .map_err(|e| unreachable(base_url, &e))?;
    match status {
        StatusCode::PAYLOAD_TOO_LARGE => Err(too_large(max_request(http, base_url).await?).into()),
        StatusCode::SERVICE_UNAVAILABLE => Err(message::busy().into()),
        _ if !status.is_success() => {
            let text = message::shorten(&String::from_utf8_lossy(&body));
            Err(nonsense(format!("{status}: {text}")).into())
        }
        _ => tokio::task::spawn_blocking(move || read_answer(&body))
            .await
            .map_err(|e| nonsense(e.to_string()))?
            .map_err(|e| nonsense(e).into()),
    }
}

fn read_answer(body: &[u8]) -> Result<Response, String> {
    let body: Value = serde_json::from_slice(body).map_err(|e| e.to_string())?;
    let pdf = match body.get("pdf").and_then(Value::as_str) {
        Some(b64) => Some(STANDARD.decode(b64).map_err(|e| e.to_string())?),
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
