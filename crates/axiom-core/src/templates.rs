//! Finding templates: translations (exactly one main translation), status, tags, images,
//! usage count, edit locks; templates from findings.
//!
//! Everyone signed in reads templates; template editors (and superusers in admin mode) change
//! them. Translation data holds only the fields it sets; other translations take missing
//! fields from the main one.

use axiom_db::templates::{TemplateListFilter, TemplateRow, TranslationRow};
use axiom_fields::{Field, fields_to_json};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::access::Caller;
use crate::audit::{self, Event, Subject};
use crate::design_defaults;
use crate::designs::Design;
use crate::domain::{Links, id_field, language_field, status_field, tags_field};
use crate::fielddata;
use crate::files::{self, Owner};
use crate::history::{self, HistoryEvent, HistoryKind, HistoryObject};
use crate::locks::{self, LockOutcome, LockTarget};
use crate::pagination::{Page, PageRequest};
use crate::projects::ProjectService;
use crate::{ApiError, AppContext};

#[derive(Clone, Debug)]
pub struct Translation {
    pub row: TranslationRow,
    pub data: Map<String, Value>,
}

#[derive(Clone, Debug)]
pub struct Template {
    pub row: TemplateRow,
    pub translations: Vec<Translation>,
}

/// Score and level of finding data: the CVSS score; as level a `severity` level name when set,
/// otherwise the level of the score.
pub fn risk_of(data: &Map<String, Value>) -> (Option<f64>, String) {
    let score = data
        .get("cvss")
        .and_then(Value::as_str)
        .and_then(axiom_cvss::final_score_of);
    let level = data
        .get("severity")
        .and_then(Value::as_str)
        .filter(|s| axiom_cvss::Level::parse(s).is_some())
        .map(str::to_string)
        .unwrap_or_else(|| axiom_cvss::Level::for_score(score).as_str().to_string());
    (score, level)
}

/// The title of the main translation (for the audit log).
pub fn template_title(t: &Template) -> String {
    t.main()
        .and_then(|m| m.data.get("title").and_then(Value::as_str))
        .unwrap_or_default()
        .to_string()
}

impl Template {
    pub fn id(&self) -> Uuid {
        self.row.id
    }

    pub fn main(&self) -> Option<&Translation> {
        self.translations
            .iter()
            .find(|t| t.row.is_main)
            .or(self.translations.first())
    }

    /// Data of the translation in `language` (the main one when there is none), with missing
    /// fields taken from the main translation.
    pub fn data_for(&self, language: Option<&str>) -> Map<String, Value> {
        let main = self.main().map(|t| t.data.clone()).unwrap_or_default();
        let chosen = language.and_then(|l| self.translations.iter().find(|t| t.row.language == l));
        match chosen {
            Some(t) if !t.row.is_main => {
                let mut out = main;
                for (k, v) in &t.data {
                    out.insert(k.clone(), v.clone());
                }
                out
            }
            _ => main,
        }
    }

    pub fn translation_json(&self, t: &Translation) -> Value {
        let (score, level) = risk_of(&self.data_for(Some(&t.row.language)));
        json!({
            "id": t.row.id,
            "created": t.row.created,
            "updated": t.row.updated,
            "language": t.row.language,
            "status": t.row.status,
            "is_main": t.row.is_main,
            "risk_score": score,
            "risk_level": level,
            "data": t.data,
        })
    }

    /// List entry.
    pub fn short_json(&self, links: &Links) -> Value {
        json!({
            "id": self.row.id,
            "created": self.row.created,
            "updated": self.row.updated,
            "details": links.url(&format!("/api/v1/findingtemplates/{}/", self.row.id)),
            "images": links.url(&format!("/api/v1/findingtemplates/{}/images/", self.row.id)),
            "usage_count": self.row.usage_count,
            "source": self.row.source,
            "tags": self.row.tags,
            "translations": self.translations.iter().map(|t| self.translation_json(t)).collect::<Vec<_>>(),
        })
    }

