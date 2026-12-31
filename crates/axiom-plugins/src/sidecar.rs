//! Sidecar plugins: separate HTTP services in any language.
//!
//! Requests to `/api/plugins/<id>/api/<path>` are forwarded to `<url>/<path>` with the caller's
//! identity in signed headers; events are POSTed to `<url>/events`, which users cannot reach.
//! `X-Axiom-Signature-V2` is [`sign_v2`]: it covers the whole request. `X-Axiom-Signature` is
//! [`sign`], without query and body, for sidecars written before. The secret is derived from
//! `SECRET_KEY` and the plugin id, unless `plugin.toml` brings one (`axiom plugin secret <name>`
//! prints it); sidecars must reject requests with a wrong signature or a timestamp older than a few
//! minutes.

use std::sync::Arc;
use std::time::Duration;

use axiom_core::AppContext;
use base64::Engine;
use hmac::{Hmac, Mac};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::RETRY_DELAYS;
use crate::manifest::Manifest;

pub struct SidecarPlugin {
    pub id: Uuid,
    /// From `plugin.toml`; otherwise [`derived_secret`] counts.
    secret: Option<String>,
    pub url: String,
    pub timeout: Duration,
    client: reqwest::Client,
}

/// Shared secret between AXIOM and one sidecar.
pub fn secret(ctx: &AppContext, plugin: &Manifest) -> String {
    let own = plugin.backend.secret.clone();
    own.unwrap_or_else(|| derived_secret(ctx, plugin.id))
}

/// The secret of a sidecar whose `plugin.toml` has none.
pub fn derived_secret(ctx: &AppContext, plugin_id: Uuid) -> String {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(ctx.settings.secret_key.as_bytes()).expect("any key length");
    mac.update(format!("axiom-plugin-secret|{plugin_id}").as_bytes());
    hex(&mac.finalize().into_bytes())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The first signature: `hex(HMAC-SHA256(secret, timestamp \n request_id \n method \n path \n
/// user))`. `user` is the `X-Axiom-User` header value (base64 JSON, empty for events).
pub fn sign(
    secret: &str,
    timestamp: &str,
    request_id: &str,
    method: &str,
    path: &str,
    user: &str,
) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("any key length");
    mac.update(format!("{timestamp}\n{request_id}\n{method}\n{path}\n{user}").as_bytes());
    hex(&mac.finalize().into_bytes())
}

/// The parts of a request that both signatures or only the second one cover.
struct Signed<'a> {
    method: &'a str,
    /// Percent-decoded, starting with `/`, without the path of the sidecar's own URL.
    path: &'a str,
    /// As sent, without `?`; empty when there is none.
    query: &'a str,
    body: &'a [u8],
    user: &'a str,
}

/// `hex(HMAC-SHA256(secret, "v2" \n timestamp \n request_id \n method \n path \n query \n
/// hex(SHA-256(body)) \n user))`.
fn sign_v2(secret: &str, timestamp: &str, request_id: &str, r: &Signed) -> String {
    let body = hex(&Sha256::digest(r.body));
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("any key length");
    mac.update(
        [
            "v2", timestamp, request_id, r.method, r.path, r.query, &body, r.user,
        ]
        .join("\n")
        .as_bytes(),
    );
    hex(&mac.finalize().into_bytes())
}

/// Largest answer that is passed on. It is held in memory.
const MAX_ANSWER: usize = 200 * 1024 * 1024;

/// Why a request did not get an answer from the sidecar.
#[derive(Debug, thiserror::Error)]
pub enum ProxyError {
    /// The path is not one that users may call.
    #[error("{0}")]
    Refused(&'static str),
    #[error("{0}")]
    Failed(String),
}

/// Checks the (percent-decoded) path of a user's request. HTTP clients and servers resolve or
/// rewrite some paths, so the sidecar could act on another path than the signed one.
fn check_path(path: &str) -> Result<(), ProxyError> {
    if path.chars().any(|c| c.is_control() || c == '\\')
        || path.split('/').any(|s| s == "." || s == "..")
    {
        return Err(ProxyError::Refused("Invalid path."));
    }
    // Many servers ignore case and extra slashes.
    if path.trim_matches('/').eq_ignore_ascii_case("events") {
        return Err(ProxyError::Refused("This path is reserved for events."));
    }
    Ok(())
}

pub struct ProxyRequest {
    pub method: http::Method,
    pub path: String,
    pub query: Option<String>,
    pub content_type: Option<String>,
    pub body: bytes::Bytes,
    pub user: Option<Value>,
}

impl SidecarPlugin {
    pub fn new(manifest: &Manifest) -> anyhow::Result<Self> {
        let backend = &manifest.backend;
        let url = backend.url.as_deref().unwrap_or_default();
        Ok(Self {
            id: manifest.id,
            secret: backend.secret.clone(),
            url: url.trim_end_matches('/').to_string(),
            timeout: Duration::from_millis(backend.timeout_ms.unwrap_or(30_000)),
            client: client(backend.pin.as_deref())?,
        })
    }

