use serde_json::{Value, json};

/// API error with a Django-REST-framework compatible body:
/// `{"detail": "...", "code": "..."}` for simple errors, or a field/list structure for validation errors.
#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: u16,
    pub body: Value,
}

impl ApiError {
    pub fn new(status: u16, detail: impl Into<String>, code: &str) -> Self {
        Self {
            status,
            body: json!({"detail": detail.into(), "code": code}),
        }
    }
    pub fn with_body(status: u16, body: Value) -> Self {
        Self { status, body }
    }
    pub fn bad_request(detail: impl Into<String>) -> Self {
        Self::new(400, detail, "invalid")
    }
    /// Serializer-level validation error (`non_field_errors`).
    pub fn validation(message: impl Into<String>) -> Self {
        Self::with_body(400, json!({"non_field_errors": [message.into()]}))
    }
    pub fn field_errors(errors: Vec<(String, String)>) -> Self {
        let mut map = serde_json::Map::new();
        for (field, msg) in errors {
            map.entry(field)
                .or_insert_with(|| Value::Array(vec![]))
                .as_array_mut()
                .unwrap()
                .push(json!(msg));
        }
        Self::with_body(400, Value::Object(map))
    }
    pub fn not_authenticated() -> Self {
        Self::new(
            401,
            "Authentication credentials were not provided.",
            "not_authenticated",
        )
    }
    pub fn auth_failed(detail: impl Into<String>) -> Self {
        Self::new(401, detail, "authentication_failed")
    }
    pub fn permission_denied(detail: impl Into<String>) -> Self {
        Self::new(403, detail, "permission_denied")
    }
    pub fn permission_denied_code(detail: impl Into<String>, code: &str) -> Self {
        Self::new(403, detail, code)
    }
    /// The standard refusal for a missing role or permission.
    pub fn denied() -> Self {
        Self::permission_denied("You do not have permission to perform this action.")
    }
    pub fn not_found() -> Self {
        Self::new(404, "Not found.", "not_found")
    }
    pub fn method_not_allowed() -> Self {
        Self::new(405, "Method not allowed.", "method_not_allowed")
    }
    pub fn throttled(wait_secs: u64) -> Self {
        Self::new(
            429,
            format!("Request was throttled. Expected available in {wait_secs} seconds."),
            "throttled",
        )
    }
    /// A sensitive operation needs the password (or SSO sign-in) to be confirmed again.
    pub fn reauth_required() -> Self {
        Self::new(
            403,
            "Confirm your identity again (sign in once more) to perform this action.",
            "reauth-required",
        )
    }
    pub fn conflict(detail: impl Into<String>) -> Self {
        Self::new(409, detail, "conflict")
    }
    /// One field error: `{"<field>": ["<message>"]}`.
    pub fn field(field: &str, message: impl Into<String>) -> Self {
        Self::field_errors(vec![(field.to_string(), message.into())])
    }
    /// Human-readable text of the error (the `detail`, else the body as JSON).
    pub fn message(&self) -> String {
        match self.body.get("detail").and_then(Value::as_str) {
            Some(d) => d.to_string(),
            None => self.body.to_string(),
        }
    }
    pub fn internal(err: impl std::fmt::Display) -> Self {
        tracing::error!("internal error: {err}");
        Self::new(500, "Internal server error.", "error")
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.status, self.body)
    }
}

impl std::error::Error for ApiError {}

impl From<axiom_db::DbError> for ApiError {
    fn from(e: axiom_db::DbError) -> Self {
        match e {
            axiom_db::DbError::Crypto(c) => {
                // Usually data sealed with a key this instance does not have (ENCRYPTION_KEYS).
                tracing::error!("stored data cannot be decrypted: {c}");
                Self::new(500, c.to_string(), "crypto")
            }
            axiom_db::DbError::LastSuperuser => Self::bad_request(
                "This is the last superuser who can sign in. Make someone else a superuser first.",
            ),
            other => Self::internal(other),
        }
    }
}

impl From<axiom_db::sqlx::Error> for ApiError {
    fn from(e: axiom_db::sqlx::Error) -> Self {
        Self::internal(e)
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        Self::internal(e)
    }
}

impl From<serde_json::Error> for ApiError {
    fn from(e: serde_json::Error) -> Self {
        Self::bad_request(format!("Invalid JSON: {e}"))
    }
}