    pub async fn json(&self, ctx: &AppContext, links: &Links) -> Result<Value, ApiError> {
        let mut v = self.short_json(links);
        let m = v.as_object_mut().expect("object");
        m.insert(
            "lock_info".into(),
            locks::lock_info(ctx, LockTarget::Template, self.row.id).await?,
        );
        m.insert("copy_of".into(), json!(self.row.copy_of_id));
        Ok(v)
    }

    fn search_text(&self) -> String {
        let mut texts = Vec::new();
        for t in &self.translations {
            files::strings_of(&Value::Object(t.data.clone()), &mut texts);
        }
        texts.extend(self.row.tags.iter().cloned());
        texts.join("\n").to_lowercase()
    }
}

/// A translation of an imported template.
#[derive(Clone, Debug)]
pub struct ImportedTranslation {
    pub language: String,
    pub is_main: bool,
    pub status: String,
    pub data: Map<String, Value>,
}

/// A translation from a request.
struct TranslationInput {
    id: Option<Uuid>,
    language: Option<String>,
    is_main: Option<bool>,
    status: Option<String>,
    data: Option<Map<String, Value>>,
}

fn translation_input(ctx: &AppContext, v: &Value) -> Result<TranslationInput, ApiError> {
    let Value::Object(m) = v else {
        return Err(ApiError::field(
            "translations",
            "Expected an object per translation.",
        ));
    };
    let data = match m.get("data") {
        None | Some(Value::Null) => None,
        Some(Value::Object(d)) => Some(d.clone()),
        Some(_) => return Err(ApiError::field("data", "Expected an object.")),
    };
    Ok(TranslationInput {
        id: id_field(m, "id")?.flatten(),
        language: language_field(m, "language")?,
        is_main: m.get("is_main").and_then(Value::as_bool),
        status: status_field(ctx, m, "status")?,
        data,
    })
}

fn unique_language(e: axiom_db::DbError) -> ApiError {
    if e.is_unique_violation() {
        ApiError::field(
            "language",
            "The template already has a translation in this language.",
        )
    } else {
        e.into()
    }
}

pub struct TemplateService;

impl TemplateService {
    pub async fn load(ctx: &AppContext, id: Uuid) -> Result<Template, ApiError> {
        let row = axiom_db::templates::get(&ctx.db.pool, id)
            .await?
            .ok_or_else(ApiError::not_found)?;
        let mut all = Self::with_translations(ctx, vec![row]).await?;
        Ok(all.remove(0))
    }

