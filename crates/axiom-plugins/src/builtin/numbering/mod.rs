//! numbering: gives every new project a sequential number, shown as a project tag (and so
//! available to report templates through the project's tags).
//!
//! The number comes from a counter in the plugin's key-value store; the tag is built from the
//! format setting, e.g. `SB-{year}-{n:03}` → `SB-2026-007`. Placeholders: `{n}` (the number,
//! `{n:04}` pads it with zeros to four digits), `{year}`, `{yy}`, `{month}`. When the format
//! contains the year, numbering restarts every year. Former name: `projectnumber`.

use axiom_config::Source;
use axiom_core::collab;
use axiom_core::events::Event;
use axiom_core::projects::ProjectService;
use axiom_core::{ApiError, AppContext, events};
use axiom_db::DbError;
use axiom_db::sqlx::{self, PgConnection};
use axiom_fields::FieldType;
use axiom_http::error::ApiResult;
use axiom_http::extract::AuthUser;
use axum::extract::{Path, State};
use axum::routing::get;
use axum::{Json, Router};
use chrono::Datelike;
use serde_json::{Value, json};
use uuid::Uuid;

use super::common;
use crate::kv;
use crate::manifest::Manifest;
use crate::registry::{BoxFuture, BuiltinPlugin};

pub const ID: &str = "b0ddfb79-ec4f-44c1-b81f-ac13275bc22c";
pub const NAME: &str = "numbering";

const FORMAT: &str = "PLUGIN_NUMBERING_FORMAT";
const START: &str = "PLUGIN_NUMBERING_START";
const LEGACY_PREFIX: &str = "PLUGIN_PROJECTNUMBER_PREFIX";
const DEFAULT_FORMAT: &str = "#{n}";
/// Without the number, all projects would get the same tag. A blank value means the default.
const FORMAT_PATTERN: &str = r"\s*|.*\{n(:[^{}]*)?\}.*";
/// Longest number with its zeros.
const MAX_WIDTH: usize = 20;

/// The tag for number `n` at time `now`.
pub fn format_number(format: &str, n: i64, now: chrono::DateTime<chrono::Utc>) -> String {
    let mut out = String::new();
    let mut rest = format;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('}') else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let token = &rest[open + 1..open + close];
        let (name, spec) = token.split_once(':').unwrap_or((token, ""));
        match name {
            "n" => {
                let width: usize = spec.trim_start_matches('0').parse().unwrap_or(0);
                let width = if spec.starts_with('0') { width } else { 0 };
                let width = width.min(MAX_WIDTH);
                out.push_str(&format!("{n:0width$}"));
            }
            "year" => out.push_str(&now.year().to_string()),
            "yy" => out.push_str(&format!("{:02}", now.year() % 100)),
            "month" => out.push_str(&format!("{:02}", now.month())),
            // Unknown placeholders stay as written.
            _ => out.push_str(&rest[open..=open + close]),
        }
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

fn uses_year(format: &str) -> bool {
    let names = format.split('{').skip(1);
    names
        .filter_map(|n| n.split([':', '}']).next())
        .any(|n| n == "year" || n == "yy")
}

/// The format in effect (the former prefix setting means `<prefix>{n}` while the format is
/// not set).
fn current_format(ctx: &AppContext) -> String {
    let explicit = ctx
        .config
        .source(FORMAT)
        .is_some_and(|s| s != Source::Default);
    if !explicit
        && let Some((Value::String(prefix), s)) = ctx.config.get_with_source(LEGACY_PREFIX)
        && s != Source::Default
    {
        return format!("{prefix}{{n}}");
    }
    ctx.config
        .get_str(FORMAT)
        .filter(|f| !f.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_FORMAT.into())
}

/// Numbers a project once; returns its tag (None when it was numbered already or is gone).
pub async fn assign(ctx: &AppContext, project_id: Uuid) -> Result<Option<String>, ApiError> {
    // Under the project's collaboration lock: a concurrent change by a user either sees the new
    // tag or is seen here. The counter, the note of the number and the tag are one transaction.
    let mut batch = collab::begin(ctx, project_id).await?;
    let Some(db) = batch.conn() else {
        return Ok(None);
    };
    let Some(tag) = number(ctx, db, project_id).await? else {
        return Ok(None);
    };
    batch.commit(ctx).await?;
    events::emit(
        ctx,
        "project.updated",
        Some(project_id),
        None,
        None,
        json!({"tags_added": [tag]}),
    );
    Ok(Some(tag))
}

async fn number(
    ctx: &AppContext,
    db: &mut PgConnection,
    project_id: Uuid,
) -> Result<Option<String>, ApiError> {
    let plugin = common::uuid(ID);
    let tags = sqlx::query_scalar::<_, Vec<String>>("SELECT tags FROM projects WHERE id = $1");
    let tags = tags.bind(project_id).fetch_optional(&mut *db).await;
    let Some(tags) = tags.map_err(DbError::from)? else {
        return Ok(None);
    };
    let now = chrono::Utc::now();
    let format = current_format(ctx);
    let start = ctx
        .config
        .get_f64(START)
        .filter(|s| s.is_finite() && *s >= 0.0)
        .map(|s| s as i64)
        .unwrap_or(1);
    let counter = if uses_year(&format) {
        format!("counter:{}", now.year())
    } else {
        "counter".to_string()
    };
    let n = kv::next_number(db, plugin, &counter, start).await?;
    let tag = format_number(&format, n, now);
    let key = format!("project:{project_id}");
    if !kv::insert_new(db, plugin, &key, &json!({"number": n, "tag": tag})).await? {
        return Ok(None);
    }
    // A copy brings the number of the project it was made from.
    sqlx::query(
        "UPDATE projects SET updated = now(), search_dirty = true, tags = ARRAY(
             SELECT t FROM unnest($2::text[]) WITH ORDINALITY AS old(t, i) WHERE NOT EXISTS (
                 SELECT FROM plugin_kv WHERE plugin_id = $3 AND starts_with(key, 'project:') AND value->>'tag' = t)
             ORDER BY i) || $4::text
         WHERE id = $1",
    )
    .bind(project_id)
    .bind(tags)
    .bind(plugin)
    .bind(&tag)
    .execute(db)
    .await
    .map_err(DbError::from)?;
    Ok(Some(tag))
}

