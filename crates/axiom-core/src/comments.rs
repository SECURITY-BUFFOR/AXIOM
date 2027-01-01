//! Comments on fields of sections and findings, with answers.
//!
//! A comment sits on a field path (`findings.<id>.data.<field>…` or
//! `sections.<key>.data.<field>…`, list items as `[n]`) and optionally on a text range of that
//! field (`{from, to}` in UTF-16 code units, the editor's positions). The commented text is
//! kept as `text_original`; the live collaboration moves ranges along with text edits.
//! `@username` mentions of project members notify them (`mentioned`); new comments notify the
//! assignee of the commented section or finding, answers the people in the thread
//! (`commented`). Open comments are reported by the publish check.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use axiom_db::comments::{AnswerRow, CommentRow, NewComment};
use axiom_db::sqlx::PgConnection;
use axiom_fields::ReportSection;
use regex::Regex;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::access::Caller;
use crate::collab::{self, Change};
use crate::notifications::{self, Message};
use crate::projects::{Project, ProjectService};
use crate::users::User;
use crate::{ApiError, AppContext};

pub const STATUS_OPEN: &str = "open";
pub const STATUS_RESOLVED: &str = "resolved";
const MAX_TEXT_CHARS: usize = 20_000;

/// List filters.
#[derive(Clone, Debug, Default)]
pub struct CommentFilter {
    pub status: Option<String>,
    /// Comments on one finding (id) or section (key), or paths starting with `path`.
    pub finding: Option<String>,
    pub section: Option<String>,
    pub path: Option<String>,
}

/// What a field path points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Finding(Uuid),
    Section(String),
}

/// Splits `findings.<id>.data.<…>` / `sections.<key>.data.<…>` into the object and the field
/// path inside its data.
pub fn parse_path(path: &str) -> Option<(Target, Vec<String>)> {
    let mut parts = path.split('.');
    let kind = parts.next()?;
    let id = parts.next()?;
    if parts.next()? != "data" {
        return None;
    }
    let rest: Vec<String> = parts.map(str::to_string).collect();
    if rest.is_empty() || rest.iter().any(String::is_empty) {
        return None;
    }
    let target = match kind {
        "findings" => Target::Finding(Uuid::parse_str(id).ok()?),
        "sections" if !id.is_empty() => Target::Section(id.to_string()),
        _ => return None,
    };
    Some((target, rest))
}

/// The value at a field path inside data (`a`, `[0]`, `b`, …).
fn value_at<'a>(data: &'a Value, path: &[String]) -> Option<&'a Value> {
    let mut cur = data;
    for p in path {
        cur = match p.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
            Some(i) => cur.get(i.parse::<usize>().ok()?)?,
            None => cur.get(p.as_str())?,
        };
    }
    Some(cur)
}

/// The text between UTF-16 offsets `from` and `to` (`None` when out of range).
pub fn utf16_slice(text: &str, from: usize, to: usize) -> Option<String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    if from > to || to > units.len() {
        return None;
    }
    String::from_utf16(&units[from..to]).ok()
}

fn parse_range(v: Option<&Value>) -> Result<Option<Value>, ApiError> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(m)) => {
            let get = |k: &str| m.get(k).and_then(Value::as_u64);
            match (get("from"), get("to")) {
                (Some(from), Some(to)) if from <= to => Ok(Some(json!({"from": from, "to": to}))),
                _ => Err(ApiError::field(
                    "text_range",
                    "Expected {from, to} with 0 <= from <= to.",
                )),
            }
        }
        Some(_) => Err(ApiError::field("text_range", "Expected {from, to}.")),
    }
}

fn text_input(input: &Map<String, Value>, required: bool) -> Result<Option<String>, ApiError> {
    match input.get("text") {
        Some(Value::String(s)) if !s.trim().is_empty() => {
            if s.chars().count() > MAX_TEXT_CHARS {
                return Err(ApiError::field("text", "The text is too long."));
            }
            Ok(Some(s.clone()))
        }
        Some(Value::String(_)) => Err(ApiError::field("text", "This field may not be blank.")),
        None | Some(Value::Null) if !required => Ok(None),
        None | Some(Value::Null) => Err(ApiError::field("text", "This field is required.")),
        Some(_) => Err(ApiError::field("text", "Not a valid string.")),
    }
}

static MENTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[^\w@])@([\w][\w.+-]*)").expect("mention pattern"));

/// Usernames mentioned in a text (`@name`; a trailing full stop is not part of the name).
pub fn mentions(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in MENTION.captures_iter(text) {
        let name = c[1].trim_end_matches(['.', '-', '+']).to_string();
        if !name.is_empty() && !out.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
            out.push(name);
        }
    }
    out
}

pub struct CommentService;

impl CommentService {
    fn answer_json(
        ctx: &AppContext,
        a: &AnswerRow,
        users: &HashMap<Uuid, User>,
    ) -> Result<Value, ApiError> {
        Ok(json!({
            "id": a.id,
            "created": a.created,
            "updated": a.updated,
            "user": a.author_id.and_then(|u| users.get(&u)).map(User::short_json),
            "text": ctx.cipher.dec_str(&a.body)?,
        }))
    }

    async fn json_many(ctx: &AppContext, rows: &[CommentRow]) -> Result<Vec<Value>, ApiError> {
        let ids: Vec<Uuid> = rows.iter().map(|c| c.id).collect();
        let answers = axiom_db::comments::answers(&ctx.db.pool, &ids).await?;
        let mut user_ids: Vec<Uuid> = rows.iter().filter_map(|c| c.author_id).collect();
        user_ids.extend(answers.iter().filter_map(|a| a.author_id));
        let users = ProjectService::load_users(ctx, &user_ids).await?;
        let mut out = Vec::with_capacity(rows.len());
        for c in rows {
            let mut list = Vec::new();
            for a in answers.iter().filter(|a| a.comment_id == c.id) {
                list.push(Self::answer_json(ctx, a, &users)?);
            }
            out.push(json!({
                "id": c.id,
                "created": c.created,
                "updated": c.updated,
                "user": c.author_id.and_then(|u| users.get(&u)).map(User::short_json),
                "status": c.status,
                "text": ctx.cipher.dec_str(&c.body)?,
                "path": c.field_path,
                "text_range": c.text_range,
                "text_original": c.quoted.as_ref().map(|q| ctx.cipher.dec_str(q)).transpose()?,
                "answers": list,
            }));
        }
        Ok(out)
    }

    pub async fn json(ctx: &AppContext, row: &CommentRow) -> Result<Value, ApiError> {
        Ok(Self::json_many(ctx, std::slice::from_ref(row))
            .await?
            .remove(0))
    }

    async fn load(ctx: &AppContext, p: &Project, id: Uuid) -> Result<CommentRow, ApiError> {
        axiom_db::comments::get(&ctx.db.pool, p.id(), id)
            .await?
            .ok_or_else(ApiError::not_found)
    }

    pub async fn list(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        f: &CommentFilter,
    ) -> Result<Vec<Value>, ApiError> {
        let p = ProjectService::get_visible(ctx, caller, project_id).await?;
        let prefix = if let Some(fid) = &f.finding {
            Some(format!("findings.{fid}."))
        } else if let Some(key) = &f.section {
            Some(format!("sections.{key}."))
        } else {
            f.path.clone()
        };
        let rows =
            axiom_db::comments::list(&ctx.db.pool, p.id(), prefix.as_deref(), f.status.as_deref())
                .await?;
        Self::json_many(ctx, &rows).await
    }

    pub async fn get(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        id: Uuid,
    ) -> Result<Value, ApiError> {
        let p = ProjectService::get_visible(ctx, caller, project_id).await?;
        let c = Self::load(ctx, &p, id).await?;
        Self::json(ctx, &c).await
    }