    async fn with_translations(
        ctx: &AppContext,
        rows: Vec<TemplateRow>,
    ) -> Result<Vec<Template>, ApiError> {
        let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
        let mut trs = axiom_db::templates::translations(&ctx.db.pool, &ids).await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let mine: Vec<TranslationRow> = {
                let (a, b): (Vec<_>, Vec<_>) =
                    trs.into_iter().partition(|t| t.template_id == row.id);
                trs = b;
                a
            };
            let mut translations = Vec::with_capacity(mine.len());
            for t in mine {
                let data = match ctx.cipher.dec_json::<Value>(&t.data)? {
                    Value::Object(m) => m,
                    _ => Map::new(),
                };
                translations.push(Translation { row: t, data });
            }
            out.push(Template { row, translations });
        }
        Ok(out)
    }

    pub fn require_editor(caller: &Caller) -> Result<(), ApiError> {
        if caller.is_template_editor() {
            Ok(())
        } else {
            Err(ApiError::denied())
        }
    }

    /// Finding fields templates offer: the union of every global design's finding fields
    /// (first definition of an id wins); the default finding fields without global designs.
    pub async fn field_definition(ctx: &AppContext) -> Result<Vec<Field>, ApiError> {
        let mut out: Vec<Field> = Vec::new();
        for row in axiom_db::designs::list_global(&ctx.db.pool).await? {
            let d = Design::from_row(ctx, row)?;
            for f in d.fields().finding_fields {
                if !out.iter().any(|o| o.id == f.id) {
                    out.push(f);
                }
            }
        }
        if out.is_empty() {
            out = design_defaults::default_fields().finding_fields;
        }
        Ok(out)
    }

    pub async fn field_definition_json(ctx: &AppContext) -> Result<Value, ApiError> {
        Ok(fields_to_json(&Self::field_definition(ctx).await?))
    }

    fn check_data(fields: &[Field], data: &Map<String, Value>, main: bool) -> Result<(), ApiError> {
        if main
            && !data
                .get("title")
                .and_then(Value::as_str)
                .is_some_and(|t| !t.trim().is_empty())
        {
            return Err(ApiError::with_body(
                400,
                json!({"data": {"title": ["The main translation needs a title."]}}),
            ));
        }
        // Only the fields the translation sets are checked.
        fielddata::check_for_save(fields, data, data)
    }

    pub async fn list(
        ctx: &AppContext,
        _caller: &Caller,
        f: &TemplateListFilter,
        page: PageRequest,
    ) -> Result<Page<Template>, ApiError> {
        let mut rows = axiom_db::templates::list(&ctx.db.pool, f).await?;
        // Narrow down through the blind index before opening any sealed data; the exact
        // check below removes trigram false positives.
        if let Some(needle) = f.search.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            crate::search::refresh_templates(ctx).await?;
            if let Some(ids) = crate::search::matching(ctx, crate::search::TEMPLATE, needle).await?
            {
                rows.retain(|r| ids.contains(&r.id));
            }
        }
        let mut all = Self::with_translations(ctx, rows).await?;
        if let Some(needle) = f.search.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let words: Vec<String> = needle
                .to_lowercase()
                .split_whitespace()
                .map(str::to_string)
                .collect();
            all.retain(|t| {
                let text = t.search_text();
                words.iter().all(|w| text.contains(w))
            });
        }
        if !f.language.is_empty() {
            all.retain(|t| {
                t.translations
                    .iter()
                    .any(|x| f.language.contains(&x.row.language))
            });
        }
        if !f.status.is_empty() {
            all.retain(|t| {
                t.translations
                    .iter()
                    .any(|x| f.status.contains(&x.row.status))
            });
        }
        if !f.risk_level.is_empty() {
            all.retain(|t| f.risk_level.contains(&risk_of(&t.data_for(None)).1));
        }
        match f.ordering.as_deref() {
            Some("risk") => all.sort_by(|a, b| {
                let (x, y) = (risk_of(&a.data_for(None)).0, risk_of(&b.data_for(None)).0);
                x.unwrap_or(-1.0).total_cmp(&y.unwrap_or(-1.0))
            }),
            Some("-risk") => all.sort_by(|a, b| {
                let (x, y) = (risk_of(&a.data_for(None)).0, risk_of(&b.data_for(None)).0);
                y.unwrap_or(-1.0).total_cmp(&x.unwrap_or(-1.0))
            }),
            _ => {}
        }
        Ok(page.slice(all))
    }

    pub async fn tags(ctx: &AppContext) -> Result<Vec<String>, ApiError> {
        Ok(axiom_db::templates::tags(&ctx.db.pool).await?)
    }

    async fn record(ctx: &AppContext, caller: &Caller, t: &Template, kind: HistoryKind) {
        history::record(
            ctx,
            HistoryEvent {
                kind,
                object: HistoryObject::Template,
                object_id: t.id().to_string(),
                project_id: None,
                user_id: Some(caller.id()),
                snapshot: t.short_json(&Links::default()),
            },
        )
        .await;
    }

    /// Writes translations for a template; the first one marked main (or the first one) is
    /// main. Existing ones are matched by id, then by language.
    async fn write_translations(
        ctx: &AppContext,
        template_id: Uuid,
        existing: &[Translation],
        inputs: Vec<TranslationInput>,
        delete_missing: bool,
    ) -> Result<(), ApiError> {
        let fields = Self::field_definition(ctx).await?;
        let main_index = inputs
            .iter()
            .position(|t| t.is_main == Some(true))
            .or_else(|| {
                // Keep the current main when it is still listed.
                inputs.iter().position(|t| {
                    existing.iter().any(|e| {
                        e.row.is_main
                            && (Some(e.row.id) == t.id
                                || t.language.as_deref() == Some(&e.row.language))
                    })
                })
            })
            .unwrap_or(0);
        let mut seen_languages: Vec<String> = Vec::new();
        let mut tx = ctx.db.pool.begin().await.map_err(axiom_db::DbError::from)?;
        axiom_db::templates::clear_main(&mut *tx, template_id).await?;
        let mut kept: Vec<Uuid> = Vec::new();
        for (i, input) in inputs.into_iter().enumerate() {
            let is_main = i == main_index;
            let current = existing.iter().find(|e| {
                Some(e.row.id) == input.id
                    || (input.id.is_none() && input.language.as_deref() == Some(&e.row.language))
            });
            if input.id.is_some() && current.is_none() {
                return Err(ApiError::field("translations", "Unknown translation."));
            }
            let language = input
                .language
                .or_else(|| current.map(|c| c.row.language.clone()))
                .ok_or_else(|| ApiError::field("language", "This field is required."))?;
            if seen_languages.contains(&language) {
                return Err(ApiError::field(
                    "language",
                    "Each language can have only one translation.",
                ));
            }
            seen_languages.push(language.clone());
            let data = input
                .data
                .or_else(|| current.map(|c| c.data.clone()))
                .unwrap_or_default();
            Self::check_data(&fields, &data, is_main)?;
            let status = input
                .status
                .or_else(|| current.map(|c| c.row.status.clone()))
                .unwrap_or_else(|| "in-progress".into());
            let sealed = ctx.cipher.enc_json(&Value::Object(data))?;
            match current {
                Some(c) => {
                    axiom_db::templates::update_translation(
                        &mut *tx, c.row.id, &language, is_main, &status, &sealed,
                    )
                    .await
                    .map_err(unique_language)?;
                    kept.push(c.row.id);
                }
                None => {
                    let row = axiom_db::templates::insert_translation(
                        &mut *tx,
                        Uuid::new_v4(),
                        template_id,
                        &language,
                        is_main,
                        &status,
                        &sealed,
                    )
                    .await
                    .map_err(unique_language)?;
                    kept.push(row.id);
                }
            }
        }
        if delete_missing {
            for e in existing.iter().filter(|e| !kept.contains(&e.row.id)) {
                axiom_db::templates::delete_translation(&mut *tx, e.row.id).await?;
            }
        }
        tx.commit().await.map_err(axiom_db::DbError::from)?;
        Ok(())
    }

    fn translations_input(
        ctx: &AppContext,
        input: &Map<String, Value>,
    ) -> Result<Option<Vec<TranslationInput>>, ApiError> {
        match input.get("translations") {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Array(a)) => {
                if a.is_empty() {
                    return Err(ApiError::field(
                        "translations",
                        "A template needs at least one translation.",
                    ));
                }
                a.iter()
                    .map(|v| translation_input(ctx, v))
                    .collect::<Result<Vec<_>, _>>()
                    .map(Some)
            }
            Some(_) => Err(ApiError::field(
                "translations",
                "Expected a list of translations.",
            )),
        }
    }

    pub async fn create(
        ctx: &AppContext,
        caller: &Caller,
        input: &Map<String, Value>,
    ) -> Result<Template, ApiError> {
        Self::require_editor(caller)?;
        let translations = Self::translations_input(ctx, input)?
            .ok_or_else(|| ApiError::field("translations", "This field is required."))?;
        let tags = tags_field(input, "tags")?.unwrap_or_default();
        let t = Self::insert(
            ctx,
            caller,
            Uuid::new_v4(),
            &tags,
            translations,
            "created",
            None,
        )
        .await?;
        Self::audit(ctx, caller, &t, Event::TemplateCreated, json!({})).await;
        Ok(t)
    }

    async fn audit(ctx: &AppContext, caller: &Caller, t: &Template, event: Event, details: Value) {
        let subject = Subject::template(t.id(), template_title(t));
        audit::record(ctx, event, Some(&caller.user), Some(subject), details).await;
    }

    /// Inserts an imported template (`source` `imported`) with the given id. Translation data
    /// is stored as given (unknown fields kept); the main translation needs a title.
    pub async fn insert_imported(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
        tags: &[String],
        translations: Vec<ImportedTranslation>,
    ) -> Result<Template, ApiError> {
        Self::require_editor(caller)?;
        let inputs = translations
            .into_iter()
            .map(|t| TranslationInput {
                id: None,
                language: Some(t.language),
                is_main: Some(t.is_main),
                status: Some(t.status),
                data: Some(t.data),
            })
            .collect();
        Self::insert(ctx, caller, id, tags, inputs, "imported", None).await
    }

    async fn insert(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
        tags: &[String],
        translations: Vec<TranslationInput>,
        source: &str,
        copy_of: Option<Uuid>,
    ) -> Result<Template, ApiError> {
        let row = axiom_db::templates::insert(&ctx.db.pool, id, tags, source, copy_of).await?;
        if let Err(e) = Self::write_translations(ctx, row.id, &[], translations, false).await {
            axiom_db::templates::delete(&ctx.db.pool, row.id).await?;
            return Err(e);
        }
        let t = Self::load(ctx, row.id).await?;
        Self::record(ctx, caller, &t, HistoryKind::Created).await;
        Ok(t)
    }

    /// `PATCH`/`PUT`: tags and translations (a given list replaces the translations).
    pub async fn update(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
        input: &Map<String, Value>,
    ) -> Result<Template, ApiError> {
        Self::require_editor(caller)?;
        let t = Self::load(ctx, id).await?;
        locks::ensure_not_locked_by_other(ctx, LockTarget::Template, id, caller.id()).await?;
        let tags = tags_field(input, "tags")?;
        if let Some(list) = Self::translations_input(ctx, input)? {
            Self::write_translations(ctx, id, &t.translations, list, true).await?;
        }
        axiom_db::templates::touch(&ctx.db.pool, id, tags.as_deref()).await?;
        let t = Self::load(ctx, id).await?;
        Self::record(ctx, caller, &t, HistoryKind::Changed).await;
        Ok(t)
    }

    pub async fn delete(ctx: &AppContext, caller: &Caller, id: Uuid) -> Result<(), ApiError> {
        Self::require_editor(caller)?;
        let t = Self::load(ctx, id).await?;
        locks::ensure_not_locked_by_other(ctx, LockTarget::Template, id, caller.id()).await?;
        Self::record(ctx, caller, &t, HistoryKind::Deleted).await;
        axiom_db::templates::delete(&ctx.db.pool, id).await?;
        files::delete_owner(ctx, Owner::template(id)).await?;
        crate::search::forget(ctx, crate::search::TEMPLATE, id).await?;
        locks::clear(ctx, LockTarget::Template, id).await?;
        Self::audit(ctx, caller, &t, Event::TemplateDeleted, json!({})).await;
        Ok(())
    }

    pub async fn copy(ctx: &AppContext, caller: &Caller, id: Uuid) -> Result<Template, ApiError> {
        Self::require_editor(caller)?;
        let src = Self::load(ctx, id).await?;
        let translations = src
            .translations
            .iter()
            .map(|t| TranslationInput {
                id: None,
                language: Some(t.row.language.clone()),
                is_main: Some(t.row.is_main),
                status: Some(t.row.status.clone()),
                data: Some(t.data.clone()),
            })
            .collect();
        let t = Self::insert(
            ctx,
            caller,
            Uuid::new_v4(),
            &src.row.tags,
            translations,
            "copied",
            Some(id),
        )
        .await?;
        files::copy_all(ctx, Owner::template(id), Owner::template(t.id())).await?;
        let copy_of = json!({"copy_of": {"id": id, "title": template_title(&src)}});
        Self::audit(ctx, caller, &t, Event::TemplateCreated, copy_of).await;
        Ok(t)
    }

    pub async fn lock(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
    ) -> Result<(Template, bool), ApiError> {
        Self::require_editor(caller)?;
        let t = Self::load(ctx, id).await?;
        let created = matches!(
            locks::lock(ctx, LockTarget::Template, id, caller.id()).await?,
            LockOutcome::Created
        );
        Ok((t, created))
    }

    pub async fn unlock(ctx: &AppContext, caller: &Caller, id: Uuid) -> Result<Template, ApiError> {
        let t = Self::load(ctx, id).await?;
        locks::unlock(ctx, LockTarget::Template, id, caller.id()).await?;
        Ok(t)
    }

    // ---- translations ----

    pub async fn add_translation(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
        input: &Value,
    ) -> Result<Value, ApiError> {
        Self::require_editor(caller)?;
        let t = Self::load(ctx, id).await?;
        locks::ensure_not_locked_by_other(ctx, LockTarget::Template, id, caller.id()).await?;
        let new = translation_input(ctx, input)?;
        let language = new
            .language
            .clone()
            .ok_or_else(|| ApiError::field("language", "This field is required."))?;
        if t.translations.iter().any(|x| x.row.language == language) {
            return Err(ApiError::field(
                "language",
                "The template already has a translation in this language.",
            ));
        }
        let mut list: Vec<TranslationInput> = t
            .translations
            .iter()
            .map(|x| TranslationInput {
                id: Some(x.row.id),
                language: None,
                is_main: Some(x.row.is_main && new.is_main != Some(true)),
                status: None,
                data: None,
            })
            .collect();
        list.push(TranslationInput { id: None, ..new });
        Self::write_translations(ctx, id, &t.translations, list, false).await?;
        axiom_db::templates::touch(&ctx.db.pool, id, None).await?;
        let t = Self::load(ctx, id).await?;
        Self::record(ctx, caller, &t, HistoryKind::Changed).await;
        let created = t
            .translations
            .iter()
            .find(|x| x.row.language == language)
            .ok_or_else(ApiError::not_found)?;
        Ok(t.translation_json(created))
    }

    pub async fn translation(ctx: &AppContext, id: Uuid, tid: Uuid) -> Result<Value, ApiError> {
        let t = Self::load(ctx, id).await?;
        let tr = t
            .translations
            .iter()
            .find(|x| x.row.id == tid)
            .ok_or_else(ApiError::not_found)?;
        Ok(t.translation_json(tr))
    }

    pub async fn update_translation(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
        tid: Uuid,
        input: &Value,
    ) -> Result<Value, ApiError> {
        Self::require_editor(caller)?;
        let t = Self::load(ctx, id).await?;
        locks::ensure_not_locked_by_other(ctx, LockTarget::Template, id, caller.id()).await?;
        if !t.translations.iter().any(|x| x.row.id == tid) {
            return Err(ApiError::not_found());
        }
        let mut change = translation_input(ctx, input)?;
        change.id = Some(tid);
        let becomes_main = change.is_main == Some(true);
        let list: Vec<TranslationInput> = t
            .translations
            .iter()
            .map(|x| {
                if x.row.id == tid {
                    TranslationInput {
                        id: Some(tid),
                        language: change.language.take(),
                        is_main: Some(becomes_main || x.row.is_main),
                        status: change.status.take(),
                        data: change.data.take(),
                    }
                } else {
                    TranslationInput {
                        id: Some(x.row.id),
                        language: None,
                        is_main: Some(x.row.is_main && !becomes_main),
                        status: None,
                        data: None,
                    }
                }
            })
            .collect();
        Self::write_translations(ctx, id, &t.translations, list, false).await?;
        axiom_db::templates::touch(&ctx.db.pool, id, None).await?;
        let t = Self::load(ctx, id).await?;
        Self::record(ctx, caller, &t, HistoryKind::Changed).await;
        Self::translation(ctx, id, tid).await
    }

    pub async fn delete_translation(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
        tid: Uuid,
    ) -> Result<(), ApiError> {
        Self::require_editor(caller)?;
        let t = Self::load(ctx, id).await?;
        locks::ensure_not_locked_by_other(ctx, LockTarget::Template, id, caller.id()).await?;
        let tr = t
            .translations
            .iter()
            .find(|x| x.row.id == tid)
            .ok_or_else(ApiError::not_found)?;
        if tr.row.is_main {
            return Err(ApiError::bad_request(
                "The main translation cannot be deleted; make another one main first.",
            ));
        }
        axiom_db::templates::delete_translation(&ctx.db.pool, tid).await?;
        axiom_db::templates::touch(&ctx.db.pool, id, None).await?;
        history::record(
            ctx,
            HistoryEvent {
                kind: HistoryKind::Deleted,
                object: HistoryObject::TemplateTranslation,
                object_id: tid.to_string(),
                project_id: None,
                user_id: Some(caller.id()),
                snapshot: t.translation_json(tr),
            },
        )
        .await;
        let t = Self::load(ctx, id).await?;
        Self::record(ctx, caller, &t, HistoryKind::Changed).await;
        Ok(())
    }

    /// A template from a finding (`{project, finding}`): its data in the project language as
    /// the main translation; referenced images come along.
    pub async fn from_finding(
        ctx: &AppContext,
        caller: &Caller,
        input: &Map<String, Value>,
    ) -> Result<Template, ApiError> {
        Self::require_editor(caller)?;
        let pid = match id_field(input, "project")? {
            Some(Some(p)) => p,
            _ => return Err(ApiError::field("project", "This field is required.")),
        };
        let fid = match id_field(input, "finding")? {
            Some(Some(f)) => f,
            _ => return Err(ApiError::field("finding", "This field is required.")),
        };
        let p = ProjectService::get_visible(ctx, caller, pid).await?;
        let finding = crate::reporting::ReportingService::finding(ctx, caller, pid, fid).await?;
        let mut data: Map<String, Value> = finding["data"]
            .as_object()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, v)| !v.is_null())
            .collect();
        let language = input
            .get("language")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or(p.row.language.clone());
        let t = Self::insert(
            ctx,
            caller,
            Uuid::new_v4(),
            &[],
            vec![TranslationInput {
                id: None,
                language: Some(language),
                is_main: Some(true),
                status: Some("in-progress".into()),
                data: Some(data.clone()),
            }],
            "created",
            None,
        )
        .await?;
        // The template is new, so every file keeps its name.
        let (from, to) = (Owner::project(pid), Owner::template(t.id()));
        files::copy_referenced(ctx, from, to, &mut data).await?;
        let from = json!({"from_finding": {"project": pid, "finding": fid}});
        Self::audit(ctx, caller, &t, Event::TemplateCreated, from).await;
        Ok(t)
    }

    /// For uploads: the template must exist and the caller edit templates.
    pub async fn get_writable(
        ctx: &AppContext,
        caller: &Caller,
        id: Uuid,
    ) -> Result<Template, ApiError> {
        let t = Self::load(ctx, id).await?;
        Self::require_editor(caller)?;
        Ok(t)
    }
}