/// Projects of the last hour without a number: the server stopped before it gave them one.
async fn missed(ctx: &AppContext) -> Result<Vec<Uuid>, ApiError> {
    let ids = sqlx::query_scalar(
        "SELECT id FROM projects WHERE created > now() - interval '1 hour' AND NOT EXISTS (
             SELECT FROM plugin_kv WHERE plugin_id = $1 AND key = 'project:' || projects.id)
         ORDER BY created",
    )
    .bind(common::uuid(ID))
    .fetch_all(&ctx.db.pool)
    .await;
    Ok(ids.map_err(DbError::from)?)
}

async fn assign_or_warn(ctx: &AppContext, project_id: Uuid) {
    if let Err(e) = assign(ctx, project_id).await {
        tracing::warn!(plugin = NAME, project = %project_id, "numbering failed: {}", e.message());
    }
}

/// `GET …/projects/<id>`: the number of a project the caller can see.
async fn project_number(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(project_id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    ProjectService::get_visible(&ctx, &auth.caller(), project_id).await?;
    let v = kv::get(&ctx, common::uuid(ID), &format!("project:{project_id}")).await?;
    Ok(Json(v.unwrap_or(json!({"number": null, "tag": null}))))
}

pub struct Numbering;

impl BuiltinPlugin for Numbering {
    fn manifest(&self) -> Manifest {
        let mut format = common::setting(
            FORMAT,
            FieldType::String,
            "Project number format",
            json!(DEFAULT_FORMAT),
            "Tag added to new projects. {n} is the number and must be there ({n:03} pads it to three digits); {year}, {yy} and {month} are the creation date. With the year in the format, numbering restarts every year.",
        );
        format.pattern = Some(FORMAT_PATTERN.into());
        common::manifest(
            ID,
            NAME,
            "Gives every new project a sequential number, added to its tags",
            vec![
                format,
                common::setting(
                    START,
                    FieldType::Number,
                    "First project number",
                    json!(1),
                    "Lowest number to hand out. Raising it lets numbering continue from an older system; lowering it never reuses numbers.",
                ),
                common::legacy_setting(LEGACY_PREFIX, FieldType::String, FORMAT),
            ],
            &["project.created"],
            false,
        )
    }

    fn aliases(&self) -> &'static [&'static str] {
        &["projectnumber"]
    }

    fn router(&self) -> Router<AppContext> {
        Router::new().route("/projects/{project_id}", get(project_number))
    }

    fn on_start(&self, ctx: AppContext) -> BoxFuture {
        Box::pin(async move {
            match missed(&ctx).await {
                Ok(ids) => {
                    for id in ids {
                        assign_or_warn(&ctx, id).await;
                    }
                }
                Err(e) => tracing::warn!(plugin = NAME, "numbering failed: {}", e.message()),
            }
        })
    }

    fn on_event(&self, ctx: AppContext, event: Event) -> BoxFuture {
        Box::pin(async move {
            if event.kind == "project.created"
                && let Some(id) = event.project_id
            {
                assign_or_warn(&ctx, id).await;
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn formats() {
        let at = chrono::Utc.with_ymd_and_hms(2026, 3, 9, 12, 0, 0).unwrap();
        assert_eq!(format_number("#{n}", 7, at), "#7");
        assert_eq!(format_number("SB-{year}-{n:03}", 7, at), "SB-2026-007");
        assert_eq!(format_number("{yy}{month}-{n:4}", 12, at), "2603-12");
        assert_eq!(format_number("P{x}{n}", 1, at), "P{x}1");
        assert_eq!(format_number("open {n", 1, at), "open {n");
        assert!(uses_year("A-{yy}") && !uses_year("#{n}"));
        // A year is a year also with a width, which only numbers have.
        assert_eq!(format_number("{year:4}/{n}", 7, at), "2026/7");
        assert!(uses_year("{year:4}/{n}") && !uses_year("{years}"));
        let wide = format_number("{n:0999999999}", 7, at);
        assert_eq!(wide, format!("{:020}", 7));
    }
}
