//! Notebooks: the notes of a project (shared by its members) and the personal notes of a user.
//!
//! Notes form a tree: `parent` (another note of the same notebook or none) and `order` (1-based
//! position among the siblings). Inserting at an order shifts the later siblings; moves are
//! checked for cycles. A note is a text note (markdown `text`) or a drawing (`excalidraw`,
//! drawing elements kept in the sealed `drawing` column). Project notes have an assignee
//! (a member; assigning notifies them); personal notes do not.
//!
//! Every write goes through [`NoteService`], for signed-in users and for public share links
//! alike ([`Actor`]); share links are limited to a subtree ([`Subtree`]) whose root keeps its
//! title and place.

use std::collections::{HashMap, HashSet};

use axiom_db::notes::{NoteRow, NoteWrite, NotebookKey};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::access::Caller;
use crate::collab::{self, Change};
use crate::designs::Design;
use crate::domain::id_field;
use crate::files::{self, FileKind, Owner};
use crate::history::{self, HistoryEvent, HistoryKind, HistoryObject};
use crate::notifications::{self, Message};
use crate::projects::{Project, ProjectService};
use crate::users::User;
use crate::{ApiError, AppContext, events};

pub const KIND_TEXT: &str = "text";
pub const KIND_DRAWING: &str = "excalidraw";
const MAX_TITLE_CHARS: usize = 255;
const MAX_EMOJI_CHARS: usize = 32;

/// Which notebook.
#[derive(Clone, Debug)]
pub enum Notebook {
    Project(Box<Project>),
    User(Uuid),
}

impl Notebook {
    pub fn key(&self) -> NotebookKey {
        match self {
            Notebook::Project(p) => NotebookKey::project(p.id()),
            Notebook::User(u) => NotebookKey::user(*u),
        }
    }

    /// Owner of the notebook's images and files.
    pub fn files_owner(&self) -> Owner {
        match self {
            Notebook::Project(p) => Owner::project(p.id()),
            Notebook::User(u) => Owner::user_notes(*u),
        }
    }

    pub fn project(&self) -> Option<&Project> {
        match self {
            Notebook::Project(p) => Some(p),
            Notebook::User(_) => None,
        }
    }

    pub fn project_id(&self) -> Option<Uuid> {
        self.project().map(Project::id)
    }

    /// The collaboration stream of the notebook: the project, or the user.
    pub fn stream(&self) -> Uuid {
        match self {
            Notebook::Project(p) => p.id(),
            Notebook::User(u) => *u,
        }
    }

    fn history_object(&self) -> HistoryObject {
        match self {
            Notebook::Project(_) => HistoryObject::ProjectNote,
            Notebook::User(_) => HistoryObject::UserNote,
        }
    }

    /// Link to a note in the web interface.
    pub fn note_link(&self, id: Uuid) -> String {
        match self {
            Notebook::Project(p) => p.link(&format!("notes/{id}")),
            Notebook::User(_) => format!("/notes/personal/{id}"),
        }
    }
}

/// Who changes the notes.
#[derive(Clone, Copy, Debug)]
pub enum Actor<'a> {
    User(&'a Caller),
    /// Someone using a public share link (anonymous).
    Share(Uuid),
}

impl Actor<'_> {
    pub fn user_id(&self) -> Option<Uuid> {
        match self {
            Actor::User(c) => Some(c.id()),
            Actor::Share(_) => None,
        }
    }
}

/// The part of a notebook a share link reaches: its root note and every note below it.
#[derive(Clone, Debug)]
pub struct Subtree {
    pub root: Uuid,
    pub ids: HashSet<Uuid>,
}

/// A note with title and text opened (the drawing stays sealed until needed).
#[derive(Clone, Debug)]
pub struct Note {
    pub row: NoteRow,
    pub title: String,
    pub text: String,
}

impl Note {
    pub fn id(&self) -> Uuid {
        self.row.id
    }

    pub fn is_drawing(&self) -> bool {
        self.row.kind == KIND_DRAWING
    }

    /// The drawing (`{"elements": [...], ...}`); `None` for text notes.
    pub fn drawing(&self, ctx: &AppContext) -> Result<Option<Value>, ApiError> {
        match &self.row.drawing {
            Some(b) => Ok(Some(ctx.cipher.dec_json(b)?)),
            None if self.is_drawing() => Ok(Some(json!({"elements": []}))),
            None => Ok(None),
        }
    }
}

fn open(ctx: &AppContext, row: NoteRow) -> Result<Note, ApiError> {
    let title = ctx.cipher.dec_str(&row.title)?;
    let text = ctx.cipher.dec_str(&row.body)?;
    Ok(Note { row, title, text })
}

/// What the JSON of a list of notes needs besides the notes.
#[derive(Default)]
pub struct JsonContext {
    pub users: HashMap<Uuid, User>,
    pub shared: HashSet<Uuid>,
    pub pending: HashSet<Uuid>,
    /// Project notebooks show the assignee and share state; public views neither.
    pub project: bool,
    pub public_root: Option<Uuid>,
}

impl JsonContext {
    pub fn json(&self, n: &Note) -> Value {
        let mut v = json!({
            "id": n.row.id,
            "created": n.row.created,
            "updated": n.row.updated,
            "type": n.row.kind,
            "title": n.title,
            "text": n.text,
            "checked": n.row.checked,
            "icon_emoji": n.row.icon_emoji,
            "order": n.row.position,
            "parent": if self.public_root == Some(n.row.id) { None } else { n.row.parent_id },
        });
        let m = v.as_object_mut().expect("object");
        if self.public_root.is_none() {
            m.insert("is_shared".into(), json!(self.shared.contains(&n.row.id)));
            m.insert(
                "has_pending_share_files".into(),
                json!(self.pending.contains(&n.row.id)),
            );
            if self.project {
                m.insert(
                    "assignee".into(),
                    n.row
                        .assignee_id
                        .and_then(|u| self.users.get(&u))
                        .map(User::short_json)
                        .unwrap_or(Value::Null),
                );
            }
        }
        v
    }
}