    /// Data of the commented object, its assignee and its link in the web interface.
    async fn target(
        ctx: &AppContext,
        p: &Project,
        target: &Target,
    ) -> Result<(Value, Option<Uuid>, String), ApiError> {
        let invalid = || ApiError::field("path", "The commented field does not exist.");
        match target {
            Target::Finding(fid) => {
                let row = axiom_db::findings::get(&ctx.db.pool, p.id(), *fid)
                    .await?
                    .ok_or_else(invalid)?;
                Ok((
                    ctx.cipher.dec_json(&row.data)?,
                    row.assignee_id,
                    p.link(&format!("reporting/findings/{fid}")),
                ))
            }
            Target::Section(key) => {
                let row = axiom_db::sections::get(&ctx.db.pool, p.id(), key)
                    .await?
                    .ok_or_else(invalid)?;
                Ok((
                    ctx.cipher.dec_json(&row.data)?,
                    row.assignee_id,
                    p.link(&format!("reporting/sections/{key}")),
                ))
            }
        }
    }

    /// Notifies mentioned members (`mentioned`) and `others` (`commented`, minus those
    /// mentioned and the author).
    async fn notify(
        ctx: &AppContext,
        caller: &Caller,
        p: &Project,
        text: &str,
        others: &[Uuid],
        link: &str,
    ) -> Result<(), ApiError> {
        let members: HashSet<Uuid> = ProjectService::member_ids(ctx, p.id())
            .await?
            .into_iter()
            .collect();
        let mut mentioned: Vec<Uuid> = Vec::new();
        for name in mentions(text) {
            if let Some(u) = crate::users::UserService::by_username(ctx, &name).await?
                && members.contains(&u.id)
                && u.id != caller.id()
                && !mentioned.contains(&u.id)
            {
                mentioned.push(u.id);
            }
        }
        if !mentioned.is_empty() {
            notifications::notify(
                ctx,
                &mentioned,
                "mentioned",
                Some(p.id()),
                None,
                &Message {
                    title: format!("{} mentioned you in “{}”", caller.user.name(), p.name),
                    text: text.to_string(),
                    link_url: Some(link.to_string()),
                },
            )
            .await;
        }
        let mut rest: Vec<Uuid> = others
            .iter()
            .copied()
            .filter(|u| *u != caller.id() && !mentioned.contains(u) && members.contains(u))
            .collect();
        rest.sort();
        rest.dedup();
        if !rest.is_empty() {
            notifications::notify(
                ctx,
                &rest,
                "commented",
                Some(p.id()),
                None,
                &Message {
                    title: format!("New comment in “{}”", p.name),
                    text: text.to_string(),
                    link_url: Some(link.to_string()),
                },
            )
            .await;
        }
        Ok(())
    }

    /// New comment `{path, text, text_range?, text_original?}` on a writable project.
    pub async fn create(
        ctx: &AppContext,
        caller: &Caller,
        p: &Project,
        input: &Map<String, Value>,
    ) -> Result<Value, ApiError> {
        ProjectService::require_content_write(ctx, caller, p)?;
        let path = match input.get("path") {
            Some(Value::String(s)) => s.clone(),
            _ => return Err(ApiError::field("path", "This field is required.")),
        };
        let (target, field) =
            parse_path(&path).ok_or_else(|| ApiError::field("path", "Invalid field path."))?;
        let text = text_input(input, true)?.unwrap_or_default();
        let range = parse_range(input.get("text_range"))?;
        let (p, mut batch) = ProjectService::begin_change(ctx, p.id()).await?;
        let (data, assignee, link) = Self::target(ctx, &p, &target).await?;
        let passage = range.as_ref().and_then(|r| {
            let (from, to) = (r["from"].as_u64()?, r["to"].as_u64()?);
            let text = value_at(&data, &field)?.as_str()?;
            utf16_slice(text, from.try_into().ok()?, to.try_into().ok()?)
        });
        let quoted = match input.get("text_original") {
            Some(Value::String(s)) if range.is_some() => Some(s.clone()),
            _ => passage.clone(),
        };
        // Somebody else can have removed the passage a moment ago. The comment is still wanted.
        let range = range.filter(|_| passage.is_some());
        let id = match input.get("id") {
            Some(Value::String(s)) => {
                Uuid::parse_str(s).map_err(|_| ApiError::field("id", "Not a valid id."))?
            }
            _ => Uuid::new_v4(),
        };
        let body = ctx.cipher.enc_str(&text)?;
        let quoted = quoted.map(|q| ctx.cipher.enc_str(&q)).transpose()?;
        let row = axiom_db::comments::insert(
            &ctx.db.pool,
            &NewComment {
                id,
                project_id: p.id(),
                author_id: Some(caller.id()),
                field_path: &path,
                status: STATUS_OPEN,
                text_range: range.as_ref(),
                quoted: quoted.as_deref(),
                body: &body,
                created: None,
            },
        )
        .await
        .map_err(|e| {
            if e.is_unique_violation() {
                ApiError::field("id", "A comment with this id exists.")
            } else {
                e.into()
            }
        })?;
        let v = Self::json(ctx, &row).await?;
        batch.push(Change::create(format!("comments.{}", row.id), v.clone()));
        batch.commit(ctx).await?;
        let others: Vec<Uuid> = assignee.into_iter().collect();
        Self::notify(ctx, caller, &p, &text, &others, &link).await?;
        Ok(v)
    }

