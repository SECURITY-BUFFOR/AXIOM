//! Search over sealed content with keyed trigram tokens ("blind index").
//!
//! Scheme (our own design, spec S10):
//! * Text is lower-cased and split into words at every character that is not alphanumeric.
//!   Each word is padded with two spaces in front and one behind, and every run of three
//!   characters of the padded word is a trigram (`"  ab"`, `" ab"`, `"ab "` for `ab`).
//! * A token is the first 16 bytes of `HMAC-SHA3-256(K, object_type ‖ 0x00 ‖ trigram)`; `K`
//!   comes from [`crate::lookup`]. The database holds only the set of distinct tokens per
//!   object (`search_tokens`), never the text, the trigrams or how often they occur.
//! * A query word of three or more characters needs every trigram *inside* the word (no
//!   padding, so a word also matches inside longer words); shorter query words carry no
//!   trigram constraint. An object matches when it has every token of every query word.
//!   Trigram matching can give rare false positives (all trigrams present, but in different
//!   words); callers check the matches exactly ([`texts_match`], [`matching_projects`]).
//! * Projects index their name, tags, section and finding values and note titles and texts;
//!   templates the values of every translation and their tags. Changing content sets the
//!   object's `search_dirty` flag; the periodic task `search_index` ([`run_index`]) and every
//!   search ([`refresh_projects`], [`refresh_templates`]) re-index dirty objects first.

use std::collections::{BTreeSet, HashSet};

use futures_util::{StreamExt, stream};
use serde_json::Value;
use uuid::Uuid;

use crate::files::strings_of;
use crate::lookup::{Digests, Purpose, digests};
use crate::{ApiError, AppContext};

/// Length of a stored token in bytes.
pub const TOKEN_LEN: usize = 16;

/// How many projects one search opens at the same time.
const OPENED_AT_ONCE: usize = 4;

pub const PROJECT: &str = "project";
pub const TEMPLATE: &str = "template";

fn token(digests: &Digests, object_type: &str, trigram: &str) -> Vec<u8> {
    let mut msg = Vec::with_capacity(object_type.len() + 1 + trigram.len());
    msg.extend_from_slice(object_type.as_bytes());
    msg.push(0);
    msg.extend_from_slice(trigram.as_bytes());
    let mut t = digests.of(&msg);
    t.truncate(TOKEN_LEN);
    t
}

fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
}

fn windows(chars: &[char], out: &mut BTreeSet<String>) {
    for w in chars.windows(3) {
        out.insert(w.iter().collect());
    }
}

/// Trigrams of indexed text (padded words).
pub fn document_trigrams<'a>(texts: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for text in texts {
        for w in words(text) {
            let padded: Vec<char> = "  ".chars().chain(w.chars()).chain([' ']).collect();
            windows(&padded, &mut out);
        }
    }
    out
}

/// Trigrams every match of `query` must have (empty: the query cannot narrow anything down).
pub fn query_trigrams(query: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for w in words(query) {
        let chars: Vec<char> = w.chars().collect();
        windows(&chars, &mut out);
    }
    out
}