/// Notes in tree order (depth first, siblings by position).
pub fn tree_order(notes: Vec<Note>) -> Vec<Note> {
    let ids: HashSet<Uuid> = notes.iter().map(Note::id).collect();
    let mut children: HashMap<Option<Uuid>, Vec<Note>> = HashMap::new();
    for n in notes {
        // Orphans (parent outside the list) are shown at the top level.
        let parent = n.row.parent_id.filter(|p| ids.contains(p));
        children.entry(parent).or_default().push(n);
    }
    for list in children.values_mut() {
        list.sort_by(|a, b| {
            (a.row.position, a.row.created, a.row.id).cmp(&(
                b.row.position,
                b.row.created,
                b.row.id,
            ))
        });
    }
    let mut out = Vec::with_capacity(ids.len());
    let mut stack: Vec<Note> = children.remove(&None).unwrap_or_default();
    stack.reverse();
    while let Some(n) = stack.pop() {
        if let Some(mut kids) = children.remove(&Some(n.id())) {
            kids.reverse();
            stack.extend(kids);
        }
        out.push(n);
    }
    // Anything left over is part of a cycle (cannot happen through the API): append it.
    for (_, rest) in children {
        out.extend(rest);
    }
    out
}

/// The ids of `root` and every note below it.
pub fn subtree_ids(rows: &[(Uuid, Option<Uuid>)], root: Uuid) -> HashSet<Uuid> {
    let mut out = HashSet::from([root]);
    loop {
        let before = out.len();
        for (id, parent) in rows {
            if parent.is_some_and(|p| out.contains(&p)) {
                out.insert(*id);
            }
        }
        if out.len() == before {
            return out;
        }
    }
}

/// Merges drawing elements: an incoming element replaces the stored one with the same id when
/// its `version` is higher, or equal with a higher `versionNonce`; new ids are added. Returns
/// the elements that were taken over.
pub fn merge_drawing_elements(stored: &mut Vec<Value>, incoming: &[Value]) -> Vec<Value> {
    let num = |v: &Value, k: &str| v.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    let mut accepted = Vec::new();
    for el in incoming {
        let Some(id) = el.get("id").and_then(Value::as_str) else {
            continue;
        };
        match stored
            .iter_mut()
            .find(|s| s.get("id").and_then(Value::as_str) == Some(id))
        {
            Some(existing) => {
                let (v_new, v_old) = (num(el, "version"), num(existing, "version"));
                let newer = v_new > v_old
                    || (v_new == v_old && num(el, "versionNonce") > num(existing, "versionNonce"));
                if newer {
                    *existing = el.clone();
                    accepted.push(el.clone());
                }
            }
            None => {
                stored.push(el.clone());
                accepted.push(el.clone());
            }
        }
    }
    accepted
}

/// New order of a sibling list: `moving` (sorted by requested order) are put at their 1-based
/// positions among `staying` (kept in their order). Returns ids with positions 1..n.
fn arrange(staying: Vec<Uuid>, mut moving: Vec<(Uuid, i64)>) -> Vec<(Uuid, i32)> {
    moving.sort_by_key(|(_, o)| *o);
    let mut list = staying;
    for (id, order) in moving {
        let idx = (order.max(1) - 1).min(list.len() as i64) as usize;
        list.insert(idx, id);
    }
    list.into_iter()
        .enumerate()
        .map(|(i, id)| (id, i as i32 + 1))
        .collect()
}

/// Input values of a note.
struct NoteInput {
    title: Option<String>,
    text: Option<String>,
    checked: Option<Option<bool>>,
    icon_emoji: Option<Option<String>>,
    parent: Option<Option<Uuid>>,
    order: Option<i64>,
    assignee: Option<Option<Uuid>>,
    drawing: Option<Value>,
}

fn parse_input(input: &Map<String, Value>) -> Result<NoteInput, ApiError> {
    let text_of = |key: &str| -> Result<Option<String>, ApiError> {
        match input.get(key) {
            None => Ok(None),
            Some(Value::Null) => Ok(Some(String::new())),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(ApiError::field(key, "Not a valid string.")),
        }
    };
    let title = text_of("title")?;
    if title
        .as_ref()
        .is_some_and(|t| t.chars().count() > MAX_TITLE_CHARS)
    {
        return Err(ApiError::field(
            "title",
            format!("At most {MAX_TITLE_CHARS} characters."),
        ));
    }
    let checked = match input.get("checked") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::Bool(b)) => Some(Some(*b)),
        Some(_) => return Err(ApiError::field("checked", "Must be a valid boolean.")),
    };
    let icon_emoji = match input.get("icon_emoji") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) if s.is_empty() => Some(None),
        Some(Value::String(s)) if s.chars().count() <= MAX_EMOJI_CHARS => Some(Some(s.clone())),
        Some(_) => return Err(ApiError::field("icon_emoji", "Not a valid emoji.")),
    };
    let order = match input.get("order") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_f64() {
            Some(f) if f.is_finite() => Some(f as i64),
            _ => return Err(ApiError::field("order", "A valid integer is required.")),
        },
    };
    let drawing = match input.get("excalidraw_data") {
        None | Some(Value::Null) => None,
        Some(Value::Object(m)) => {
            if m.get("elements").is_some_and(|e| !e.is_array()) {
                return Err(ApiError::field(
                    "excalidraw_data",
                    "elements must be a list.",
                ));
            }
            Some(Value::Object(m.clone()))
        }
        Some(_) => return Err(ApiError::field("excalidraw_data", "Expected an object.")),
    };
    Ok(NoteInput {
        title,
        text: text_of("text")?,
        checked,
        icon_emoji,
        parent: id_field(input, "parent")?,
        order,
        assignee: id_field(input, "assignee")?,
        drawing,
    })
}

fn invalid_parent() -> ApiError {
    ApiError::field("parent", "Invalid note: not in this notebook.")
}

pub struct NoteService;

impl NoteService {
    // ---- notebooks and access ----

    /// The notes of a project the caller can see (`write`: and change).
    pub async fn project_notebook(
        ctx: &AppContext,
        caller: &Caller,
        project_id: Uuid,
        write: bool,
    ) -> Result<Notebook, ApiError> {
        let p = if write {
            ProjectService::get_writable(ctx, caller, project_id).await?
        } else {
            ProjectService::get_visible(ctx, caller, project_id).await?
        };
        Ok(Notebook::Project(Box::new(p)))
    }

    /// Personal notes: only their owner reaches them.
    pub fn user_notebook(caller: &Caller, user: &User) -> Result<Notebook, ApiError> {
        if caller.id() != user.id {
            return Err(ApiError::not_found());
        }
        Ok(Notebook::User(user.id))
    }