    fn require_author(caller: &Caller, author: Option<Uuid>) -> Result<(), ApiError> {
        if author == Some(caller.id()) || caller.is_project_admin() {
            Ok(())
        } else {
            Err(ApiError::permission_denied(
                "Only the author can change or delete this.",
            ))
        }
    }

    /// Changes the text of one's own comment.
    pub async fn update(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        id: Uuid,
        input: &Map<String, Value>,
    ) -> Result<Value, ApiError> {
        ProjectService::get_writable(ctx, caller, project_id).await?;
        let (p, mut batch) = ProjectService::begin_change(ctx, project_id).await?;
        let c = Self::load(ctx, &p, id).await?;
        let text = text_input(input, false)?;
        let status = match input.get("status") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if s == STATUS_OPEN || s == STATUS_RESOLVED => Some(s.clone()),
            Some(_) => return Err(ApiError::field("status", "Must be open or resolved.")),
        };
        if text.is_some() {
            Self::require_author(caller, c.author_id)?;
        }
        let body = text.map(|t| ctx.cipher.enc_str(&t)).transpose()?;
        let row = axiom_db::comments::update(
            &ctx.db.pool,
            p.id(),
            id,
            body.as_deref(),
            status.as_deref(),
        )
        .await?
        .ok_or_else(ApiError::not_found)?;
        let v = Self::json(ctx, &row).await?;
        batch.push(Change::key(format!("comments.{id}"), v.clone()));
        batch.commit(ctx).await?;
        Ok(v)
    }

    /// `{status}`: resolve (the default) or reopen.
    pub async fn resolve(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        id: Uuid,
        input: &Map<String, Value>,
    ) -> Result<Value, ApiError> {
        ProjectService::get_writable(ctx, caller, project_id).await?;
        let (p, mut batch) = ProjectService::begin_change(ctx, project_id).await?;
        Self::load(ctx, &p, id).await?;
        let status = match input.get("status") {
            None | Some(Value::Null) => STATUS_RESOLVED.to_string(),
            Some(Value::String(s)) if s == STATUS_OPEN || s == STATUS_RESOLVED => s.clone(),
            Some(_) => return Err(ApiError::field("status", "Must be open or resolved.")),
        };
        let row = axiom_db::comments::update(&ctx.db.pool, p.id(), id, None, Some(&status))
            .await?
            .ok_or_else(ApiError::not_found)?;
        let v = Self::json(ctx, &row).await?;
        batch.push(Change::key(format!("comments.{id}"), v.clone()));
        batch.commit(ctx).await?;
        Ok(v)
    }

    pub async fn delete(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        id: Uuid,
    ) -> Result<(), ApiError> {
        ProjectService::get_writable(ctx, caller, project_id).await?;
        let (p, mut batch) = ProjectService::begin_change(ctx, project_id).await?;
        let c = Self::load(ctx, &p, id).await?;
        Self::require_author(caller, c.author_id)?;
        axiom_db::comments::delete(&ctx.db.pool, p.id(), id).await?;
        batch.push(Change::delete(format!("comments.{id}")));
        batch.commit(ctx).await?;
        Ok(())
    }

    // ---- answers ----

    pub async fn answers(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        id: Uuid,
    ) -> Result<Vec<Value>, ApiError> {
        let p = ProjectService::get_visible(ctx, caller, project_id).await?;
        let c = Self::load(ctx, &p, id).await?;
        Ok(Self::json(ctx, &c).await?["answers"]
            .as_array()
            .cloned()
            .unwrap_or_default())
    }

    async fn one_answer(ctx: &AppContext, a: &AnswerRow) -> Result<Value, ApiError> {
        let users =
            ProjectService::load_users(ctx, &a.author_id.into_iter().collect::<Vec<_>>()).await?;
        Self::answer_json(ctx, a, &users)
    }

    pub async fn answer(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        id: Uuid,
        answer_id: Uuid,
    ) -> Result<Value, ApiError> {
        let p = ProjectService::get_visible(ctx, caller, project_id).await?;
        Self::load(ctx, &p, id).await?;
        let a = axiom_db::comments::get_answer(&ctx.db.pool, id, answer_id)
            .await?
            .ok_or_else(ApiError::not_found)?;
        Self::one_answer(ctx, &a).await
    }

    pub async fn create_answer(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        id: Uuid,
        input: &Map<String, Value>,
    ) -> Result<Value, ApiError> {
        ProjectService::get_writable(ctx, caller, project_id).await?;
        let (p, batch) = ProjectService::begin_change(ctx, project_id).await?;
        let c = Self::load(ctx, &p, id).await?;
        let text = text_input(input, true)?.unwrap_or_default();
        let body = ctx.cipher.enc_str(&text)?;
        let a = axiom_db::comments::insert_answer(
            &ctx.db.pool,
            Uuid::new_v4(),
            id,
            Some(caller.id()),
            &body,
            None,
        )
        .await?;
        axiom_db::comments::touch(&ctx.db.pool, id).await?;
        Self::publish_comment(ctx, batch, id).await?;
        // Everyone in the thread hears about the answer.
        let mut others: Vec<Uuid> = c.author_id.into_iter().collect();
        others.extend(
            axiom_db::comments::answers(&ctx.db.pool, &[id])
                .await?
                .iter()
                .filter_map(|x| x.author_id),
        );
        let link = match parse_path(&c.field_path) {
            Some((t, _)) => Self::target(ctx, &p, &t)
                .await
                .map(|x| x.2)
                .unwrap_or_else(|_| p.link("reporting")),
            None => p.link("reporting"),
        };
        Self::notify(ctx, caller, &p, &text, &others, &link).await?;
        Self::one_answer(ctx, &a).await
    }

    pub async fn update_answer(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        id: Uuid,
        answer_id: Uuid,
        input: &Map<String, Value>,
    ) -> Result<Value, ApiError> {
        ProjectService::get_writable(ctx, caller, project_id).await?;
        let (p, batch) = ProjectService::begin_change(ctx, project_id).await?;
        Self::load(ctx, &p, id).await?;
        let a = axiom_db::comments::get_answer(&ctx.db.pool, id, answer_id)
            .await?
            .ok_or_else(ApiError::not_found)?;
        Self::require_author(caller, a.author_id)?;
        let Some(text) = text_input(input, false)? else {
            return Self::one_answer(ctx, &a).await;
        };
        let body = ctx.cipher.enc_str(&text)?;
        let a = axiom_db::comments::update_answer(&ctx.db.pool, id, answer_id, &body)
            .await?
            .ok_or_else(ApiError::not_found)?;
        Self::publish_comment(ctx, batch, id).await?;
        Self::one_answer(ctx, &a).await
    }

    pub async fn delete_answer(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        id: Uuid,
        answer_id: Uuid,
    ) -> Result<(), ApiError> {
        ProjectService::get_writable(ctx, caller, project_id).await?;
        let (p, batch) = ProjectService::begin_change(ctx, project_id).await?;
        Self::load(ctx, &p, id).await?;
        let a = axiom_db::comments::get_answer(&ctx.db.pool, id, answer_id)
            .await?
            .ok_or_else(ApiError::not_found)?;
        Self::require_author(caller, a.author_id)?;
        axiom_db::comments::delete_answer(&ctx.db.pool, id, answer_id).await?;
        Self::publish_comment(ctx, batch, id).await?;
        Ok(())
    }

    /// Ends a change of answers: live clients get the whole comment again.
    async fn publish_comment(
        ctx: &AppContext,
        mut batch: collab::Batch,
        id: Uuid,
    ) -> Result<(), ApiError> {
        if batch.recording()
            && let Some(row) = axiom_db::comments::get(&ctx.db.pool, batch.related(), id).await?
        {
            let v = Self::json(ctx, &row).await?;
            batch.push(Change::key(format!("comments.{id}"), v));
        }
        batch.commit(ctx).await?;
        Ok(())
    }
}

