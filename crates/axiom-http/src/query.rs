//! Query-string parsing with repeated keys (`?tag=a&tag=b`), pagination helpers and absolute URL building.

use axiom_core::AppContext;
use axiom_core::pagination::PageRequest;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, header};

use crate::error::HttpError;

/// All query parameters in order; repeated keys preserved.
#[derive(Clone, Debug, Default)]
pub struct QueryParams(pub Vec<(String, String)>);

impl QueryParams {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
    pub fn all(&self, key: &str) -> Vec<String> {
        self.0
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .filter(|v| !v.is_empty())
            .collect()
    }
    pub fn get_bool(&self, key: &str) -> Option<bool> {
        self.get(key).and_then(axiom_config::settings::parse_bool)
    }
    pub fn page(&self) -> PageRequest {
        PageRequest::from_params(self.get("cursor"), self.get("page_size"))
    }
}

impl<S: Send + Sync> FromRequestParts<S> for QueryParams {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let q = parts.uri.query().unwrap_or("");
        Ok(QueryParams(
            form_urlencoded::parse(q.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect(),
        ))
    }
}

/// `scheme://host` of the current request, honouring the reverse-proxy headers the operator enabled.
pub fn base_url(ctx: &AppContext, headers: &HeaderMap) -> String {
    let forwarded_host = ctx
        .settings
        .use_x_forwarded_host
        .then(|| {
            headers
                .get("x-forwarded-host")
                .and_then(|v| v.to_str().ok())
        })
        .flatten();
    let host = forwarded_host
        .or_else(|| headers.get(header::HOST).and_then(|v| v.to_str().ok()))
        .unwrap_or("localhost");
    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .map(|p| p.split(',').next().unwrap_or("").trim().to_string());
    let scheme = match proto.as_deref() {
        Some("https") => "https",
        Some("http") => "http",
        _ => {
            if ctx.settings.secure_cookies {
                "https"
            } else {
                "http"
            }
        }
    };
    format!("{scheme}://{host}")
}

/// Absolute URL of the current request (for pagination links).
pub fn request_url(ctx: &AppContext, headers: &HeaderMap, uri: &axum::http::Uri) -> String {
    let mut out = base_url(ctx, headers);
    out.push_str(uri.path());
    if !out.ends_with('/') {
        out.push('/');
    }
    if let Some(q) = uri.query() {
        out.push('?');
        out.push_str(q);
    }
    out
}
