//! Outgoing email (SMTP via `EMAIL_*` settings).

use lettre::message::{Mailbox, header::ContentType};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use crate::{ApiError, AppContext};

/// Whose name stands on the emails.
pub fn sender(ctx: &AppContext) -> Result<Mailbox, String> {
    let from = &ctx.settings.email.from;
    from.parse()
        .map_err(|e| format!("DEFAULT_FROM_EMAIL is no email address: {e}"))
}

pub async fn send(ctx: &AppContext, to: &str, subject: &str, text: &str) -> Result<(), ApiError> {
    let s = &ctx.settings.email;
    let Some(host) = s.host.as_deref() else {
        return Err(ApiError::permission_denied("Email is not configured"));
    };
    let from = sender(ctx).map_err(ApiError::internal)?;
    let to: Mailbox = to
        .parse()
        .map_err(|e| ApiError::validation(format!("invalid recipient: {e}")))?;
    let msg = Message::builder()
        .from(from)
        .to(to)
        .subject(subject)
        .header(ContentType::TEXT_PLAIN)
        .body(text.to_string())
        .map_err(ApiError::internal)?;
    let builder = if s.use_ssl {
        AsyncSmtpTransport::<Tokio1Executor>::relay(host).map_err(ApiError::internal)?
    } else if s.use_tls {
        AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host).map_err(ApiError::internal)?
    } else {
        AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)
    };
    let mut builder = builder.port(s.port).timeout(Some(s.timeout));
    if !s.user.is_empty() {
        builder = builder.credentials(Credentials::new(s.user.clone(), s.password.clone()));
    }
    builder
        .build()
        .send(msg)
        .await
        .map_err(ApiError::internal)?;
    Ok(())
}