/// Open comments of a project as `(field path, text)` (publish check).
pub async fn open_comments(
    ctx: &AppContext,
    project_id: Uuid,
) -> Result<Vec<(String, String)>, ApiError> {
    axiom_db::comments::list(&ctx.db.pool, project_id, None, Some(STATUS_OPEN))
        .await?
        .into_iter()
        .map(|c| Ok((c.field_path, ctx.cipher.dec_str(&c.body)?)))
        .collect()
}

/// Comments follow their field into another section. Those on a field that is gone stay: it may
/// come back.
pub async fn follow_sections(
    tx: &mut PgConnection,
    project_id: Uuid,
    sections: &[ReportSection],
) -> Result<(), ApiError> {
    for c in axiom_db::comments::list(&mut *tx, project_id, None, None).await? {
        let Some((Target::Section(key), rest)) = parse_path(&c.field_path) else {
            continue;
        };
        let holds = |s: &&ReportSection| s.fields.iter().any(|f| f.id == rest[0]);
        let now = sections.iter().find(holds).map(|s| &s.id);
        if let Some(now) = now.filter(|now| **now != key) {
            let path = format!("sections.{now}.data.{}", rest.join("."));
            axiom_db::comments::set_path(&mut *tx, c.id, &path).await?;
        }
    }
    Ok(())
}