    fn headers(&self, ctx: &AppContext, r: &Signed) -> Vec<(&'static str, String)> {
        let ts = chrono::Utc::now().timestamp().to_string();
        let rid = Uuid::new_v4().to_string();
        let secret = match &self.secret {
            Some(own) => own.clone(),
            None => derived_secret(ctx, self.id),
        };
        let sig = sign(&secret, &ts, &rid, r.method, r.path, r.user);
        let sig_v2 = sign_v2(&secret, &ts, &rid, r);
        vec![
            ("x-axiom-plugin", self.id.to_string()),
            ("x-axiom-timestamp", ts),
            ("x-axiom-request-id", rid),
            ("x-axiom-user", r.user.to_string()),
            ("x-axiom-signature", sig),
            ("x-axiom-signature-v2", sig_v2),
        ]
    }

    /// Forward a request; returns status, content type and body.
    pub async fn proxy(
        &self,
        ctx: &AppContext,
        r: ProxyRequest,
    ) -> Result<(u16, Option<String>, bytes::Bytes), ProxyError> {
        let failed = ProxyError::Failed;
        let user = r
            .user
            .map(|u| base64::engine::general_purpose::STANDARD.encode(u.to_string()))
            .unwrap_or_default();
        let path = format!("/{}", r.path.trim_start_matches('/'));
        check_path(&path)?;
        let mut url = reqwest::Url::parse(&self.url)
            .map_err(|e| failed(format!("invalid sidecar url: {e}")))?;
        // Every segment is encoded, so `?`, `#` and `%` stay part of the path.
        url.path_segments_mut()
            .map_err(|()| failed("invalid sidecar url".into()))?
            .pop_if_empty()
            .extend(path[1..].split('/'));
        url.set_query(r.query.as_deref().filter(|q| !q.is_empty()));
        let method = reqwest::Method::from_bytes(r.method.as_str().as_bytes())
            .map_err(|e| failed(e.to_string()))?;
        let headers = self.headers(
            ctx,
            &Signed {
                method: r.method.as_str(),
                path: &path,
                query: url.query().unwrap_or(""),
                body: &r.body,
                user: &user,
            },
        );
        let mut req = self
            .client
            .request(method, url)
            .timeout(self.timeout)
            .body(r.body);
        for (k, v) in headers {
            req = req.header(k, v);
        }
        if let Some(ct) = r.content_type {
            req = req.header(reqwest::header::CONTENT_TYPE, ct);
        }
        let res = req
            .send()
            .await
            .map_err(|e| failed(format!("sidecar unreachable: {e}")))?;
        let status = res.status().as_u16();
        let ct = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let body = http_body_util::Limited::new(reqwest::Body::from(res), MAX_ANSWER);
        let body = http_body_util::BodyExt::collect(body).await;
        let body = body.map_err(|e| failed(format!("sidecar answer: {e}")))?;
        Ok((status, ct, body.to_bytes()))
    }

    /// Sends an event, again after a while when the plugin does not take it: it may be starting.
    pub async fn send_event(&self, ctx: &AppContext, event: &Value) {
        let body = json!({"event": event}).to_string();
        for wait in RETRY_DELAYS.map(Some).into_iter().chain([None]) {
            let Err(e) = self.try_event(ctx, body.clone()).await else {
                return;
            };
            let Some(wait) = wait else {
                tracing::warn!(plugin = %self.id, "event delivery failed: {e}");
                return;
            };
            tokio::time::sleep(wait).await;
        }
    }

    async fn try_event(&self, ctx: &AppContext, body: String) -> reqwest::Result<()> {
        let headers = self.headers(
            ctx,
            &Signed {
                method: "POST",
                path: "/events",
                query: "",
                body: body.as_bytes(),
                user: "",
            },
        );
        let mut req = self
            .client
            .post(format!("{}/events", self.url))
            .timeout(self.timeout)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body);
        for (k, v) in headers {
            req = req.header(k, v);
        }
        req.send().await?.error_for_status().map(drop)
    }
}