/// Tokens of the texts of one object.
fn tokens(digests: &Digests, object_type: &str, texts: &[String]) -> Vec<Vec<u8>> {
    document_trigrams(texts.iter().map(String::as_str))
        .iter()
        .map(|t| token(digests, object_type, t))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Ids of the objects of `object_type` that match `query`; `None` when the query has no word
/// of three or more characters (no narrowing possible).
pub async fn matching(
    ctx: &AppContext,
    object_type: &str,
    query: &str,
) -> Result<Option<HashSet<Uuid>>, ApiError> {
    let trigrams = query_trigrams(query);
    if trigrams.is_empty() {
        return Ok(None);
    }
    let digests = digests(ctx, Purpose::Search).await?;
    let wanted: Vec<Vec<u8>> = trigrams
        .iter()
        .map(|t| token(&digests, object_type, t))
        .collect();
    Ok(Some(
        axiom_db::search::matching(&ctx.db.pool, object_type, &wanted)
            .await?
            .into_iter()
            .collect(),
    ))
}

/// Exact check behind the token pre-filter: every word of `query` (lower-cased, split like
/// indexed text) occurs inside one of the texts. Trigram tokens alone can match objects whose
/// trigrams come from different words.
pub fn texts_match(texts: &[String], query: &str) -> bool {
    let wanted: Vec<String> = words(query).collect();
    if wanted.is_empty() {
        return true;
    }
    let haystack: Vec<String> = texts.iter().map(|t| t.to_lowercase()).collect();
    wanted
        .iter()
        .all(|w| haystack.iter().any(|t| t.contains(w.as_str())))
}

/// Projects among `candidates` whose content matches `query`: the token pre-filter, then an
/// exact check against the opened text of each remaining project. `None` when the query has
/// no word of three or more characters (the index cannot narrow anything down).
pub async fn matching_projects(
    ctx: &AppContext,
    candidates: &[Uuid],
    query: &str,
) -> Result<Option<HashSet<Uuid>>, ApiError> {
    let Some(pre) = matching(ctx, PROJECT, query).await? else {
        return Ok(None);
    };
    let open: Vec<Uuid> = candidates
        .iter()
        .copied()
        .filter(|id| pre.contains(id))
        .collect();
    let mut found = stream::iter(open)
        .map(|id| async move { (id, project_texts(ctx, id).await) })
        .buffer_unordered(OPENED_AT_ONCE);
    let mut out = HashSet::new();
    while let Some((id, texts)) = found.next().await {
        match texts {
            Ok(Some(texts)) if texts_match(&texts, query) => {
                out.insert(id);
            }
            Ok(_) => {}
            Err(e) => tracing::warn!("search: project {id} left out: {}", e.message()),
        }
    }
    Ok(Some(out))
}

// ---- indexing ----

/// Texts of a project: name, tags, section and finding values, note titles and texts.
async fn project_texts(ctx: &AppContext, id: Uuid) -> Result<Option<Vec<String>>, ApiError> {
    let row = match axiom_db::projects::find_by_id(&ctx.db.pool, id).await? {
        Some(r) => r,
        None => return Ok(None),
    };
    let mut texts = vec![ctx.cipher.dec_str(&row.name)?];
    texts.extend(row.tags.iter().cloned());
    for s in axiom_db::sections::list(&ctx.db.pool, id).await? {
        let data: Value = ctx.cipher.dec_json(&s.data)?;
        strings_of(&data, &mut texts);
    }
    for f in axiom_db::findings::list(&ctx.db.pool, id).await? {
        let data: Value = ctx.cipher.dec_json(&f.data)?;
        strings_of(&data, &mut texts);
    }
    for n in axiom_db::notes::list(&ctx.db.pool, axiom_db::notes::NotebookKey::project(id)).await? {
        texts.push(ctx.cipher.dec_str(&n.title)?);
        texts.push(ctx.cipher.dec_str(&n.body)?);
    }
    Ok(Some(texts))
}

async fn template_texts(ctx: &AppContext, id: Uuid) -> Result<Option<Vec<String>>, ApiError> {
    let row = match axiom_db::templates::get(&ctx.db.pool, id).await? {
        Some(r) => r,
        None => return Ok(None),
    };
    let mut texts: Vec<String> = row.tags.clone();
    for t in axiom_db::templates::translations(&ctx.db.pool, &[id]).await? {
        let data: Value = ctx.cipher.dec_json(&t.data)?;
        strings_of(&data, &mut texts);
    }
    Ok(Some(texts))
}

/// Re-indexes one object whose content was seen at `seen` (its `updated` time).
async fn reindex(
    ctx: &AppContext,
    object_type: &str,
    id: Uuid,
    seen: chrono::DateTime<chrono::Utc>,
) -> Result<(), ApiError> {
    let texts = match object_type {
        PROJECT => project_texts(ctx, id).await?,
        _ => template_texts(ctx, id).await?,
    };
    let Some(texts) = texts else {
        axiom_db::search::remove(&ctx.db.pool, object_type, id).await?;
        return Ok(());
    };
    let toks = tokens(&digests(ctx, Purpose::Search).await?, object_type, &texts);
    let project_id = (object_type == PROJECT).then_some(id);
    axiom_db::search::replace(&ctx.db.pool, object_type, id, project_id, &toks).await?;
    axiom_db::search::mark_clean(&ctx.db.pool, object_type, id, seen).await?;
    Ok(())
}

/// Returns how many could be indexed: one that cannot be opened does not hide the others.
async fn reindex_all(
    ctx: &AppContext,
    object_type: &str,
    dirty: &[(Uuid, chrono::DateTime<chrono::Utc>)],
) -> usize {
    let mut done = 0;
    for (id, seen) in dirty {
        match reindex(ctx, object_type, *id, *seen).await {
            Ok(()) => done += 1,
            Err(e) => tracing::warn!("search: {object_type} {id} not indexed: {}", e.message()),
        }
    }
    done
}

/// Re-indexes the dirty projects among `ids` (all dirty projects with `None`).
pub async fn refresh_projects(ctx: &AppContext, ids: Option<&[Uuid]>) -> Result<usize, ApiError> {
    let dirty = axiom_db::search::dirty_projects(&ctx.db.pool, ids).await?;
    Ok(reindex_all(ctx, PROJECT, &dirty).await)
}

/// Re-indexes every dirty template.
pub async fn refresh_templates(ctx: &AppContext) -> Result<usize, ApiError> {
    let dirty = axiom_db::search::dirty_templates(&ctx.db.pool).await?;
    Ok(reindex_all(ctx, TEMPLATE, &dirty).await)
}

/// Periodic task `search_index`.
pub async fn run_index(ctx: &AppContext) -> Result<String, ApiError> {
    let p = refresh_projects(ctx, None).await?;
    let t = refresh_templates(ctx).await?;
    Ok(format!("{p} projects and {t} templates indexed"))
}

/// Removes the index of a deleted object.
pub async fn forget(ctx: &AppContext, object_type: &str, id: Uuid) -> Result<(), ApiError> {
    axiom_db::search::remove(&ctx.db.pool, object_type, id).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigrams_of_documents_and_queries() {
        let doc = document_trigrams(["Contains zq12marker here"]);
        assert!(doc.contains("  z") && doc.contains(" zq") && doc.contains("er "));
        // Inner trigrams of a query are inside the padded document words.
        let q = query_trigrams("MARKER");
        assert!(!q.is_empty() && q.iter().all(|t| doc.contains(t)));
        assert!(query_trigrams("ab").is_empty());
        assert!(query_trigrams("sql-injection").contains("inj"));
        // Unicode letters are word characters.
        assert!(document_trigrams(["Schwäche"]).contains("äch"));
    }

    #[test]
    fn exact_check_after_the_pre_filter() {
        let texts = vec!["No such thing".to_string(), "Content here".to_string()];
        // Every trigram of "such" and "content" is present, but "zz" is not.
        assert!(!texts_match(&texts, "zz-no-such-content-zz"));
        assert!(texts_match(&texts, "SUCH content"));
        assert!(texts_match(&texts, "ontent"));
        assert!(!texts_match(&["sucontent".to_string()], "such"));
        assert!(texts_match(&texts, "  "));
    }
}