    /// The notebook a note belongs to (for share links).
    pub async fn notebook_of(ctx: &AppContext, row: &NoteRow) -> Result<Notebook, ApiError> {
        match (row.project_id, row.owner_id) {
            (Some(pid), _) => Ok(Notebook::Project(Box::new(
                ProjectService::load(ctx, pid).await?,
            ))),
            (None, Some(uid)) => Ok(Notebook::User(uid)),
            _ => Err(ApiError::not_found()),
        }
    }

    // ---- reading ----

    pub async fn load_all(ctx: &AppContext, nb: &Notebook) -> Result<Vec<Note>, ApiError> {
        axiom_db::notes::list(&ctx.db.pool, nb.key())
            .await?
            .into_iter()
            .map(|r| open(ctx, r))
            .collect()
    }

    pub async fn load(ctx: &AppContext, nb: &Notebook, id: Uuid) -> Result<Note, ApiError> {
        let row = axiom_db::notes::get(&ctx.db.pool, nb.key(), id)
            .await?
            .ok_or_else(ApiError::not_found)?;
        open(ctx, row)
    }

    /// Users, share states and flags needed to show notes of `nb`.
    pub async fn json_context(
        ctx: &AppContext,
        nb: &Notebook,
        notes: &[Note],
    ) -> Result<JsonContext, ApiError> {
        let mut jc = JsonContext {
            project: nb.project().is_some(),
            ..Default::default()
        };
        if jc.project {
            let ids: Vec<Uuid> = notes.iter().filter_map(|n| n.row.assignee_id).collect();
            jc.users = ProjectService::load_users(ctx, &ids).await?;
        }
        let key = nb.key();
        let shares =
            axiom_db::shares::active_in_notebook(&ctx.db.pool, key.project_id, key.owner_id)
                .await?;
        if !shares.is_empty() {
            let ids: Vec<Uuid> = shares.iter().map(|s| s.id).collect();
            let pending: HashSet<Uuid> = axiom_db::shares::files(&ctx.db.pool, &ids)
                .await?
                .into_iter()
                .filter(|f| f.status == "pending")
                .map(|f| f.share_id)
                .collect();
            for s in shares {
                jc.shared.insert(s.note_id);
                if pending.contains(&s.id) {
                    jc.pending.insert(s.note_id);
                }
            }
        }
        Ok(jc)
    }

    pub async fn list_json(ctx: &AppContext, nb: &Notebook) -> Result<Vec<Value>, ApiError> {
        let notes = tree_order(Self::load_all(ctx, nb).await?);
        let jc = Self::json_context(ctx, nb, &notes).await?;
        Ok(notes.iter().map(|n| jc.json(n)).collect())
    }

    pub async fn note_json(ctx: &AppContext, nb: &Notebook, n: &Note) -> Result<Value, ApiError> {
        let jc = Self::json_context(ctx, nb, std::slice::from_ref(n)).await?;
        Ok(jc.json(n))
    }

    pub async fn get_json(ctx: &AppContext, nb: &Notebook, id: Uuid) -> Result<Value, ApiError> {
        let n = Self::load(ctx, nb, id).await?;
        Self::note_json(ctx, nb, &n).await
    }

    /// The drawing of a drawing note (404 for text notes).
    pub async fn drawing(ctx: &AppContext, nb: &Notebook, id: Uuid) -> Result<Value, ApiError> {
        Self::load(ctx, nb, id)
            .await?
            .drawing(ctx)?
            .ok_or_else(ApiError::not_found)
    }

    /// The note as stored in history and exports (with drawing and assignee).
    pub async fn export_json(
        ctx: &AppContext,
        nb: &Notebook,
        n: &Note,
        users: &HashMap<Uuid, User>,
    ) -> Result<Value, ApiError> {
        let _ = nb;
        Ok(json!({
            "id": n.row.id,
            "created": n.row.created,
            "updated": n.row.updated,
            "type": n.row.kind,
            "title": n.title,
            "text": n.text,
            "checked": n.row.checked,
            "icon_emoji": n.row.icon_emoji,
            "order": n.row.position,
            "parent": n.row.parent_id,
            "excalidraw_data": n.drawing(ctx)?,
            "assignee": n.row.assignee_id.and_then(|u| users.get(&u)).map(User::short_json),
        }))
    }

    // ---- bookkeeping after writes ----

    async fn after_write(
        ctx: &AppContext,
        nb: &Notebook,
        actor: &Actor<'_>,
        n: &Note,
        kind: HistoryKind,
    ) -> Result<(), ApiError> {
        if let Some(p) = nb.project() {
            axiom_db::projects::touch(&ctx.db.pool, p.id()).await?;
        }
        let users = match n.row.assignee_id {
            Some(a) => ProjectService::load_users(ctx, &[a]).await?,
            None => HashMap::new(),
        };
        let snapshot = Self::export_json(ctx, nb, n, &users).await?;
        history::record(
            ctx,
            HistoryEvent {
                kind,
                object: nb.history_object(),
                object_id: n.id().to_string(),
                project_id: nb.project_id(),
                user_id: actor.user_id(),
                snapshot,
            },
        )
        .await;
        if let Some(p) = nb.project() {
            let name = match kind {
                HistoryKind::Created => "note.created",
                HistoryKind::Changed => "note.updated",
                HistoryKind::Deleted => "note.deleted",
            };
            events::emit(
                ctx,
                name,
                Some(p.id()),
                Some(n.id().to_string()),
                actor.user_id(),
                json!({}),
            );
        }
        Ok(())
    }

    /// Live clients re-sort their trees: `[{id, parent, order}]` of every note.
    async fn tree_change(ctx: &AppContext, nb: &Notebook) -> Result<Change, ApiError> {
        let rows = axiom_db::notes::list(&ctx.db.pool, nb.key()).await?;
        Ok(Change::sort(
            "notes",
            rows.iter()
                .map(|r| json!({"id": r.id, "parent": r.parent_id, "order": r.position}))
                .collect(),
        ))
    }

    async fn notify_assigned(
        ctx: &AppContext,
        nb: &Notebook,
        actor: &Actor<'_>,
        n: &Note,
    ) -> Result<(), ApiError> {
        let (Some(p), Actor::User(caller), Some(uid)) = (nb.project(), actor, n.row.assignee_id)
        else {
            return Ok(());
        };
        if uid == caller.id() {
            return Ok(());
        }
        let what = if n.title.trim().is_empty() {
            "a note".to_string()
        } else {
            format!("note \"{}\"", n.title)
        };
        notifications::notify(
            ctx,
            &[uid],
            "assigned",
            Some(p.id()),
            None,
            &Message {
                title: format!("Assigned to you: {what}"),
                text: format!(
                    "{} assigned {what} in {} to you.",
                    caller.user.name(),
                    p.name
                ),
                link_url: Some(nb.note_link(n.id())),
            },
        )
        .await
    }

