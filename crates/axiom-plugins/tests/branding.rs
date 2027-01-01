//! The branding plugin with its former setting.
//!
//! Needs DATABASE_URL: `DATABASE_URL=… cargo test -p axiom-plugins --test branding -- --include-ignored`

#![allow(clippy::result_large_err)]

#[path = "../../axiom-http/tests/common/mod.rs"]
mod common;
mod support;

use axiom_plugins::builtin::branding;
use common::*;
use http::StatusCode;
use serde_json::json;

/// The page sends all its fields, also the empty one of the colours.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn former_colours_survive_a_change_of_something_else() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let former = json!({"all": {"colors": {"primary": "#123456"}}}).to_string();
    let settings = [("PLUGIN_CUSTOMIZETHEME_CONFIG", json!(former))];
    let (router, _) = support::app(&ctx, &["branding"], &settings).await;
    let mut c = support::admin(&ctx, &router).await;
    let change = json!({"PLUGIN_BRANDING_COLORS": "", "PLUGIN_BRANDING_APP_NAME": "New"});
    let (s, body) = c.patch("/api/v1/utils/configuration/", change).await;
    assert_eq!(s, StatusCode::OK, "{body}");
    let theme = format!("/api/plugins/{}/api/theme", branding::ID);
    let (_, theme) = c.get(&theme).await;
    assert_eq!(theme["app_name"], "New");
    assert!(theme.to_string().contains("#123456"), "{theme}");
}
