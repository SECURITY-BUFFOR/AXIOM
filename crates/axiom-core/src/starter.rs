//! Starter content shipped with AXIOM (`designs/`): the design "Security Buffor Penetration Test
//! Report" and common finding templates. `seed` adds what is missing and never overwrites.

use serde_json::{Value, json};
use uuid::Uuid;

use crate::access::Caller;
use crate::import_export::{self, ArchiveWriter, ImportOptions};
use crate::users::User;
use crate::{ApiError, AppContext};

const DESIGN: &str = include_str!("../../../designs/security-buffor-report/design.json");
const TEMPLATE: &str = include_str!("../../../designs/security-buffor-report/template.html");
const STYLES: &str = include_str!("../../../designs/security-buffor-report/styles.css");
const TEMPLATES: &str = include_str!("../../../designs/finding-templates.json");

macro_rules! assets {
    ($($name:literal),* $(,)?) => {
        &[$((
            $name,
            include_bytes!(concat!("../../../designs/security-buffor-report/assets/", $name)),
        )),*]
    };
}

/// The fonts and pictures of the design, and the licences of the fonts.
const ASSETS: &[(&str, &[u8])] = assets![
    "cover-computer.png",
    "end-computer.png",
    "IBM-VGA-9x16.woff2",
    "IBM-VGA-CREDITS.txt",
    "IBMPlex-OFL.txt",
    "IBMPlexMono-Regular.woff2",
    "IBMPlexSans-Italic.woff2",
    "IBMPlexSans-Regular.woff2",
    "IBMPlexSans-SemiBold.woff2",
    "IBMPlexSans-SemiBoldItalic.woff2",
    "sb-computer.png",
    "top-bar.svg",
];

/// Tag prefix that identifies each starter template (`axiom-starter:<key>`).
const STARTER_TAG: &str = "axiom-starter:";

pub fn design_json() -> Value {
    let mut d: Value = serde_json::from_str(DESIGN).expect("valid starter design");
    d["report_template"] = json!(TEMPLATE);
    d["report_styles"] = json!(STYLES);
    d
}

/// The archive for the import of a design with the files of the starter design.
pub async fn archive(design: Value) -> Result<Vec<u8>, ApiError> {
    let id = archive_id(&design);
    let mut w = ArchiveWriter::start();
    w.add_json(id, design).await;
    for (name, data) in ASSETS {
        w.add_file(&format!("{id}-assets/{name}"), *data).await;
    }
    w.finish().await
}

#[derive(Debug, Default, PartialEq)]
pub struct Seeded {
    pub designs: usize,
    pub templates: usize,
}

fn archive_id(v: &Value) -> Uuid {
    v["id"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .unwrap_or_else(Uuid::new_v4)
}

fn starter_key(tags: &[String]) -> Option<&str> {
    tags.iter()
        .find(|t| t.starts_with(STARTER_TAG))
        .map(String::as_str)
}

/// Imports the starter design (as a global design, when no global design has its name) and
/// the starter templates whose `axiom-starter:<key>` tag no template has. `user` acts as a
/// superuser in admin mode (designer and template editor rights).
pub async fn seed(ctx: &AppContext, user: &User) -> Result<Seeded, ApiError> {
    let caller = Caller::new(user.clone(), true);
    if !caller.is_designer() || !caller.is_template_editor() {
        return Err(ApiError::denied());
    }
    let mut out = Seeded::default();
    let opts = ImportOptions::default();

    let design = design_json();
    let name = design["name"].clone();
    let have_design = axiom_db::designs::list_global(&ctx.db.pool)
        .await?
        .iter()
        .any(|d| name == d.name.as_str());
    if !have_design {
        let archive = archive(design).await?;
        out.designs = import_export::designs::import(ctx, &caller, archive, Some("global"), &opts)
            .await?
            .len();
    }

    let filter = axiom_db::templates::TemplateListFilter::default();
    let have: Vec<String> = axiom_db::templates::list(&ctx.db.pool, &filter, None)
        .await?
        .iter()
        .filter_map(|t| starter_key(&t.tags).map(str::to_string))
        .collect();
    let all: Vec<Value> = serde_json::from_str(TEMPLATES).expect("valid starter templates");
    let mut w = ArchiveWriter::start();
    let mut n = 0;
    for t in all {
        let tags: Vec<String> = t["tags"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        if starter_key(&tags).is_some_and(|k| have.iter().any(|h| h == k)) {
            continue;
        }
        w.add_json(archive_id(&t), t).await;
        n += 1;
    }
    if n > 0 {
        out.templates = import_export::templates::import(ctx, &caller, w.finish().await?, &opts)
            .await?
            .len();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_files_are_valid() {
        let d = design_json();
        assert_eq!(d["format"], "projecttypes/v2");
        axiom_fields::parse_and_validate(&d).expect("starter design definition");
        // Every file that the design uses is there, and none that it does not use.
        let used = format!("{TEMPLATE}{STYLES}");
        for (name, data) in ASSETS {
            assert!(!data.is_empty(), "{name}");
            let licence = name.ends_with(".txt");
            assert!(
                licence || used.contains(&format!("/assets/name/{name}")),
                "{name}"
            );
        }
        for part in used.split("/assets/name/").skip(1) {
            let name = part.split(['"', ')']).next().unwrap();
            assert!(ASSETS.iter().any(|(n, _)| *n == name), "{name}");
        }
        // Reports of other people must not go out in somebody's name.
        let all = format!("{TEMPLATE}{STYLES}{DESIGN}");
        for word in ["Krzysztof", "h4mr3r", "zł", "ą", "ę", "ś", "ż"] {
            assert!(!all.contains(word), "{word}");
        }
        let all: Vec<Value> = serde_json::from_str(TEMPLATES).unwrap();
        assert!(all.len() >= 18);
        let mut keys: Vec<String> = Vec::new();
        for t in &all {
            let tags: Vec<String> = serde_json::from_value(t["tags"].clone()).unwrap();
            let key = starter_key(&tags).expect("starter key").to_string();
            assert!(!keys.contains(&key), "{key} twice");
            keys.push(key);
        }
    }
}