    /// Checks an assignee: project notebooks only, members only.
    async fn check_assignee(
        ctx: &AppContext,
        nb: &Notebook,
        assignee: Option<Uuid>,
    ) -> Result<Option<Uuid>, ApiError> {
        let Some(p) = nb.project() else {
            return Ok(None);
        };
        if let Some(uid) = assignee
            && !ProjectService::member_ids(ctx, p.id())
                .await?
                .contains(&uid)
        {
            return Err(ApiError::field(
                "assignee",
                "Only project members can be assigned.",
            ));
        }
        Ok(assignee)
    }

    fn seal_drawing(ctx: &AppContext, d: &Option<Value>) -> Result<Option<Vec<u8>>, ApiError> {
        d.as_ref()
            .map(|v| ctx.cipher.enc_json(v))
            .transpose()
            .map_err(Into::into)
    }

    // ---- writing ----

    /// Creates a note. `scope` limits the tree to a shared subtree (a missing parent means the
    /// subtree's root).
    pub async fn create(
        ctx: &AppContext,
        nb: &Notebook,
        actor: &Actor<'_>,
        input: &Map<String, Value>,
        scope: Option<&Subtree>,
    ) -> Result<Note, ApiError> {
        let inp = parse_input(input)?;
        let kind = match input.get("type") {
            None | Some(Value::Null) => KIND_TEXT,
            Some(Value::String(s)) if s == KIND_TEXT => KIND_TEXT,
            Some(Value::String(s)) if s == KIND_DRAWING => KIND_DRAWING,
            Some(_) => return Err(ApiError::field("type", "Must be text or excalidraw.")),
        };
        let id = match input.get("id") {
            Some(Value::String(s)) => {
                Uuid::parse_str(s).map_err(|_| ApiError::field("id", "Not a valid id."))?
            }
            _ => Uuid::new_v4(),
        };
        let mut batch = collab::begin(ctx, nb.stream()).await?;
        let rows = axiom_db::notes::list(&ctx.db.pool, nb.key()).await?;
        let mut parent = inp.parent.flatten();
        if let Some(s) = scope {
            parent = Some(parent.unwrap_or(s.root));
            if !parent.is_some_and(|p| s.ids.contains(&p)) {
                return Err(invalid_parent());
            }
        }
        if let Some(p) = parent
            && !rows.iter().any(|r| r.id == p)
        {
            return Err(invalid_parent());
        }
        let assignee = match (actor, inp.assignee) {
            (Actor::User(_), Some(a)) => Self::check_assignee(ctx, nb, a).await?,
            _ => None,
        };
        let drawing = (kind == KIND_DRAWING).then(|| {
            let mut d = inp.drawing.clone().unwrap_or_else(|| json!({}));
            if d.get("elements").is_none() {
                d["elements"] = json!([]);
            }
            d
        });
        let siblings: Vec<Uuid> = rows
            .iter()
            .filter(|r| r.parent_id == parent)
            .map(|r| r.id)
            .collect();
        let order = inp.order.unwrap_or(siblings.len() as i64 + 1);
        let arranged = arrange(siblings, vec![(id, order)]);
        let position = arranged
            .iter()
            .find(|(i, _)| *i == id)
            .map(|(_, p)| *p)
            .unwrap_or(1);
        let title = ctx.cipher.enc_str(inp.title.as_deref().unwrap_or(""))?;
        let text = inp.text.clone().unwrap_or_default();
        let body = ctx.cipher.enc_str(&text)?;
        let sealed_drawing = Self::seal_drawing(ctx, &drawing)?;
        let mut tx = ctx.db.pool.begin().await.map_err(axiom_db::DbError::from)?;
        let row = axiom_db::notes::insert(
            &mut *tx,
            nb.key(),
            id,
            &NoteWrite {
                parent_id: parent,
                position,
                kind,
                checked: inp.checked.flatten(),
                icon_emoji: inp.icon_emoji.clone().flatten().as_deref(),
                assignee_id: assignee,
                title: &title,
                body: &body,
                drawing: sealed_drawing.as_deref(),
            },
        )
        .await
        .map_err(|e| {
            if e.is_unique_violation() {
                ApiError::field("id", "A note with this id exists.")
            } else {
                e.into()
            }
        })?;
        let moves: Vec<(Uuid, Option<Uuid>, i32)> = arranged
            .into_iter()
            .filter(|(i, _)| *i != id)
            .map(|(i, pos)| (i, parent, pos))
            .collect();
        axiom_db::notes::set_tree(&mut *tx, nb.key(), &moves).await?;
        tx.commit().await.map_err(axiom_db::DbError::from)?;
        let note = open(ctx, row)?;
        if batch.recording() {
            batch.push(Change::create(
                format!("notes.{id}"),
                Self::note_json(ctx, nb, &note).await?,
            ));
            batch.push(Self::tree_change(ctx, nb).await?);
        }
        batch.commit(ctx).await?;
        Self::after_write(ctx, nb, actor, &note, HistoryKind::Created).await?;
        Self::notify_assigned(ctx, nb, actor, &note).await?;
        crate::shares::after_note_change(ctx, nb, &note).await?;
        Ok(note)
    }