fn client(pin: Option<&str>) -> anyhow::Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
    if let Some(pin) = pin {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let usual = rustls_platform_verifier::Verifier::new(provider.clone())?;
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned {
                pin: pin.to_string(),
                usual: Arc::new(usual),
            }))
            .with_no_client_auth();
        builder = builder.tls_backend_preconfigured(config);
    }
    Ok(builder.build()?)
}

/// Accepts the server whose key has this fingerprint, and every one that is accepted without it: a
/// certificate from a public authority can take the place of the server's own.
#[derive(Debug)]
struct Pinned {
    pin: String,
    usual: Arc<dyn ServerCertVerifier>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let key = ParsedCertificate::try_from(certificate)?.subject_public_key_info();
        let hash = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(&key));
        if self.pin == format!("sha256//{hash}") {
            return Ok(ServerCertVerified::assertion());
        }
        self.usual
            .verify_server_cert(certificate, intermediates, name, ocsp, now)
    }

    // That the server has the key of its certificate is checked in either case.
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.usual
            .verify_tls12_signature(message, certificate, signed)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.usual
            .verify_tls13_signature(message, certificate, signed)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.usual.supported_verify_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A certificate that nobody vouches for, and the fingerprint of its key as curl writes it.
    const CERTIFICATE: &str = "MIIBfDCCASGgAwIBAgIUPWXy6znbowlB9I22i4cYGYZmhuswCgYIKoZIzj0EAwIwFzEVMBMGA1UEAwwMc2lkZWNhci50ZXN0MB4XDTI2MTIyODE5MTgyNloXDTM2MTIyNTE5MTgyNlowFzEVMBMGA1UEAwwMc2lkZWNhci50ZXN0MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAETbs2mKoQ0ySdzh9WuBTnKBext094E+kZ1uMazJdMGDZTlNNsNds3nLqdiilSyZIjoMcADSjgJjuMfywgENuLUaNLMEkwHQYDVR0OBBYEFHEn8Hf+I8jI5D987qSUgdkWlBEFMA8GA1UdEwEB/wQFMAMBAf8wFwYDVR0RBBAwDoIMc2lkZWNhci50ZXN0MAoGCCqGSM49BAMCA0kAMEYCIQDwlrJMXyV0RGLn4wmvCzXftMofRX4B9O/lT6X8EtrFsgIhAJce2yHCAH1pdXh+0h9bOmtY+D0Ji6bRP68qW/sFLGbd";
    const PIN: &str = "sha256//DxqvwjDLlUQGB71pEImMGo9pMs73i8Vu1mNT5+drU5U=";

    /// What the usual check says about every certificate.
    #[derive(Debug)]
    struct Usual(bool);

    impl ServerCertVerifier for Usual {
        fn verify_server_cert(
            &self,
            _: &CertificateDer<'_>,
            _: &[CertificateDer<'_>],
            _: &ServerName<'_>,
            _: &[u8],
            _: UnixTime,
        ) -> Result<ServerCertVerified, rustls::Error> {
            match self.0 {
                true => Ok(ServerCertVerified::assertion()),
                false => Err(rustls::CertificateError::UnknownIssuer.into()),
            }
        }
        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            unreachable!()
        }
        fn verify_tls13_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            unreachable!()
        }
        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            unreachable!()
        }
    }

    #[test]
    fn the_pin_or_an_authority_vouches_for_the_server() {
        let der = base64::engine::general_purpose::STANDARD
            .decode(CERTIFICATE)
            .unwrap();
        let accepts = |pin: &str, usual: bool| {
            let check = Pinned {
                pin: pin.into(),
                usual: Arc::new(Usual(usual)),
            };
            // Under any name: the key says who it is.
            let name = ServerName::try_from("other.test").unwrap();
            let now = UnixTime::now();
            check
                .verify_server_cert(&der.clone().into(), &[], &name, &[], now)
                .is_ok()
        };
        let other = format!("sha256//{}=", "A".repeat(43));
        assert!(accepts(PIN, false));
        assert!(!accepts(&other, false));
        // A certificate from an authority that is known, some time later.
        assert!(accepts(&other, true));
    }

    #[test]
    fn a_client_can_be_made_with_and_without_a_pin() {
        assert!(client(None).is_ok());
        assert!(client(Some(PIN)).is_ok());
    }
}
