//! branding: the look of the web app for everyone, the login page included.
//!
//! Plugin settings hold the product name, logo and browser icon (data URLs of images, or
//! same-origin paths), a message on the login page, the default light/dark mode, the accent
//! colour of each theme and, for everything else, `PLUGIN_BRANDING_COLORS`:
//! `{"all": {"colors": {…}}, "light": {"colors": {…}}, "dark": {"colors": {…}}}` with colour
//! names of the interface (`primary`, `background`, `sev-critical`, …; `risk-<level>` is
//! accepted for `sev-<level>`). The frontend reads the public `theme` endpoint, published as
//! `theme_url` in the plugin's frontend settings, when it loads. The administration page
//! "Branding" edits the settings with a preview. Former name: `customizetheme` (setting
//! `PLUGIN_CUSTOMIZETHEME_CONFIG`, now read as the colour setting).

use axiom_core::AppContext;
use axiom_fields::FieldType;
use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Map, Value, json};

use super::common;
use crate::manifest::Manifest;
use crate::registry::{BuiltinPlugin, setting_with_legacy};

pub const ID: &str = "70304184-a63f-4e07-ace5-11f58b9f803f";
pub const NAME: &str = "branding";

const APP_NAME: &str = "PLUGIN_BRANDING_APP_NAME";
const LOGO: &str = "PLUGIN_BRANDING_LOGO";
const FAVICON: &str = "PLUGIN_BRANDING_FAVICON";
const LOGIN_MESSAGE: &str = "PLUGIN_BRANDING_LOGIN_MESSAGE";
const DEFAULT_THEME: &str = "PLUGIN_BRANDING_DEFAULT_THEME";
const ACCENT_LIGHT: &str = "PLUGIN_BRANDING_ACCENT_LIGHT";
const ACCENT_DARK: &str = "PLUGIN_BRANDING_ACCENT_DARK";
const COLORS: &str = "PLUGIN_BRANDING_COLORS";
const LEGACY_CONFIG: &str = "PLUGIN_CUSTOMIZETHEME_CONFIG";

const COLOR_PATTERN: &str = "^(#([0-9a-fA-F]{3}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8}))?$";
const IMAGE_TYPES: [&str; 6] = [
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/svg+xml",
    "image/x-icon",
];

/// `#rgb`, `#rrggbb` or `#rrggbbaa`.
pub fn is_color(s: &str) -> bool {
    s.strip_prefix('#')
        .is_some_and(|h| matches!(h.len(), 3 | 6 | 8) && h.chars().all(|c| c.is_ascii_hexdigit()))
}

/// An interface colour name (`risk-high` becomes `sev-high`).
fn color_name(k: &str) -> Option<String> {
    let k = k.trim().to_lowercase();
    let k = match k.strip_prefix("risk-") {
        Some(level) => format!("sev-{level}"),
        None => k,
    };
    let ok = k.len() <= 40
        && k.starts_with(|c: char| c.is_ascii_lowercase())
        && k.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    ok.then_some(k)
}

/// An image the browser may load under the content security policy: a data URL of an image
/// type, or a path on this server.
pub fn image_source(s: &str) -> Option<String> {
    let s = s.trim();
    if s.starts_with('/') && !s.starts_with("//") && !s.contains(['"', '\'', '<', '>', ' ']) {
        return Some(s.to_string());
    }
    let rest = s.strip_prefix("data:")?;
    let (mime, _) = rest.split_once([';', ','])?;
    IMAGE_TYPES
        .contains(&mime.to_lowercase().as_str())
        .then(|| s.to_string())
}

/// Merges `{name: colour}` entries (from `v`, or `v.colors`) into `into`.
fn merge_colors(into: &mut Map<String, Value>, v: &Value) {
    let colors = v.get("colors").unwrap_or(v);
    let Some(map) = colors.as_object() else {
        return;
    };
    for (k, c) in map {
        if let (Some(k), Some(c)) = (color_name(k), c.as_str().map(str::trim))
            && is_color(c)
        {
            into.insert(k, json!(c));
        }
    }
}

/// The public theme document read by the web app.
pub fn theme(ctx: &AppContext) -> Value {
    let text = |id: &str| {
        ctx.config
            .get_str(id)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let (mut light, mut dark) = (Map::new(), Map::new());
    let advanced = match setting_with_legacy(ctx, COLORS, LEGACY_CONFIG) {
        Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::Null),
        other => other,
    };
    if advanced.is_object() {
        merge_colors(&mut light, &advanced["all"]);
        merge_colors(&mut dark, &advanced["all"]);
        merge_colors(&mut light, &advanced["light"]);
        merge_colors(&mut dark, &advanced["dark"]);
    }
    for (id, target) in [(ACCENT_LIGHT, &mut light), (ACCENT_DARK, &mut dark)] {
        if let Some(c) = text(id).filter(|c| is_color(c)) {
            target.insert("primary".into(), json!(c));
        }
    }
    let logo = text(LOGO).and_then(|s| image_source(&s));
    let favicon = text(FAVICON).and_then(|s| image_source(&s));
    json!({
        "app_name": text(APP_NAME),
        "logo": logo,
        "favicon": favicon.or_else(|| logo.clone()),
        "login_text": text(LOGIN_MESSAGE),
        "default_theme": text(DEFAULT_THEME).filter(|t| t == "light" || t == "dark"),
        "themes": {"light": {"colors": light}, "dark": {"colors": dark}},
    })
}