    /// Changes a note (`PATCH`/`PUT`). Moving it (`parent`/`order`) follows the rules of
    /// [`Self::sort`]. Drawing elements are merged ([`merge_drawing_elements`]).
    pub async fn update(
        ctx: &AppContext,
        nb: &Notebook,
        actor: &Actor<'_>,
        id: Uuid,
        input: &Map<String, Value>,
        scope: Option<&Subtree>,
    ) -> Result<Note, ApiError> {
        let mut batch = collab::begin(ctx, nb.stream()).await?;
        let old = Self::load(ctx, nb, id).await?;
        if scope.is_some_and(|s| !s.ids.contains(&id)) {
            return Err(ApiError::not_found());
        }
        let old_json = match batch.recording() {
            true => Some(Self::note_json(ctx, nb, &old).await?),
            false => None,
        };
        let inp = parse_input(input)?;
        if let Some(t) = input.get("type").and_then(Value::as_str)
            && t != old.row.kind
        {
            return Err(ApiError::field("type", "The type of a note cannot change."));
        }
        let is_shared_root = scope.is_some_and(|s| s.root == id);
        if is_shared_root {
            if inp.title.as_ref().is_some_and(|t| *t != old.title) {
                return Err(ApiError::field(
                    "title",
                    "The title of the shared note cannot be changed.",
                ));
            }
            if inp.parent.is_some_and(|p| p.is_some())
                || inp.order.is_some_and(|o| o != old.row.position as i64)
            {
                return Err(ApiError::field(
                    "parent",
                    "The shared note cannot be moved.",
                ));
            }
        }
        let mut assignee = old.row.assignee_id;
        if let (Actor::User(_), Some(a)) = (actor, inp.assignee) {
            assignee = Self::check_assignee(ctx, nb, a).await?;
        }
        let title = inp.title.clone().unwrap_or_else(|| old.title.clone());
        let text = if old.is_drawing() {
            old.text.clone()
        } else {
            inp.text.clone().unwrap_or_else(|| old.text.clone())
        };
        let mut drawing = old.drawing(ctx)?;
        let mut drawn: Vec<Value> = Vec::new();
        if let (Some(d), Some(new)) = (drawing.as_mut(), inp.drawing.as_ref()) {
            let mut elements: Vec<Value> = d
                .get("elements")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if let Some(incoming) = new.get("elements").and_then(Value::as_array) {
                drawn = merge_drawing_elements(&mut elements, incoming);
            }
            if let (Some(dm), Some(nm)) = (d.as_object_mut(), new.as_object()) {
                for (k, v) in nm {
                    if k != "elements" {
                        dm.insert(k.clone(), v.clone());
                    }
                }
                dm.insert("elements".into(), Value::Array(elements));
            }
        }
        let checked = inp.checked.unwrap_or(old.row.checked);
        let icon = inp.icon_emoji.clone().unwrap_or(old.row.icon_emoji.clone());
        let sealed_title = ctx.cipher.enc_str(&title)?;
        let sealed_body = ctx.cipher.enc_str(&text)?;
        let sealed_drawing = Self::seal_drawing(ctx, &drawing)?;
        let row = axiom_db::notes::update(
            &ctx.db.pool,
            nb.key(),
            id,
            &NoteWrite {
                parent_id: old.row.parent_id,
                position: old.row.position,
                kind: &old.row.kind,
                checked,
                icon_emoji: icon.as_deref(),
                assignee_id: assignee,
                title: &sealed_title,
                body: &sealed_body,
                drawing: sealed_drawing.as_deref(),
            },
        )
        .await?
        .ok_or_else(ApiError::not_found)?;
        let mut note = open(ctx, row)?;
        if !is_shared_root && (inp.parent.is_some() || inp.order.is_some()) {
            let parent = inp.parent.unwrap_or(old.row.parent_id);
            let order = inp.order.unwrap_or(old.row.position as i64);
            if let Some(s) = scope
                && !parent.is_some_and(|p| s.ids.contains(&p))
            {
                return Err(invalid_parent());
            }
            Self::apply_moves(ctx, nb, &[(id, parent, order)]).await?;
            note = Self::load(ctx, nb, id).await?;
            if batch.recording() {
                batch.push(Self::tree_change(ctx, nb).await?);
            }
        }
        if let Some(old_json) = &old_json {
            let new_json = Self::note_json(ctx, nb, &note).await?;
            batch.diff_fields(
                &format!("notes.{id}"),
                old_json,
                &new_json,
                &["checked", "icon_emoji", "assignee"],
                &["title", "text"],
                None,
            );
        }
        let recording = batch.recording();
        batch.commit(ctx).await?;
        if recording && !drawn.is_empty() {
            collab::publish_drawing(ctx, id, None, drawn).await;
        }
        Self::after_write(ctx, nb, actor, &note, HistoryKind::Changed).await?;
        if note.row.assignee_id != old.row.assignee_id {
            Self::notify_assigned(ctx, nb, actor, &note).await?;
        }
        if note.text != old.text {
            crate::shares::after_note_change(ctx, nb, &note).await?;
        }
        Ok(note)
    }

    /// Deletes a note with everything below it.
    pub async fn delete(
        ctx: &AppContext,
        nb: &Notebook,
        actor: &Actor<'_>,
        id: Uuid,
        scope: Option<&Subtree>,
    ) -> Result<(), ApiError> {
        if let Some(s) = scope {
            if s.root == id {
                return Err(ApiError::permission_denied(
                    "The shared note cannot be deleted.",
                ));
            }
            if !s.ids.contains(&id) {
                return Err(ApiError::not_found());
            }
        }
        let mut batch = collab::begin(ctx, nb.stream()).await?;
        let all = Self::load_all(ctx, nb).await?;
        let target = all
            .iter()
            .find(|n| n.id() == id)
            .ok_or_else(ApiError::not_found)?
            .clone();
        let pairs: Vec<(Uuid, Option<Uuid>)> =
            all.iter().map(|n| (n.id(), n.row.parent_id)).collect();
        let doomed = subtree_ids(&pairs, id);
        axiom_db::notes::delete(&ctx.db.pool, nb.key(), id).await?;
        // Close the gap among the remaining siblings.
        let mut rest: Vec<&Note> = all
            .iter()
            .filter(|n| n.row.parent_id == target.row.parent_id && n.id() != id)
            .collect();
        rest.sort_by_key(|n| n.row.position);
        let moves: Vec<(Uuid, Option<Uuid>, i32)> = rest
            .iter()
            .enumerate()
            .filter(|(i, n)| n.row.position != *i as i32 + 1)
            .map(|(i, n)| (n.id(), n.row.parent_id, i as i32 + 1))
            .collect();
        axiom_db::notes::set_tree(&ctx.db.pool, nb.key(), &moves).await?;
        if batch.recording() {
            for n in all.iter().filter(|n| doomed.contains(&n.id())) {
                batch.push(Change::delete(format!("notes.{}", n.id())));
            }
            batch.push(Self::tree_change(ctx, nb).await?);
        }
        batch.commit(ctx).await?;
        for n in all.iter().filter(|n| doomed.contains(&n.id())) {
            Self::after_write(ctx, nb, actor, n, HistoryKind::Deleted).await?;
        }
        Ok(())
    }

