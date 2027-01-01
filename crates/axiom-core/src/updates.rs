//! Tells superusers that a newer version is out.
//!
//! The daily task `check_updates` reads the version in `Cargo.toml` of the branch that
//! `deploy/update.sh` gets. The request says nothing about this server.

use std::time::Duration;

use serde_json::{Value, json};

use crate::{ApiError, AppContext};

const TASK: &str = "check_updates";
const RUNNING: &str = env!("CARGO_PKG_VERSION");

/// The numbers of a version, for comparing. What is not a version has none.
fn numbers(version: &str) -> Option<Vec<u64>> {
    let plain = version.split(['-', '+']).next()?;
    plain.split('.').map(|n| n.parse().ok()).collect()
}

fn is_newer(version: &str) -> bool {
    numbers(version) > numbers(RUNNING)
}

/// The version in `[workspace.package]` of a `Cargo.toml`.
fn version_in(manifest: &str) -> Option<&str> {
    let package = manifest.split("[workspace.package]").nth(1)?;
    let mut lines = package.lines().take_while(|l| !l.starts_with('['));
    let version = lines.find_map(|l| l.strip_prefix("version = \"")?.strip_suffix('"'))?;
    numbers(version).map(|_| version)
}

async fn ask(url: &str) -> Result<String, String> {
    let failed = |e: reqwest::Error| e.without_url().to_string();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(failed)?;
    let answer = client.get(url).send().await.map_err(failed)?;
    if !answer.status().is_success() {
        return Err(format!("the answer is {}", answer.status()));
    }
    let manifest = answer.text().await.map_err(failed)?;
    version_in(&manifest)
        .map(str::to_string)
        .ok_or_else(|| "the answer has no version".into())
}

/// The task. Without an answer, what the last one said stays.
pub async fn check(ctx: &AppContext) -> Result<String, ApiError> {
    let Some(url) = &ctx.settings.update_check_url else {
        return Ok("switched off".into());
    };
    let newest = ask(url).await.map_err(|why| {
        ApiError::bad_request(format!(
            "{url} did not say which version is the newest: {why}. \
             UPDATE_CHECK=false in app.env switches this off."
        ))
    })?;
    axiom_db::periodic::set_found(&ctx.db.pool, TASK, &newest).await?;
    Ok(if is_newer(&newest) {
        format!("{newest} is out, this is {RUNNING}")
    } else {
        format!("{RUNNING} is the newest version")
    })
}

/// What to run on the server for this version. An installation from images stays at the version that
/// its image names, until it gets another name.
fn command(image: Option<&str>, version: &str) -> String {
    match image.and_then(|i| i.rsplit_once(':')) {
        Some((image, tag)) if numbers(tag).is_some() => {
            format!("deploy/update.sh --image {image}:{version}")
        }
        _ => "deploy/update.sh".into(),
    }
}

/// The version to update to, if there is one.
pub async fn available(ctx: &AppContext) -> Result<Option<Value>, ApiError> {
    if ctx.settings.update_check_url.is_none() {
        return Ok(None);
    }
    let newest = axiom_db::periodic::found(&ctx.db.pool, TASK).await?;
    Ok(newest.filter(|v| is_newer(v)).map(|v| {
        let command = command(ctx.settings.image.as_deref(), &v);
        json!({"version": v, "running": RUNNING, "command": command})
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(numbers("0.10.0") > numbers("0.9.9"));
        assert!(numbers("1.0.0") > numbers("0.99.0"));
        assert!(!is_newer(RUNNING));
        assert!(!is_newer("latest"));
    }

    #[test]
    fn an_installation_from_images_needs_the_name_of_the_new_one() {
        let of = |image| command(image, "1.2.0");
        assert_eq!(of(None), "deploy/update.sh");
        assert_eq!(
            of(Some("registry.test:5000/axiom:1.1.0")),
            "deploy/update.sh --image registry.test:5000/axiom:1.2.0"
        );
        // Names that move, and what somebody built.
        for image in [
            "ghcr.io/x/axiom:latest",
            "axiom:dev",
            "registry.test:5000/axiom",
        ] {
            assert_eq!(of(Some(image)), "deploy/update.sh", "{image}");
        }
    }

    #[test]
    fn the_version_of_this_repository_is_found() {
        assert_eq!(
            version_in(include_str!("../../../Cargo.toml")),
            Some(RUNNING)
        );
    }
}