/// Removes the comments on a finding that is being deleted.
pub async fn delete_for_finding(
    ctx: &AppContext,
    project_id: Uuid,
    id: Uuid,
) -> Result<(), ApiError> {
    let prefix = format!("findings.{id}.");
    axiom_db::comments::delete_with_prefix(&ctx.db.pool, project_id, &prefix).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        let id = Uuid::new_v4();
        let (t, rest) = parse_path(&format!("findings.{id}.data.description")).unwrap();
        assert_eq!(t, Target::Finding(id));
        assert_eq!(rest, vec!["description"]);
        let (t, rest) = parse_path("sections.scope.data.hosts.[1].name").unwrap();
        assert_eq!(t, Target::Section("scope".into()));
        assert_eq!(
            value_at(&json!({"hosts": [{}, {"name": "x"}]}), &rest),
            Some(&json!("x"))
        );
        assert!(parse_path("findings.nope.data.x").is_none());
        assert!(parse_path(&format!("findings.{id}.title")).is_none());
        assert!(parse_path(&format!("findings.{id}.data")).is_none());
    }

    #[test]
    fn utf16_ranges() {
        assert_eq!(utf16_slice("hello", 1, 5).as_deref(), Some("ello"));
        assert_eq!(utf16_slice("a😀b", 1, 3).as_deref(), Some("😀"));
        assert_eq!(utf16_slice("abc", 2, 9), None);
    }

    #[test]
    fn mention_names() {
        assert_eq!(
            mentions("@lena.fischer can you check? cc @bob. and mail@example.com"),
            vec!["lena.fischer".to_string(), "bob".to_string()]
        );
    }
}