    /// Moves notes: `[{id, parent, order}]`. Parents must be notes of the notebook and the
    /// tree must stay free of cycles. Returns every note of the notebook.
    pub async fn sort(
        ctx: &AppContext,
        nb: &Notebook,
        actor: &Actor<'_>,
        input: &Value,
    ) -> Result<Vec<Value>, ApiError> {
        let Some(list) = input.as_array() else {
            return Err(ApiError::validation(
                "Expected a list of {id, parent, order}.",
            ));
        };
        let mut moves = Vec::with_capacity(list.len());
        for item in list {
            let Some(m) = item.as_object() else {
                return Err(ApiError::validation(
                    "Expected a list of {id, parent, order}.",
                ));
            };
            let id = id_field(m, "id")?
                .flatten()
                .ok_or_else(|| ApiError::field("id", "This field is required."))?;
            let parent = id_field(m, "parent")?.flatten();
            let order = m.get("order").and_then(Value::as_f64).unwrap_or(1.0) as i64;
            moves.push((id, parent, order));
        }
        let mut batch = collab::begin(ctx, nb.stream()).await?;
        Self::apply_moves(ctx, nb, &moves).await?;
        if batch.recording() {
            batch.push(Self::tree_change(ctx, nb).await?);
        }
        batch.commit(ctx).await?;
        if let Some(p) = nb.project() {
            axiom_db::projects::touch(&ctx.db.pool, p.id()).await?;
            events::emit(
                ctx,
                "note.sorted",
                Some(p.id()),
                None,
                actor.user_id(),
                json!({}),
            );
        }
        Self::list_json(ctx, nb).await
    }

    /// Applies tree moves and renumbers the affected sibling lists.
    async fn apply_moves(
        ctx: &AppContext,
        nb: &Notebook,
        moves: &[(Uuid, Option<Uuid>, i64)],
    ) -> Result<(), ApiError> {
        let rows = axiom_db::notes::list(&ctx.db.pool, nb.key()).await?;
        let mut parent_of: HashMap<Uuid, Option<Uuid>> =
            rows.iter().map(|r| (r.id, r.parent_id)).collect();
        let position_of: HashMap<Uuid, i32> = rows.iter().map(|r| (r.id, r.position)).collect();
        let mut touched_parents: HashSet<Option<Uuid>> = HashSet::new();
        for (id, parent, _) in moves {
            let Some(old) = parent_of.get(id).copied() else {
                return Err(ApiError::field("id", "Invalid note: not in this notebook."));
            };
            if let Some(p) = parent
                && !parent_of.contains_key(p)
            {
                return Err(invalid_parent());
            }
            touched_parents.insert(old);
            touched_parents.insert(*parent);
            parent_of.insert(*id, *parent);
        }
        // Cycle check: walking up from any note must reach the top.
        for start in parent_of.keys() {
            let mut cur = parent_of[start];
            let mut steps = 0;
            while let Some(p) = cur {
                if p == *start || steps > parent_of.len() {
                    return Err(ApiError::field(
                        "parent",
                        "A note cannot be moved below itself.",
                    ));
                }
                cur = parent_of.get(&p).copied().flatten();
                steps += 1;
            }
        }
        let moving: HashMap<Uuid, i64> = moves.iter().map(|(id, _, o)| (*id, *o)).collect();
        let mut writes = Vec::new();
        for parent in touched_parents {
            let mut staying: Vec<Uuid> = parent_of
                .iter()
                .filter(|(id, p)| **p == parent && !moving.contains_key(id))
                .map(|(id, _)| *id)
                .collect();
            staying.sort_by_key(|id| (position_of[id], *id));
            let incoming: Vec<(Uuid, i64)> = moves
                .iter()
                .filter(|(_, p, _)| *p == parent)
                .map(|(id, _, o)| (*id, *o))
                .collect();
            for (id, pos) in arrange(staying, incoming) {
                writes.push((id, parent, pos));
            }
        }
        axiom_db::notes::set_tree(&ctx.db.pool, nb.key(), &writes).await?;
        Ok(())
    }

    /// Copies a note with everything below it; the copy is placed right after the original.
    pub async fn copy(
        ctx: &AppContext,
        nb: &Notebook,
        actor: &Actor<'_>,
        id: Uuid,
    ) -> Result<Note, ApiError> {
        let mut batch = collab::begin(ctx, nb.stream()).await?;
        let all = Self::load_all(ctx, nb).await?;
        let src = all
            .iter()
            .find(|n| n.id() == id)
            .ok_or_else(ApiError::not_found)?
            .clone();
        let pairs: Vec<(Uuid, Option<Uuid>)> =
            all.iter().map(|n| (n.id(), n.row.parent_id)).collect();
        let ids = subtree_ids(&pairs, id);
        let mut new_ids: HashMap<Uuid, Uuid> = HashMap::new();
        for i in &ids {
            new_ids.insert(*i, Uuid::new_v4());
        }
        // Parents before children.
        let ordered: Vec<&Note> = tree_order(all.clone())
            .into_iter()
            .filter(|n| ids.contains(&n.id()))
            .filter_map(|n| all.iter().find(|x| x.id() == n.id()))
            .collect();
        let root_copy = new_ids[&id];
        let siblings: Vec<Uuid> = {
            let mut s: Vec<&Note> = all
                .iter()
                .filter(|n| n.row.parent_id == src.row.parent_id)
                .collect();
            s.sort_by_key(|n| n.row.position);
            s.iter().map(|n| n.id()).collect()
        };
        let arranged = arrange(siblings, vec![(root_copy, src.row.position as i64 + 1)]);
        let mut tx = ctx.db.pool.begin().await.map_err(axiom_db::DbError::from)?;
        for n in &ordered {
            let new_id = new_ids[&n.id()];
            let (parent, position) = if n.id() == id {
                let pos = arranged
                    .iter()
                    .find(|(i, _)| *i == root_copy)
                    .map(|(_, p)| *p)
                    .unwrap_or(1);
                (src.row.parent_id, pos)
            } else {
                (n.row.parent_id.map(|p| new_ids[&p]), n.row.position)
            };
            axiom_db::notes::insert(
                &mut *tx,
                nb.key(),
                new_id,
                &NoteWrite {
                    parent_id: parent,
                    position,
                    kind: &n.row.kind,
                    checked: n.row.checked,
                    icon_emoji: n.row.icon_emoji.as_deref(),
                    assignee_id: n.row.assignee_id,
                    title: &n.row.title,
                    body: &n.row.body,
                    drawing: n.row.drawing.as_deref(),
                },
            )
            .await?;
        }
        let moves: Vec<(Uuid, Option<Uuid>, i32)> = arranged
            .into_iter()
            .filter(|(i, _)| *i != root_copy)
            .map(|(i, pos)| (i, src.row.parent_id, pos))
            .collect();
        axiom_db::notes::set_tree(&mut *tx, nb.key(), &moves).await?;
        tx.commit().await.map_err(axiom_db::DbError::from)?;
        let mut copies = Vec::with_capacity(ordered.len());
        for n in &ordered {
            let copy = Self::load(ctx, nb, new_ids[&n.id()]).await?;
            if batch.recording() {
                batch.push(Change::create(
                    format!("notes.{}", copy.id()),
                    Self::note_json(ctx, nb, &copy).await?,
                ));
            }
            copies.push(copy);
        }
        if batch.recording() {
            batch.push(Self::tree_change(ctx, nb).await?);
        }
        batch.commit(ctx).await?;
        for copy in &copies {
            Self::after_write(ctx, nb, actor, copy, HistoryKind::Created).await?;
        }
        Self::load(ctx, nb, root_copy).await
    }