/// `GET …/theme` (public: the login page uses it too).
async fn theme_route(State(ctx): State<AppContext>) -> Response {
    ([(header::CACHE_CONTROL, "no-cache")], Json(theme(&ctx))).into_response()
}

pub struct Branding;

impl BuiltinPlugin for Branding {
    fn manifest(&self) -> Manifest {
        let color = |id: &str, label: &str, help: &str| {
            let mut f = common::setting(id, FieldType::String, label, json!(""), help);
            f.pattern = Some(COLOR_PATTERN.into());
            f
        };
        let mut colors = common::setting(
            COLORS,
            FieldType::Json,
            "Other interface colours",
            json!(""),
            "Further colours as JSON: {\"all\": {\"colors\": {…}}, \"light\": {\"colors\": {…}}, \"dark\": {\"colors\": {…}}}, keyed by interface colour names such as background, surface, error or sev-critical, with #rrggbb values.",
        );
        colors.schema = Some(json!({
            "type": "object",
            "properties": {
                "all": {"type": "object"},
                "light": {"type": "object"},
                "dark": {"type": "object"},
            },
        }));
        let mut default_theme = axiom_fields::Field::choice(
            DEFAULT_THEME,
            "Default appearance",
            &[
                ("auto", "Follow the device"),
                ("light", "Light"),
                ("dark", "Dark"),
            ],
        )
        .with_default(json!("auto"))
        .with_help("Light or dark mode for people who have not chosen one themselves.");
        default_theme.required = Some(false);
        common::manifest(
            ID,
            NAME,
            "Product name, logo, browser icon, login message and colours of the web app",
            vec![
                common::setting(
                    APP_NAME,
                    FieldType::String,
                    "Product name",
                    json!(""),
                    "Shown in the top bar and the browser tab instead of AXIOM.",
                ),
                common::setting(
                    LOGO,
                    FieldType::String,
                    "Logo",
                    json!(""),
                    "Image shown next to the product name: a data URL (data:image/png;base64,…) or a path on this server. Easiest to set on the Branding page.",
                ),
                common::setting(
                    FAVICON,
                    FieldType::String,
                    "Browser icon",
                    json!(""),
                    "Icon of the browser tab, in the same form as the logo. The logo is used when this is empty.",
                ),
                common::setting(
                    LOGIN_MESSAGE,
                    FieldType::String,
                    "Login page message",
                    json!(""),
                    "Text shown above the sign-in form, for example whom to ask for an account.",
                ),
                default_theme,
                color(
                    ACCENT_LIGHT,
                    "Accent colour (light mode)",
                    "Colour of buttons, links and highlights in light mode, as #rrggbb. Empty keeps the built-in colour.",
                ),
                color(
                    ACCENT_DARK,
                    "Accent colour (dark mode)",
                    "Colour of buttons, links and highlights in dark mode, as #rrggbb. Empty keeps the built-in colour.",
                ),
                colors,
                common::legacy_setting(LEGACY_CONFIG, FieldType::Json, COLORS),
            ],
            &[],
            true,
        )
    }

    fn aliases(&self) -> &'static [&'static str] {
        &["customizetheme"]
    }

    fn router(&self) -> Router<AppContext> {
        Router::new().route("/theme", get(theme_route))
    }

    fn static_files(&self) -> &'static [(&'static str, &'static [u8])] {
        &[
            ("plugin.js", include_bytes!("static/plugin.js")),
            ("index.html", include_bytes!("static/index.html")),
            ("index.js", include_bytes!("static/index.js")),
        ]
    }

    fn frontend_settings(&self) -> Value {
        json!({"theme_url": format!("/api/plugins/{ID}/api/theme")})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_and_images() {
        assert!(is_color("#0b7a80") && is_color("#fff") && is_color("#0b7a80cc"));
        assert!(!is_color("red") && !is_color("#12345") && !is_color("#zzzzzz"));
        assert_eq!(color_name("risk-critical").as_deref(), Some("sev-critical"));
        assert_eq!(color_name("Primary").as_deref(), Some("primary"));
        assert!(color_name("x;y").is_none() && color_name("1a").is_none());
        let mut m = Map::new();
        merge_colors(
            &mut m,
            &json!({"colors": {"primary": "#112233", "bad": "url(x)", "risk-low": "#abc"}}),
        );
        assert_eq!(
            m,
            *json!({"primary": "#112233", "sev-low": "#abc"})
                .as_object()
                .unwrap()
        );
        assert!(image_source("data:image/png;base64,AAAA").is_some());
        assert!(image_source("/static/logo.svg").is_some());
        assert!(image_source("data:text/html;base64,AAAA").is_none());
        assert!(image_source("https://example.com/logo.png").is_none());
        assert!(image_source("//evil.example/logo.png").is_none());
    }
}