    // ---- whole notebooks ----

    /// Inserts prepared notes (already with new ids, parents before children) into a notebook,
    /// after the existing top-level notes. Returns the inserted notes.
    pub async fn insert_many(
        ctx: &AppContext,
        nb: &Notebook,
        actor: &Actor<'_>,
        notes: Vec<NewNote>,
    ) -> Result<Vec<Note>, ApiError> {
        let mut batch = collab::begin(ctx, nb.stream()).await?;
        let existing = axiom_db::notes::list(&ctx.db.pool, nb.key()).await?;
        let mut top = existing.iter().filter(|r| r.parent_id.is_none()).count() as i32;
        let new_ids: HashSet<Uuid> = notes.iter().map(|n| n.id).collect();
        let mut tx = ctx.db.pool.begin().await.map_err(axiom_db::DbError::from)?;
        let mut rows = Vec::with_capacity(notes.len());
        for n in &notes {
            let parent = n.parent.filter(|p| new_ids.contains(p));
            let position = if parent.is_none() {
                top += 1;
                top
            } else {
                n.order.max(1)
            };
            let title = ctx.cipher.enc_str(&n.title)?;
            let body = ctx.cipher.enc_str(&n.text)?;
            let drawing = Self::seal_drawing(ctx, &n.drawing)?;
            let row = axiom_db::notes::insert(
                &mut *tx,
                nb.key(),
                n.id,
                &NoteWrite {
                    parent_id: parent,
                    position,
                    kind: if n.drawing.is_some() {
                        KIND_DRAWING
                    } else {
                        KIND_TEXT
                    },
                    checked: n.checked,
                    icon_emoji: n.icon_emoji.as_deref(),
                    assignee_id: if nb.project().is_some() {
                        n.assignee
                    } else {
                        None
                    },
                    title: &title,
                    body: &body,
                    drawing: drawing.as_deref(),
                },
            )
            .await?;
            rows.push(row);
        }
        tx.commit().await.map_err(axiom_db::DbError::from)?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            out.push(open(ctx, r)?);
        }
        if batch.recording() && !out.is_empty() {
            let jc = Self::json_context(ctx, nb, &out).await?;
            for n in &out {
                batch.push(Change::create(format!("notes.{}", n.id()), jc.json(n)));
            }
            batch.push(Self::tree_change(ctx, nb).await?);
        }
        batch.commit(ctx).await?;
        for note in &out {
            Self::after_write(ctx, nb, actor, note, HistoryKind::Created).await?;
        }
        Ok(out)
    }

    /// The design's default notes for a new project. Design assets the notes reference
    /// (`/assets/name/…`) become project images.
    pub async fn create_default_notes(
        ctx: &AppContext,
        caller: &Caller,
        project: &Project,
        design: &Design,
    ) -> Result<(), ApiError> {
        let Some(list) = design.body.get("default_notes").and_then(Value::as_array) else {
            return Ok(());
        };
        if list.is_empty() {
            return Ok(());
        }
        let nb = Notebook::Project(Box::new(project.clone()));
        let mut ids: HashMap<String, Uuid> = HashMap::new();
        for n in list {
            if let Some(id) = n.get("id").and_then(Value::as_str) {
                ids.insert(id.to_string(), Uuid::new_v4());
            }
        }
        let mut renames: HashMap<String, String> = HashMap::new();
        let mut notes = Vec::new();
        for n in list {
            let Some(id) = n.get("id").and_then(Value::as_str).and_then(|i| ids.get(i)) else {
                continue;
            };
            let mut text = n
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            for name in asset_references(&text) {
                if !renames.contains_key(&name)
                    && let Some(new) = copy_asset_to_images(ctx, design.id(), &nb, &name).await?
                {
                    renames.insert(name.clone(), new);
                }
                if let Some(new) = renames.get(&name) {
                    text = text.replace(
                        &format!("/assets/name/{name}"),
                        &format!("/images/name/{new}"),
                    );
                }
            }
            notes.push(NewNote {
                id: *id,
                parent: n
                    .get("parent")
                    .and_then(Value::as_str)
                    .and_then(|p| ids.get(p))
                    .copied(),
                order: n.get("order").and_then(Value::as_i64).unwrap_or(1) as i32,
                title: n
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .chars()
                    .take(MAX_TITLE_CHARS)
                    .collect(),
                text,
                checked: n.get("checked").and_then(Value::as_bool),
                icon_emoji: n
                    .get("icon_emoji")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                assignee: None,
                drawing: None,
            });
        }
        Self::insert_many(ctx, &nb, &Actor::User(caller), parents_first(notes)).await?;
        Ok(())
    }

    /// Copies every note of one project to another (project copy).
    pub async fn copy_notebook(ctx: &AppContext, from: Uuid, to: Uuid) -> Result<(), ApiError> {
        let rows = axiom_db::notes::list(&ctx.db.pool, NotebookKey::project(from)).await?;
        let ids: HashMap<Uuid, Uuid> = rows.iter().map(|r| (r.id, Uuid::new_v4())).collect();
        let ordered: Vec<Uuid> = {
            let notes: Vec<Note> = rows
                .iter()
                .cloned()
                .map(|r| Note {
                    row: r,
                    title: String::new(),
                    text: String::new(),
                })
                .collect();
            tree_order(notes).iter().map(Note::id).collect()
        };
        let mut tx = ctx.db.pool.begin().await.map_err(axiom_db::DbError::from)?;
        for id in ordered {
            let r = rows.iter().find(|r| r.id == id).expect("listed");
            axiom_db::notes::insert(
                &mut *tx,
                NotebookKey::project(to),
                ids[&r.id],
                &NoteWrite {
                    parent_id: r.parent_id.and_then(|p| ids.get(&p).copied()),
                    position: r.position,
                    kind: &r.kind,
                    checked: r.checked,
                    icon_emoji: r.icon_emoji.as_deref(),
                    assignee_id: r.assignee_id,
                    title: &r.title,
                    body: &r.body,
                    drawing: r.drawing.as_deref(),
                },
            )
            .await?;
        }
        tx.commit().await.map_err(axiom_db::DbError::from)?;
        Ok(())
    }
}

/// A note to insert with [`NoteService::insert_many`].
#[derive(Clone, Debug)]
pub struct NewNote {
    pub id: Uuid,
    pub parent: Option<Uuid>,
    pub order: i32,
    pub title: String,
    pub text: String,
    pub checked: Option<bool>,
    pub icon_emoji: Option<String>,
    pub assignee: Option<Uuid>,
    /// `Some` for drawing notes.
    pub drawing: Option<Value>,
}

/// Sorts notes so that every parent comes before its children (unknown parents: top level).
pub fn parents_first(notes: Vec<NewNote>) -> Vec<NewNote> {
    let ids: HashSet<Uuid> = notes.iter().map(|n| n.id).collect();
    let mut placed: HashSet<Uuid> = HashSet::new();
    let mut rest = notes;
    let mut out = Vec::with_capacity(rest.len());
    loop {
        let before = rest.len();
        let (ready, later): (Vec<NewNote>, Vec<NewNote>) = rest.into_iter().partition(|n| {
            n.parent
                .is_none_or(|p| !ids.contains(&p) || placed.contains(&p))
        });
        for n in ready {
            placed.insert(n.id);
            out.push(n);
        }
        rest = later;
        if rest.is_empty() {
            return out;
        }
        if rest.len() == before {
            // A cycle in the input: attach the remaining notes at the top level.
            for mut n in rest {
                n.parent = None;
                out.push(n);
            }
            return out;
        }
    }
}

/// Names referenced as design assets (`/assets/name/…`).
fn asset_references(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in text.split("/assets/name/").skip(1) {
        let name: String = part
            .chars()
            .take_while(|c| {
                !c.is_whitespace() && !matches!(c, ')' | '"' | '\'' | '<' | '>' | '?' | '#')
            })
            .collect();
        let name = urlencoding::decode(&name)
            .map(|s| s.into_owned())
            .unwrap_or(name);
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// Copies a design asset into the notebook's images; returns the image name.
async fn copy_asset_to_images(
    ctx: &AppContext,
    design_id: Uuid,
    nb: &Notebook,
    name: &str,
) -> Result<Option<String>, ApiError> {
    let asset = match files::get_by_name(ctx, Owner::design(design_id), FileKind::Asset, name).await
    {
        Ok(f) => f,
        Err(e) if e.status == 404 => return Ok(None),
        Err(e) => return Err(e),
    };
    let data = files::content(ctx, &asset).await?;
    let upload = files::Upload {
        name: Some(asset.name.clone()),
        filename: Some(asset.name.clone()),
        data,
    };
    match files::upload(ctx, nb.files_owner(), FileKind::Image, upload, None).await {
        Ok(f) => Ok(Some(f.name)),
        // Not an image (a font, a stylesheet): leave the reference as it is.
        Err(e) if e.status == 400 => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    #[test]
    fn arrange_inserts_and_clamps() {
        let r = arrange(vec![id(1), id(2)], vec![(id(3), 1)]);
        assert_eq!(r, vec![(id(3), 1), (id(1), 2), (id(2), 3)]);
        let r = arrange(vec![id(1)], vec![(id(3), 99)]);
        assert_eq!(r, vec![(id(1), 1), (id(3), 2)]);
        let r = arrange(vec![], vec![(id(3), 0)]);
        assert_eq!(r, vec![(id(3), 1)]);
    }

    #[test]
    fn subtree_and_tree_order() {
        let pairs = vec![
            (id(1), None),
            (id(2), Some(id(1))),
            (id(3), Some(id(2))),
            (id(4), None),
        ];
        let s = subtree_ids(&pairs, id(1));
        assert_eq!(s.len(), 3);
        assert!(!s.contains(&id(4)));
    }

    #[test]
    fn drawing_elements_merge_by_version() {
        let el =
            |v: i64, n: i64, x: i64| json!({"id": "r1", "version": v, "versionNonce": n, "x": x});
        let mut stored = vec![el(2, 7, 10)];
        assert!(merge_drawing_elements(&mut stored, &[el(1, 9, 99)]).is_empty());
        assert!(merge_drawing_elements(&mut stored, &[el(2, 3, 99)]).is_empty());
        assert_eq!(
            merge_drawing_elements(&mut stored, &[el(2, 8, 20)]).len(),
            1
        );
        assert_eq!(stored[0]["x"], 20);
        merge_drawing_elements(
            &mut stored,
            &[el(3, 0, 30), json!({"id": "r2", "version": 1})],
        );
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[0]["x"], 30);
    }

    #[test]
    fn parents_come_first() {
        let n = |i: u128, p: Option<u128>| NewNote {
            id: id(i),
            parent: p.map(id),
            order: 1,
            title: String::new(),
            text: String::new(),
            checked: None,
            icon_emoji: None,
            assignee: None,
            drawing: None,
        };
        let out = parents_first(vec![n(3, Some(2)), n(2, Some(1)), n(1, None)]);
        let ids: Vec<Uuid> = out.iter().map(|n| n.id).collect();
        assert_eq!(ids, vec![id(1), id(2), id(3)]);
    }

    #[test]
    fn asset_names() {
        assert_eq!(
            asset_references("![a](/assets/name/logo%20x.png) /assets/name/b.png\"x"),
            vec!["logo x.png".to_string(), "b.png".to_string()]
        );
    }
}
