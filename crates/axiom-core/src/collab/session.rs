//! One connected collaboration client of a channel, independent of the transport: the
//! websocket handler and the HTTP fallback feed it client messages and bus messages and send
//! what it returns.
//!
//! Messages from the client:
//! * `ping` → `ping`;
//! * `collab.awareness {path, selection}`: where the client is (not stored);
//! * `collab.update_text {path, version, updates: [{changes, selection?}], selection?}`: text
//!   edits based on `version`; rebased over the newer text events of the same path;
//! * `collab.update_key {path, value, sort?}`: replaces a value (`sort`: how list items moved,
//!   so comments on them follow);
//! * `collab.create {path, value}`, `collab.delete {path}`, `collab.sort {path, sort}`;
//! * `collab.update_excalidraw {elements}` (drawing channels).
//!
//! Errors come back as `{type: "error", message, code?, path?}`; code `resync` means the client
//! must load the data again. When the client lost its access the session ends (websocket close
//! code [`CLOSE_FORBIDDEN`]).

use std::collections::HashMap;

use axiom_ot::{ChangeSet, Selection};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    CLIENT_TIMEOUT_SECS, CREATE, Change, DELETE, Envelope, SORT, UPDATE_EXCALIDRAW, UPDATE_KEY,
    UPDATE_TEXT, begin, drawing_topic, event_message, paths, publish_drawing, publish_ephemeral,
    within,
};
use crate::access::Caller;
use crate::comments::{CommentFilter, CommentService};
use crate::designs::DesignService;
use crate::events;
use crate::notes::{Actor, NoteService, Notebook, merge_drawing_elements};
use crate::projects::{Project, ProjectService};
use crate::reporting::ReportingService;
use crate::shares::{ShareAccess, ShareService};
use crate::users::{User, UserService};
use crate::{ApiError, AppContext};

/// Websocket close code when the client lost its access.
pub const CLOSE_FORBIDDEN: u16 = 4443;

const AWARENESS: &str = "collab.awareness";
const CONNECT: &str = "collab.connect";
const DISCONNECT: &str = "collab.disconnect";

/// The editor sends its changes as one update. A few more do no harm.
const MAX_UPDATES: usize = 100;
/// Parts of all updates in a message.
const MAX_PARTS: usize = 20_000;
/// Cursors and selected passages of one person.
const MAX_RANGES: usize = 100;

/// Keys of notes that public share links never see.
/// Start of the client ids of people who use a share link.
const ANONYMOUS: &str = "anonymous";

const PRIVATE_NOTE_KEYS: [&str; 3] = ["assignee", "is_shared", "has_pending_share_files"];

const COLORS: [&str; 12] = [
    "#e53935", "#8e24aa", "#3949ab", "#1e88e5", "#00897b", "#43a047", "#c0ca33", "#fb8c00",
    "#6d4c41", "#d81b60", "#5e35b1", "#039be5",
];

/// What a session is connected to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Channel {
    /// Sections, findings and comments of a project.
    Reporting(Uuid),
    ProjectNotes(Uuid),
    /// Personal notes of a user.
    UserNotes(Uuid),
    /// The notes behind a share link (its subtree only).
    SharedNotes(Uuid),
    /// One drawing note: project and note.
    ProjectDrawing(Uuid, Uuid),
    /// One drawing note: user and note.
    UserDrawing(Uuid, Uuid),
    /// One drawing note behind a share link: share and note.
    SharedDrawing(Uuid, Uuid),
}

impl Channel {
    /// Name of the channel (client lists, awareness).
    pub fn name(&self) -> String {
        match self {
            Channel::Reporting(p) => format!("reporting:{p}"),
            Channel::ProjectNotes(p) => format!("notes:{p}"),
            Channel::UserNotes(u) => format!("usernotes:{u}"),
            Channel::SharedNotes(s) => format!("share:{s}"),
            Channel::ProjectDrawing(_, n) | Channel::UserDrawing(_, n) => {
                format!("notes-drawing:{n}")
            }
            Channel::SharedDrawing(s, n) => format!("share:{s}:drawing:{n}"),
        }
    }

    fn drawing(&self) -> Option<Uuid> {
        match self {
            Channel::ProjectDrawing(_, n)
            | Channel::UserDrawing(_, n)
            | Channel::SharedDrawing(_, n) => Some(*n),
            _ => None,
        }
    }

    fn is_notes(&self) -> bool {
        matches!(
            self,
            Channel::ProjectNotes(_) | Channel::UserNotes(_) | Channel::SharedNotes(_)
        )
    }
}

/// Who is connected.
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Principal {
    User(Caller),
    /// Someone using a share link, with the password proof from their session.
    Share {
        share_id: Uuid,
        proof: Option<String>,
    },
}

impl Principal {
    /// Client ids start with this (`<user id>/…`, `anonymous/…`).
    fn client_prefix(&self) -> String {
        match self {
            Principal::User(c) => c.id().to_string(),
            Principal::Share { .. } => ANONYMOUS.to_string(),
        }
    }

    fn user(&self) -> Option<&User> {
        match self {
            Principal::User(c) => Some(&c.user),
            Principal::Share { .. } => None,
        }
    }
}

/// How the client is connected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Websocket,
    Fallback,
}

impl Transport {
    fn as_str(self) -> &'static str {
        match self {
            Transport::Websocket => "websocket",
            Transport::Fallback => "fallback",
        }
    }
}

/// What the session may reach; resolved when it opens and on every check.
#[derive(Clone, Debug)]
enum Access {
    Project {
        project: Box<Project>,
        write: bool,
    },
    User {
        user: Uuid,
    },
    Share {
        access: Box<ShareAccess>,
        write: bool,
    },
}

impl Access {
    fn related(&self) -> Uuid {
        match self {
            Access::Project { project, .. } => project.id(),
            Access::User { user } => *user,
            Access::Share { access, .. } => {
                let key = access.notebook.key();
                key.project_id.or(key.owner_id).unwrap_or_default()
            }
        }
    }

    fn write(&self) -> bool {
        match self {
            Access::Project { write, .. } | Access::Share { write, .. } => *write,
            Access::User { .. } => true,
        }
    }

    fn notebook(&self) -> Notebook {
        match self {
            Access::Project { project, .. } => Notebook::Project(project.clone()),
            Access::User { user } => Notebook::User(*user),
            Access::Share { access, .. } => access.notebook.clone(),
        }
    }
}

/// What a call produced: messages for the client and whether the session must end.
#[derive(Debug, Default)]
pub struct Outcome {
    pub send: Vec<Value>,
    /// Close code and reason.
    pub close: Option<(u16, String)>,
}

impl Outcome {
    fn msgs(send: Vec<Value>) -> Outcome {
        Outcome { send, close: None }
    }

    fn forbidden() -> Outcome {
        Outcome {
            send: Vec::new(),
            close: Some((CLOSE_FORBIDDEN, "Permission denied".into())),
        }
    }
}

fn invalid_path(path: &str) -> ApiError {
    ApiError::bad_request(format!("Invalid path: {path}"))
}

fn resync() -> ApiError {
    ApiError::new(
        409,
        "The data changed in a way this update cannot be applied to; load it again.",
        "resync",
    )
}

/// The error message for the client.
fn error_message(e: &ApiError, path: Option<&str>) -> Value {
    let text = match e.body.get("detail").and_then(Value::as_str) {
        Some(d) => d.to_string(),
        None => match e.body.as_object() {
            // Field errors: "field: message".
            Some(m) => m
                .iter()
                .map(|(k, v)| {
                    let msg = v
                        .as_array()
                        .and_then(|a| a.first())
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| v.to_string());
                    if k == "non_field_errors" {
                        msg
                    } else {
                        format!("{k}: {msg}")
                    }
                })
                .collect::<Vec<_>>()
                .join(" "),
            None => e.message(),
        },
    };
    let mut m = json!({"type": "error", "message": text});
    if let Some(code) = e.body.get("code").and_then(Value::as_str) {
        m["code"] = json!(code);
    }
    if let Some(p) = path {
        m["path"] = json!(p);
    }
    m
}

fn is_access_error(e: &ApiError) -> bool {
    matches!(e.status, 401 | 403 | 404)
}

fn color_for(user: Option<&User>, client_id: &str) -> String {
    if let Some(u) = user.filter(|u| !u.color.is_empty()) {
        return u.color.clone();
    }
    let key = user
        .map(|u| u.id.to_string())
        .unwrap_or_else(|| client_id.to_string());
    let h = Sha256::digest(key.as_bytes());
    COLORS[h[0] as usize % COLORS.len()].to_string()
}

fn client_json(client_id: &str, user: Option<&User>) -> Value {
    json!({
        "client_id": client_id,
        "client_color": color_for(user, client_id),
        "user": user.map(User::short_json),
    })
}

/// A client id the caller may use: the requested one when it belongs to the caller, else a new
/// one.
fn choose_client_id(prefix: &str, requested: Option<&str>) -> String {
    if let Some(r) = requested
        && client_id_belongs(prefix, r)
    {
        return r.to_string();
    }
    format!("{prefix}/{}", axiom_crypto::hash::random_hex(12))
}

fn client_id_belongs(prefix: &str, id: &str) -> bool {
    id.len() <= 128
        && id
            .strip_prefix(prefix)
            .and_then(|r| r.strip_prefix('/'))
            .is_some_and(|r| {
                !r.is_empty()
                    && r.chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            })
}

fn version_of(msg: &Value) -> Result<i64, ApiError> {
    match msg.get("version").and_then(Value::as_f64) {
        Some(v) if v.is_finite() && v >= 0.0 => Ok(v.floor() as i64),
        _ => Err(ApiError::bad_request("A version is required.")),
    }
}

fn value_of(msg: &Value) -> Value {
    let mut value = msg.get("value").cloned().unwrap_or(Value::Null);
    crate::domain::normalize_line_breaks(&mut value);
    value
}

fn str_field<'a>(msg: &'a Value, key: &str) -> Result<&'a str, ApiError> {
    msg.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad_request(format!("{key} is required.")))
}

/// The changes of a client as one, and where its cursors are afterwards.
struct ClientUpdate {
    changes: ChangeSet,
    selection: Option<Selection>,
}

impl ClientUpdate {
    /// Reads `updates` of a message (made one after the other).
    fn read(updates: &[Value]) -> Result<Self, ApiError> {
        let parts = |u: &Value| u["changes"].as_array().map_or(0, Vec::len);
        if updates.len() > MAX_UPDATES || updates.iter().map(parts).sum::<usize>() > MAX_PARTS {
            return Err(ApiError::bad_request("Too many changes at once."));
        }
        let invalid = |e| ApiError::bad_request(format!("Invalid changes: {e}"));
        let mut changes: Option<ChangeSet> = None;
        for u in updates {
            let next = ChangeSet::from_json(&u["changes"]).map_err(invalid)?;
            changes = Some(match changes {
                Some(before) => before.compose(&next).map_err(invalid)?,
                None => next,
            });
        }
        let last = updates.last().map_or(&Value::Null, |u| &u["selection"]);
        Ok(ClientUpdate {
            changes: changes.ok_or_else(|| ApiError::bad_request("updates are required."))?,
            selection: read_selection(last)?,
        })
    }

    /// Moves the changes behind `server`, which was applied before them. Its insertions at the
    /// same position come first.
    fn rebase(&mut self, server: &ChangeSet) -> Result<(), axiom_ot::OtError> {
        let ours = self.changes.map(server, false)?;
        let theirs = server.map(&self.changes, true)?;
        self.changes = ours;
        self.selection = self.selection.take().and_then(|s| s.map(&theirs, -1).ok());
        Ok(())
    }
}

/// Where somebody's cursors are; nothing for `null`.
fn read_selection(v: &Value) -> Result<Option<Selection>, ApiError> {
    if v.is_null() {
        return Ok(None);
    }
    let invalid = || ApiError::bad_request("Invalid selection.");
    if v["ranges"].as_array().is_none_or(|r| r.len() > MAX_RANGES) {
        return Err(invalid());
    }
    let read: Selection = serde_json::from_value(v.clone()).map_err(|_| invalid())?;
    Selection::new(read.ranges, read.main)
        .map(Some)
        .map_err(|_| invalid())
}

/// The object a path points into.
#[derive(Clone, Debug)]
enum Target {
    Finding(Uuid),
    Section(String),
    Comment(Uuid),
    Note(Uuid),
}

/// A path split into its object and the rest (`findings.<id>.data.x` → Finding, `[data, x]`).
struct Located {
    target: Target,
    rest: Vec<String>,
}

/// A connected client.
pub struct Session {
    pub client_id: String,
    pub channel: Channel,
    pub transport: Transport,
    principal: Principal,
    access: Access,
    related: Uuid,
    /// Newest stream version the client has (events up to it were sent or are in the init).
    pub version: i64,
    path: Option<String>,
    selection: Option<Selection>,
    /// Share links: parent of every note of the notebook (to know the shared subtree).
    tree: HashMap<Uuid, Option<Uuid>>,
}

impl Session {
    // ---- opening ----

    /// Checks access, registers the client and returns the session with its `collab.init`
    /// message. Announces the client to the channel.
    pub async fn open(
        ctx: &AppContext,
        channel: Channel,
        principal: Principal,
        requested_client_id: Option<&str>,
        transport: Transport,
    ) -> Result<(Session, Value), ApiError> {
        let access = resolve(ctx, &channel, &principal).await?;
        let client_id = choose_client_id(&principal.client_prefix(), requested_client_id);
        let mut s = Session {
            related: access.related(),
            client_id,
            channel,
            transport,
            principal,
            access,
            version: 0,
            path: None,
            selection: None,
            tree: HashMap::new(),
        };
        let fresh = axiom_db::collab::upsert_client(
            &ctx.db.pool,
            &s.channel.name(),
            &s.client_id,
            s.principal.user().map(|u| u.id),
            transport.as_str(),
        )
        .await?;
        let init = s.init(ctx).await?;
        if fresh || transport == Transport::Websocket {
            publish_ephemeral(
                ctx,
                s.channel.name(),
                json!({
                    "type": CONNECT,
                    "client_id": s.client_id,
                    "client": client_json(&s.client_id, s.principal.user()),
                }),
            )
            .await;
        }
        Ok((s, init))
    }

    /// Continues a fallback client at `version` (no init).
    pub async fn resume(
        ctx: &AppContext,
        channel: Channel,
        principal: Principal,
        client_id: &str,
        version: i64,
    ) -> Result<Session, ApiError> {
        if !client_id_belongs(&principal.client_prefix(), client_id) {
            return Err(ApiError::field(
                "client_id",
                "This client id does not belong to you.",
            ));
        }
        let access = resolve(ctx, &channel, &principal).await?;
        let mut s = Session {
            related: access.related(),
            client_id: client_id.to_string(),
            channel,
            transport: Transport::Fallback,
            principal,
            access,
            version,
            path: None,
            selection: None,
            tree: HashMap::new(),
        };
        let fresh = axiom_db::collab::upsert_client(
            &ctx.db.pool,
            &s.channel.name(),
            &s.client_id,
            s.principal.user().map(|u| u.id),
            Transport::Fallback.as_str(),
        )
        .await?;
        if fresh {
            publish_ephemeral(
                ctx,
                s.channel.name(),
                json!({
                    "type": CONNECT,
                    "client_id": s.client_id,
                    "client": client_json(&s.client_id, s.principal.user()),
                }),
            )
            .await;
        }
        if matches!(s.channel, Channel::SharedNotes(_)) {
            s.load_tree(ctx).await?;
        }
        Ok(s)
    }

    /// Topics of the bus this session listens to.
    pub fn topics(&self) -> Vec<String> {
        let mut t = vec![Envelope::stream_topic(self.related), self.channel.name()];
        if let Some(n) = self.channel.drawing() {
            t.push(drawing_topic(n));
        }
        t
    }

    pub fn can_write(&self) -> bool {
        self.access.write()
    }

    async fn load_tree(&mut self, ctx: &AppContext) -> Result<(), ApiError> {
        let pairs = axiom_db::notes::tree(&ctx.db.pool, self.access.notebook().key()).await?;
        self.tree = pairs.into_iter().collect();
        Ok(())
    }

    /// The `collab.init` message: data and version read under the stream's shared lock.
    async fn init(&mut self, ctx: &AppContext) -> Result<Value, ApiError> {
        let lock = ctx.collab.stream_lock(self.related);
        let _local = lock.read().await;
        let _turn = ctx.collab.turn().await;
        let mut tx = ctx.db.pool.begin().await.map_err(axiom_db::DbError::from)?;
        axiom_db::collab::lock(&mut tx, self.related, true).await?;
        let version = axiom_db::collab::head(&mut *tx, self.related).await?;
        let snapshot = self.snapshot(ctx).await;
        tx.rollback().await.map_err(axiom_db::DbError::from)?;
        let (key, data) = snapshot?;
        self.version = version;
        if matches!(self.channel, Channel::SharedNotes(_)) {
            self.load_tree(ctx).await?;
        }
        let clients = clients_json(ctx, &self.channel.name()).await?;
        let mut init = json!({
            "type": "collab.init",
            "version": version,
            "client_id": self.client_id,
            "clients": clients,
            "permissions": {"read": true, "write": self.access.write()},
        });
        init[key] = data;
        Ok(init)
    }

    async fn snapshot(&self, ctx: &AppContext) -> Result<(&'static str, Value), ApiError> {
        if let Some(note) = self.channel.drawing() {
            let drawing = match &self.access {
                Access::Share { access, .. } => {
                    ShareService::public_drawing(ctx, access, note).await?
                }
                a => NoteService::drawing(ctx, &a.notebook(), note).await?,
            };
            return Ok(("elements", drawing["elements"].clone()));
        }
        match (&self.channel, &self.access, &self.principal) {
            (Channel::Reporting(_), Access::Project { project, .. }, Principal::User(caller)) => {
                let design = DesignService::load(ctx, project.row.design_id).await?;
                let content = ReportingService::content(ctx, project, &design).await?;
                let comments =
                    CommentService::list(ctx, caller, project.id(), &CommentFilter::default())
                        .await?;
                Ok((
                    "data",
                    json!({
                        "project": {
                            "id": project.id(),
                            "project_type": project.row.design_id,
                            "override_finding_order": project.row.override_finding_order,
                            "readonly": project.row.readonly,
                        },
                        "sections": by_id(content.sections),
                        "findings": by_id(content.findings),
                        "comments": by_id(comments),
                    }),
                ))
            }
            (Channel::SharedNotes(_), Access::Share { access, .. }, _) => {
                let notes = ShareService::public_list(ctx, access).await?;
                Ok(("data", json!({ "notes": by_id(notes) })))
            }
            (_, access, _) => {
                let notes = NoteService::list_json(ctx, &access.notebook()).await?;
                Ok(("data", json!({ "notes": by_id(notes) })))
            }
        }
    }

    // ---- client messages ----

    /// Handles one message from the client.
    pub async fn handle(&mut self, ctx: &AppContext, msg: &Value) -> Outcome {
        let kind = msg.get("type").and_then(Value::as_str).unwrap_or("");
        let path = msg.get("path").and_then(Value::as_str);
        if matches!(
            kind,
            UPDATE_TEXT | UPDATE_KEY | CREATE | DELETE | SORT | UPDATE_EXCALIDRAW
        ) {
            // Every write is checked against the current permissions.
            if let Some(o) = self.recheck(ctx).await {
                return o;
            }
            if !self.access.write() {
                return Outcome::forbidden();
            }
        }
        let res = match kind {
            "ping" => {
                let _ = axiom_db::collab::touch_client(
                    &ctx.db.pool,
                    &self.channel.name(),
                    &self.client_id,
                )
                .await;
                return Outcome::msgs(vec![json!({"type": "ping"})]);
            }
            AWARENESS => {
                let selection = match read_selection(&msg["selection"]) {
                    Ok(s) => s,
                    Err(e) => return Outcome::msgs(vec![error_message(&e, path)]),
                };
                self.set_awareness(ctx, path.map(str::to_string), selection)
                    .await;
                return Outcome::default();
            }
            UPDATE_TEXT => self.update_text(ctx, msg).await,
            UPDATE_KEY => self.update_key(ctx, msg).await,
            CREATE | DELETE | SORT => self.structural(ctx, kind, msg).await,
            UPDATE_EXCALIDRAW => self.update_drawing(ctx, msg).await,
            other => Err(ApiError::bad_request(format!(
                "Unknown message type: {other}"
            ))),
        };
        match res {
            Ok(()) => Outcome::default(),
            Err(e) if is_access_error(&e) => {
                // Lost access (or write access), or only the object is gone?
                match self.recheck(ctx).await {
                    Some(o) => o,
                    None if !self.access.write() => Outcome::forbidden(),
                    None => Outcome::msgs(vec![error_message(&e, path)]),
                }
            }
            Err(e) => Outcome::msgs(vec![error_message(&e, path)]),
        }
    }

    async fn set_awareness(
        &mut self,
        ctx: &AppContext,
        path: Option<String>,
        sel: Option<Selection>,
    ) {
        self.path = path;
        self.selection = sel;
        self.announce(ctx).await;
    }

    async fn announce(&self, ctx: &AppContext) {
        publish_ephemeral(
            ctx,
            self.channel.name(),
            json!({
                "type": AWARENESS,
                "client_id": self.client_id,
                "path": self.path,
                "selection": self.selection,
            }),
        )
        .await;
    }

    fn caller(&self) -> Option<&Caller> {
        match &self.principal {
            Principal::User(c) => Some(c),
            Principal::Share { .. } => None,
        }
    }

    fn require_caller(&self) -> Result<&Caller, ApiError> {
        self.caller().ok_or_else(ApiError::denied)
    }

    fn project_id(&self) -> Result<Uuid, ApiError> {
        match &self.access {
            Access::Project { project, .. } => Ok(project.id()),
            _ => Err(ApiError::denied()),
        }
    }

    /// Splits a path of this channel into its object and the rest.
    fn locate(&self, path: &str) -> Result<Located, ApiError> {
        let segs = paths::split(path).ok_or_else(|| invalid_path(path))?;
        let rest: Vec<String> = segs.iter().skip(2).map(|s| s.to_string()).collect();
        let id = |s: &str| Uuid::parse_str(s).map_err(|_| invalid_path(path));
        let target = match (&self.channel, segs.as_slice()) {
            (Channel::Reporting(_), ["findings", fid, _, ..]) => Target::Finding(id(fid)?),
            (Channel::Reporting(_), ["sections", key, _, ..]) => Target::Section(key.to_string()),
            (Channel::Reporting(_), ["comments", cid, _, ..]) => Target::Comment(id(cid)?),
            (c, ["notes", nid, _, ..]) if c.is_notes() => Target::Note(id(nid)?),
            _ => return Err(invalid_path(path)),
        };
        Ok(Located { target, rest })
    }

    /// The object (API JSON) a target points to.
    async fn load(&self, ctx: &AppContext, t: &Target) -> Result<Value, ApiError> {
        match t {
            Target::Finding(id) => {
                ReportingService::finding(ctx, self.require_caller()?, self.project_id()?, *id)
                    .await
            }
            Target::Section(key) => {
                ReportingService::section(ctx, self.require_caller()?, self.project_id()?, key)
                    .await
            }
            Target::Comment(id) => {
                CommentService::get(ctx, self.require_caller()?, self.project_id()?, *id).await
            }
            Target::Note(id) => match &self.access {
                Access::Share { access, .. } => ShareService::public_get(ctx, access, *id).await,
                a => NoteService::get_json(ctx, &a.notebook(), *id).await,
            },
        }
    }

    /// Writes `value` at `loc` through the domain services; returns the object's new JSON.
    async fn write(
        &self,
        ctx: &AppContext,
        loc: &Located,
        current: &Value,
        value: Value,
        path: &str,
    ) -> Result<Value, ApiError> {
        let rest: Vec<&str> = loc.rest.iter().map(String::as_str).collect();
        match &loc.target {
            Target::Finding(_) | Target::Section(_) => {
                let input = match rest.as_slice() {
                    ["status"] | ["assignee"] => {
                        let mut m = Map::new();
                        m.insert(rest[0].to_string(), value);
                        m
                    }
                    ["data", field, deeper @ ..] => {
                        let mut top = current["data"]
                            .get(*field)
                            .cloned()
                            .ok_or_else(|| invalid_path(path))?;
                        if !deeper.is_empty() {
                            if paths::get(&top, deeper).is_none() {
                                return Err(invalid_path(path));
                            }
                            paths::set(&mut top, deeper, value);
                        } else {
                            top = value;
                        }
                        let mut data = Map::new();
                        data.insert(field.to_string(), top);
                        let mut m = Map::new();
                        m.insert("data".into(), Value::Object(data));
                        m
                    }
                    _ => return Err(invalid_path(path)),
                };
                let caller = self.require_caller()?;
                let pid = self.project_id()?;
                match &loc.target {
                    Target::Finding(id) => {
                        ReportingService::update_finding(ctx, caller, pid, *id, &input).await
                    }
                    Target::Section(key) => {
                        ReportingService::update_section(ctx, caller, pid, key, &input).await
                    }
                    _ => unreachable!(),
                }
            }
            Target::Comment(id) => {
                let caller = self.require_caller()?;
                let pid = self.project_id()?;
                let mut m = Map::new();
                match rest.as_slice() {
                    ["text"] => {
                        m.insert("text".into(), value);
                        CommentService::update(ctx, caller, pid, *id, &m).await
                    }
                    ["status"] => {
                        m.insert("status".into(), value);
                        CommentService::resolve(ctx, caller, pid, *id, &m).await
                    }
                    _ => Err(invalid_path(path)),
                }
            }
            Target::Note(id) => {
                let key = match rest.as_slice() {
                    [k @ ("title" | "text" | "checked" | "icon_emoji")] => *k,
                    ["assignee"] if matches!(self.channel, Channel::ProjectNotes(_)) => "assignee",
                    _ => return Err(invalid_path(path)),
                };
                let mut m = Map::new();
                m.insert(key.to_string(), value);
                self.update_note(ctx, *id, &m).await
            }
        }
    }

    async fn update_note(
        &self,
        ctx: &AppContext,
        id: Uuid,
        input: &Map<String, Value>,
    ) -> Result<Value, ApiError> {
        match (&self.access, &self.principal) {
            (Access::Share { access, .. }, _) => {
                ShareService::public_update(ctx, access, id, input).await
            }
            (a, Principal::User(caller)) => {
                let nb = writable_notebook(ctx, a, caller).await?;
                let n =
                    NoteService::update(ctx, &nb, &Actor::User(caller), id, input, None).await?;
                NoteService::note_json(ctx, &nb, &n).await
            }
            _ => Err(ApiError::denied()),
        }
    }

    async fn update_text(&mut self, ctx: &AppContext, msg: &Value) -> Result<(), ApiError> {
        let path = str_field(msg, "path")?;
        let base = version_of(msg)?;
        let updates = msg
            .get("updates")
            .and_then(Value::as_array)
            .filter(|u| !u.is_empty())
            .ok_or_else(|| ApiError::bad_request("updates are required."))?;
        let mut ours = ClientUpdate::read(updates)?;
        if let Some(selection) = read_selection(&msg["selection"])? {
            ours.selection = Some(selection);
        }
        let loc = self.locate(path)?;
        let text_path = match (&loc.target, loc.rest.first().map(String::as_str)) {
            (Target::Finding(_) | Target::Section(_), Some("data")) => loc.rest.len() >= 2,
            (Target::Note(_), Some("title" | "text")) => loc.rest.len() == 1,
            _ => false,
        };
        if !text_path {
            return Err(invalid_path(path));
        }

        let mut batch = begin(ctx, self.related).await?;
        let conn = batch.conn().expect("own lock");
        if base < axiom_db::collab::pruned(&mut *conn, self.related).await? {
            return Err(resync());
        }
        if base > axiom_db::collab::head(&mut *conn, self.related).await? {
            return Err(resync());
        }
        let events = axiom_db::collab::since(&mut *conn, self.related, base, None).await?;
        let fingerprint = {
            let mut h = Sha256::new();
            h.update(self.client_id.as_bytes());
            h.update([0]);
            h.update(path.as_bytes());
            h.update([0]);
            h.update(base.to_string().as_bytes());
            h.update([0]);
            h.update(Value::Array(updates.clone()).to_string().as_bytes());
            axiom_crypto::hash::hex(&h.finalize())
        };
        for e in &events {
            if e.path == path && e.kind == UPDATE_TEXT {
                let body: Value = ctx.cipher.dec_json(&e.data)?;
                if e.client_id.as_deref() == Some(self.client_id.as_str())
                    && body["_ref"] == fingerprint.as_str()
                {
                    // A resend of an update that was applied already.
                    return Ok(());
                }
                for u in body["updates"].as_array().into_iter().flatten() {
                    let server = ChangeSet::from_json(&u["changes"]).map_err(|_| resync())?;
                    ours.rebase(&server).map_err(|_| resync())?;
                }
            } else if (e.kind == UPDATE_KEY || e.kind == DELETE) && paths::covers(&e.path, path) {
                // The text was replaced or removed since the client's version.
                return Err(resync());
            }
        }

        let current_obj = self.load(ctx, &loc.target).await?;
        let rest: Vec<&str> = loc.rest.iter().map(String::as_str).collect();
        let current = match paths::get(&current_obj, &rest) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) => String::new(),
            _ => return Err(invalid_path(path)),
        };
        let doc: Vec<u16> = current.encode_utf16().collect();
        let doc = ours.changes.apply_utf16(&doc).map_err(|_| resync())?;
        let new_text = String::from_utf16(&doc).map_err(|_| {
            ApiError::bad_request("The change would leave an incomplete character in the text.")
        })?;
        let (written, _) = within(
            self.related,
            false,
            events::live(self.write(ctx, &loc, &current_obj, Value::String(new_text), path)),
        )
        .await;
        written?;

        let selection = ours.selection.filter(|s| s.fits(doc.len()));
        let mut update = json!({"changes": ours.changes.to_json().map_err(|_| resync())?});
        if let Some(s) = &selection {
            update["selection"] = json!(s);
        }
        let mut c = Change::new(
            UPDATE_TEXT,
            path,
            json!({ "updates": [update], "_ref": fingerprint }),
        );
        c.client_id = Some(self.client_id.clone());
        batch.push(c);
        batch.commit(ctx).await?;

        if selection.is_some() {
            self.set_awareness(ctx, Some(path.to_string()), selection)
                .await;
        }
        Ok(())
    }

    async fn update_key(&mut self, ctx: &AppContext, msg: &Value) -> Result<(), ApiError> {
        let path = str_field(msg, "path")?;
        let value = value_of(msg);
        let loc = self.locate(path)?;
        let mut batch = begin(ctx, self.related).await?;
        let current = self.load(ctx, &loc.target).await?;
        let (written, _) = within(
            self.related,
            false,
            events::live(self.write(ctx, &loc, &current, value, path)),
        )
        .await;
        let new_obj = written?;
        let rest: Vec<&str> = loc.rest.iter().map(String::as_str).collect();
        let stored = paths::get(&new_obj, &rest).cloned().unwrap_or(Value::Null);
        let mut c = Change::key(path, stored);
        c.client_id = Some(self.client_id.clone());
        batch.push(c);
        if let (Some(sort), Target::Finding(_) | Target::Section(_)) =
            (msg.get("sort").and_then(Value::as_array), &loc.target)
        {
            for mut moved in self.move_comments(ctx, path, sort).await? {
                moved.client_id = Some(self.client_id.clone());
                batch.push(moved);
            }
        }
        batch.commit(ctx).await?;
        Ok(())
    }

    /// List items moved (`sort: [{id: old index, order: new index}]`): comments on the items
    /// move with them. Without `order` an item was removed, and its comments go to the list.
    async fn move_comments(
        &self,
        ctx: &AppContext,
        list_path: &str,
        sort: &[Value],
    ) -> Result<Vec<Change>, ApiError> {
        let moves: HashMap<u64, Option<u64>> = sort
            .iter()
            .filter_map(|m| Some((m["id"].as_u64()?, m["order"].as_u64())))
            .filter(|(a, b)| Some(*a) != *b)
            .collect();
        if moves.is_empty() {
            return Ok(Vec::new());
        }
        let pid = self.project_id()?;
        let prefix = format!("{list_path}.[");
        let rows = axiom_db::comments::list(&ctx.db.pool, pid, Some(&prefix), None).await?;
        let mut out = Vec::new();
        for r in rows {
            let tail = &r.field_path[prefix.len()..];
            let Some((idx, after)) = tail.split_once(']') else {
                continue;
            };
            let Some(new) = idx.parse::<u64>().ok().and_then(|i| moves.get(&i)) else {
                continue;
            };
            let new_path = match new {
                Some(new) => format!("{prefix}{new}]{after}"),
                None => list_path.to_string(),
            };
            axiom_db::collab::move_comment(&ctx.db.pool, r.id, &new_path).await?;
            if new.is_none() {
                axiom_db::comments::set_text_range(&ctx.db.pool, r.id, None).await?;
            }
            out.push(Change::key(
                format!("comments.{}.path", r.id),
                json!(new_path),
            ));
        }
        Ok(out)
    }

    /// `collab.create` / `collab.delete` / `collab.sort`: the services describe the changes.
    async fn structural(
        &mut self,
        ctx: &AppContext,
        kind: &str,
        msg: &Value,
    ) -> Result<(), ApiError> {
        let path = str_field(msg, "path")?;
        let segs = paths::split(path).ok_or_else(|| invalid_path(path))?;
        let value = value_of(msg);
        let object = |v: &Value| -> Result<Map<String, Value>, ApiError> {
            v.as_object()
                .cloned()
                .ok_or_else(|| ApiError::bad_request("value must be an object."))
        };
        let sort_list = msg.get("sort").cloned().unwrap_or(value.clone());
        let id = |s: &str| Uuid::parse_str(s).map_err(|_| invalid_path(path));
        let mut batch = begin(ctx, self.related).await?;
        let (res, changes) = within(self.related, true, async {
            match (&self.channel, kind, segs.as_slice()) {
                (Channel::Reporting(pid), CREATE, ["comments"]) => {
                    let caller = self.require_caller()?;
                    let p = ProjectService::get_visible(ctx, caller, *pid).await?;
                    CommentService::create(ctx, caller, &p, &object(&value)?)
                        .await
                        .map(drop)
                }
                (Channel::Reporting(pid), CREATE, ["findings"]) => {
                    ReportingService::create_finding(
                        ctx,
                        self.require_caller()?,
                        *pid,
                        &object(&value)?,
                    )
                    .await
                    .map(drop)
                }
                (Channel::Reporting(pid), DELETE, ["comments", cid]) => {
                    CommentService::delete(ctx, self.require_caller()?, *pid, id(cid)?).await
                }
                (Channel::Reporting(pid), DELETE, ["findings", fid]) => {
                    ReportingService::delete_finding(ctx, self.require_caller()?, *pid, id(fid)?)
                        .await
                }
                (Channel::Reporting(pid), SORT, ["findings"]) => {
                    ReportingService::order_findings(ctx, self.require_caller()?, *pid, &sort_list)
                        .await
                        .map(drop)
                }
                (c, CREATE, ["notes"]) if c.is_notes() => {
                    let input = object(&value)?;
                    match (&self.access, &self.principal) {
                        (Access::Share { access, .. }, _) => {
                            ShareService::public_create(ctx, access, &input)
                                .await
                                .map(drop)
                        }
                        (a, Principal::User(caller)) => {
                            let nb = writable_notebook(ctx, a, caller).await?;
                            NoteService::create(ctx, &nb, &Actor::User(caller), &input, None)
                                .await
                                .map(drop)
                        }
                        _ => Err(ApiError::denied()),
                    }
                }
                (c, DELETE, ["notes", nid]) if c.is_notes() => {
                    match (&self.access, &self.principal) {
                        (Access::Share { access, .. }, _) => {
                            ShareService::public_delete(ctx, access, id(nid)?).await
                        }
                        (a, Principal::User(caller)) => {
                            let nb = writable_notebook(ctx, a, caller).await?;
                            NoteService::delete(ctx, &nb, &Actor::User(caller), id(nid)?, None)
                                .await
                        }
                        _ => Err(ApiError::denied()),
                    }
                }
                (Channel::ProjectNotes(_) | Channel::UserNotes(_), SORT, ["notes"]) => {
                    let caller = self.require_caller()?;
                    let nb = writable_notebook(ctx, &self.access, caller).await?;
                    NoteService::sort(ctx, &nb, &Actor::User(caller), &sort_list)
                        .await
                        .map(drop)
                }
                _ => Err(invalid_path(path)),
            }
        })
        .await;
        res?;
        for mut c in changes {
            c.client_id = Some(self.client_id.clone());
            batch.push(c);
        }
        batch.commit(ctx).await?;
        Ok(())
    }

    async fn update_drawing(&mut self, ctx: &AppContext, msg: &Value) -> Result<(), ApiError> {
        let Some(note) = self.channel.drawing() else {
            return Err(ApiError::bad_request("Not a drawing channel."));
        };
        let incoming = msg
            .get("elements")
            .and_then(Value::as_array)
            .ok_or_else(|| ApiError::bad_request("elements are required."))?;
        let batch = begin(ctx, self.related).await?;
        let drawing = match &self.access {
            Access::Share { access, .. } => ShareService::public_drawing(ctx, access, note).await?,
            a => NoteService::drawing(ctx, &a.notebook(), note).await?,
        };
        let mut stored: Vec<Value> = drawing["elements"].as_array().cloned().unwrap_or_default();
        let accepted = merge_drawing_elements(&mut stored, incoming);
        if accepted.is_empty() {
            batch.commit(ctx).await?;
            return Ok(());
        }
        let mut input = Map::new();
        input.insert(
            "excalidraw_data".into(),
            json!({ "elements": accepted.clone() }),
        );
        let (written, _) = within(self.related, false, self.update_note(ctx, note, &input)).await;
        written?;
        batch.commit(ctx).await?;
        publish_drawing(ctx, note, Some(&self.client_id), accepted).await;
        Ok(())
    }

    // ---- bus messages ----

    /// A message from the bus: what to send to the client.
    pub async fn on_bus(&mut self, ctx: &AppContext, env: &Envelope) -> Outcome {
        if env.topic == Envelope::stream_topic(self.related) {
            if env.recheck {
                return self.recheck(ctx).await.unwrap_or_default();
            }
            let Some(v) = env.version else {
                return Outcome::default();
            };
            if self.channel.drawing().is_some() || v <= self.version {
                return Outcome::default();
            }
            let mut out = Vec::new();
            if v > self.version + 1 {
                out = match self.catch_up(ctx, Some(v - 1)).await {
                    Ok(m) => m,
                    Err(_) => return Outcome::msgs(vec![error_message(&resync(), None)]),
                };
            }
            self.version = v;
            self.move_selection(&env.message);
            if let Some(m) = self.filter(env.message.clone()) {
                out.push(m);
            }
            return Outcome::msgs(out);
        }
        if env.topic != self.channel.name()
            && self.channel.drawing().map(drawing_topic).as_ref() != Some(&env.topic)
        {
            return Outcome::default();
        }
        let m = &env.message;
        let from_self = m["client_id"].as_str() == Some(self.client_id.as_str());
        match m["type"].as_str() {
            Some(AWARENESS) | Some(UPDATE_EXCALIDRAW) if from_self => Outcome::default(),
            Some(CONNECT) if !from_self => {
                // Tell the newcomer where we are.
                if self.path.is_some() {
                    self.announce(ctx).await;
                }
                Outcome::msgs(vec![m.clone()])
            }
            Some(_) => Outcome::msgs(vec![self.without_ids(m.clone())]),
            None => Outcome::default(),
        }
    }

    /// The bus lost messages (or a version is missing): send the stored events after
    /// [`Self::version`] (up to `upto`).
    pub async fn catch_up(
        &mut self,
        ctx: &AppContext,
        upto: Option<i64>,
    ) -> Result<Vec<Value>, ApiError> {
        if self.channel.drawing().is_some() {
            return Ok(Vec::new());
        }
        let pruned = axiom_db::collab::pruned(&ctx.db.pool, self.related).await?;
        if self.version < pruned {
            return Err(resync());
        }
        let rows = axiom_db::collab::since(&ctx.db.pool, self.related, self.version, upto).await?;
        let mut out = Vec::new();
        for r in rows {
            let body: Value = ctx.cipher.dec_json(&r.data)?;
            let msg = event_message(
                &r.kind,
                &r.path,
                r.version,
                r.client_id.as_deref(),
                body.as_object().unwrap_or(&Map::new()),
            );
            self.version = r.version;
            self.move_selection(&msg);
            if let Some(m) = self.filter(msg) {
                out.push(m);
            }
        }
        Ok(out)
    }

    /// Fallback clients: the events since their version, as the websocket would have sent them.
    pub async fn poll(&mut self, ctx: &AppContext) -> Result<Vec<Value>, ApiError> {
        self.catch_up(ctx, None).await
    }

    /// Keeps the cursors of this client in place when somebody else changed the text they are in.
    /// They are told to everybody who connects later.
    fn move_selection(&mut self, event: &Value) {
        let (Some(changed), Some(path)) = (event["path"].as_str(), self.path.as_deref()) else {
            return;
        };
        if self.selection.is_none()
            || event["client_id"].as_str() == Some(self.client_id.as_str())
            || !paths::covers(changed, path)
        {
            return;
        }
        let mut selection = self
            .selection
            .take()
            .filter(|_| event["type"] == UPDATE_TEXT);
        for u in event["updates"].as_array().into_iter().flatten() {
            let changes = ChangeSet::from_json(&u["changes"]).ok();
            selection = selection.zip(changes).and_then(|(s, c)| s.map(&c, -1).ok());
        }
        self.selection = selection;
    }

    /// Whether a stored event concerns this channel; share links get the public view.
    fn filter(&mut self, m: Value) -> Option<Value> {
        self.concerns(m).map(|m| self.without_ids(m))
    }

    /// The id of a member's connection starts with the id of their account: nothing for visitors.
    fn without_ids(&self, mut m: Value) -> Value {
        let member = |id: &str| !id.starts_with(ANONYMOUS);
        if matches!(self.principal, Principal::Share { .. })
            && m["client_id"].as_str().is_some_and(member)
        {
            m["client_id"] = Value::Null;
        }
        m
    }

    fn concerns(&mut self, mut m: Value) -> Option<Value> {
        let path = m["path"].as_str()?.to_string();
        let segs: Vec<&str> = path.split('.').collect();
        match &self.channel {
            Channel::Reporting(_) => {
                matches!(segs[0], "project" | "sections" | "findings" | "comments").then_some(m)
            }
            Channel::ProjectNotes(_) | Channel::UserNotes(_) => (segs[0] == "notes").then_some(m),
            Channel::SharedNotes(_) => {
                if segs[0] != "notes" {
                    return None;
                }
                let root = match &self.access {
                    Access::Share { access, .. } => access.scope.root,
                    _ => return None,
                };
                let kind = m["type"].as_str().unwrap_or("").to_string();
                match (kind.as_str(), segs.as_slice()) {
                    (SORT, ["notes"]) => {
                        let items = m["sort"].as_array().cloned().unwrap_or_default();
                        for it in &items {
                            if let Some(id) =
                                it["id"].as_str().and_then(|s| Uuid::parse_str(s).ok())
                            {
                                let parent =
                                    it["parent"].as_str().and_then(|s| Uuid::parse_str(s).ok());
                                self.tree.insert(id, parent);
                            }
                        }
                        let visible: Vec<Value> = items
                            .into_iter()
                            .filter_map(|mut it| {
                                let id = Uuid::parse_str(it["id"].as_str()?).ok()?;
                                if !self.in_scope(id, root) {
                                    return None;
                                }
                                if id == root {
                                    it["parent"] = Value::Null;
                                }
                                Some(it)
                            })
                            .collect();
                        m["sort"] = Value::Array(visible);
                        Some(m)
                    }
                    (CREATE, ["notes", nid]) => {
                        let id = Uuid::parse_str(nid).ok()?;
                        let parent = m["value"]["parent"]
                            .as_str()
                            .and_then(|s| Uuid::parse_str(s).ok());
                        self.tree.insert(id, parent);
                        if !self.in_scope(id, root) {
                            return None;
                        }
                        if let Some(v) = m["value"].as_object_mut() {
                            for k in PRIVATE_NOTE_KEYS {
                                v.remove(k);
                            }
                        }
                        Some(m)
                    }
                    (DELETE, ["notes", nid]) => {
                        let id = Uuid::parse_str(nid).ok()?;
                        let visible = self.in_scope(id, root);
                        self.tree.remove(&id);
                        visible.then_some(m)
                    }
                    (_, ["notes", nid, key, ..]) => {
                        let id = Uuid::parse_str(nid).ok()?;
                        if PRIVATE_NOTE_KEYS.contains(key) || !self.in_scope(id, root) {
                            return None;
                        }
                        Some(m)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn in_scope(&self, id: Uuid, root: Uuid) -> bool {
        let mut cur = Some(id);
        let mut steps = 0;
        while let Some(c) = cur {
            if c == root {
                return true;
            }
            steps += 1;
            if steps > self.tree.len() + 1 {
                return false;
            }
            cur = self.tree.get(&c).copied().flatten();
        }
        false
    }

    // ---- housekeeping ----

    /// Admin mode was switched on or off in the session of the browser, or the token has it.
    pub async fn admin_mode(&mut self, ctx: &AppContext, on: bool) -> Option<Outcome> {
        match &mut self.principal {
            Principal::User(caller) if caller.admin_enabled != on => caller.admin_enabled = on,
            _ => return None,
        }
        self.recheck(ctx).await
    }

    /// Checks the access again. `Some` with a close when it is gone.
    pub async fn recheck(&mut self, ctx: &AppContext) -> Option<Outcome> {
        if let Principal::User(caller) = &mut self.principal {
            match UserService::get(ctx, caller.id()).await {
                Ok(Some(u)) if u.is_active => caller.user = u,
                Ok(_) => return Some(Outcome::forbidden()),
                Err(_) => return None,
            }
        }
        match resolve(ctx, &self.channel, &self.principal).await {
            Ok(a) => {
                if let (Access::Share { access, .. }, Access::Share { access: old, .. }) =
                    (&a, &self.access)
                    && access.scope.root != old.scope.root
                {
                    return Some(Outcome::forbidden());
                }
                self.access = a;
                None
            }
            Err(e) if is_access_error(&e) => Some(Outcome::forbidden()),
            Err(_) => None,
        }
    }

    /// Periodic work of a connected session (every few tens of seconds).
    pub async fn tick(&mut self, ctx: &AppContext) -> Outcome {
        let _ = axiom_db::collab::touch_client(&ctx.db.pool, &self.channel.name(), &self.client_id)
            .await;
        self.recheck(ctx).await.unwrap_or_default()
    }

    /// The client left: remove it from the client list and tell the others.
    pub async fn close(&self, ctx: &AppContext) {
        let _ =
            axiom_db::collab::remove_client(&ctx.db.pool, &self.channel.name(), &self.client_id)
                .await;
        publish_ephemeral(
            ctx,
            self.channel.name(),
            json!({"type": DISCONNECT, "client_id": self.client_id}),
        )
        .await;
    }

    /// Current clients of the channel (fallback responses).
    pub async fn clients(&self, ctx: &AppContext) -> Result<Value, ApiError> {
        clients_json(ctx, &self.channel.name()).await
    }

    /// Current stream version (fallback responses).
    pub async fn head(&self, ctx: &AppContext) -> Result<i64, ApiError> {
        Ok(axiom_db::collab::head(&ctx.db.pool, self.related)
            .await?
            .max(self.version))
    }
}

/// Checks that the principal reaches the channel.
async fn resolve(
    ctx: &AppContext,
    channel: &Channel,
    principal: &Principal,
) -> Result<Access, ApiError> {
    let access = match (channel, principal) {
        (
            Channel::Reporting(pid) | Channel::ProjectNotes(pid) | Channel::ProjectDrawing(pid, _),
            Principal::User(caller),
        ) => {
            let p = ProjectService::get_visible(ctx, caller, *pid).await?;
            let write = ProjectService::require_content_write(ctx, caller, &p).is_ok();
            Access::Project {
                project: Box::new(p),
                write,
            }
        }
        (Channel::UserNotes(uid) | Channel::UserDrawing(uid, _), Principal::User(caller))
            if caller.id() == *uid =>
        {
            Access::User { user: *uid }
        }
        (
            Channel::SharedNotes(sid) | Channel::SharedDrawing(sid, _),
            Principal::Share { share_id, proof },
        ) if sid == share_id => {
            let a = ShareService::access(ctx, *sid, proof.as_deref()).await?;
            let write = a.require_write().is_ok();
            Access::Share {
                access: Box::new(a),
                write,
            }
        }
        _ => return Err(ApiError::not_found()),
    };
    if let Some(note) = channel.drawing() {
        let n = NoteService::load(ctx, &access.notebook(), note).await?;
        if !n.is_drawing() {
            return Err(ApiError::not_found());
        }
        if let Access::Share { access: a, .. } = &access
            && !a.scope.ids.contains(&note)
        {
            return Err(ApiError::not_found());
        }
    }
    Ok(access)
}

/// The notebook for a write by a signed-in user (project notebooks check write access).
async fn writable_notebook(
    ctx: &AppContext,
    access: &Access,
    caller: &Caller,
) -> Result<Notebook, ApiError> {
    match access {
        Access::Project { project, .. } => {
            NoteService::project_notebook(ctx, caller, project.id(), true).await
        }
        Access::User { user } => Ok(Notebook::User(*user)),
        Access::Share { .. } => Err(ApiError::denied()),
    }
}

/// `[{id, …}]` → `{id: {…}}`.
fn by_id(list: Vec<Value>) -> Value {
    let mut m = Map::new();
    for v in list {
        if let Some(id) = v["id"].as_str() {
            m.insert(id.to_string(), v.clone());
        }
    }
    Value::Object(m)
}

async fn clients_json(ctx: &AppContext, channel: &str) -> Result<Value, ApiError> {
    let rows = axiom_db::collab::clients(
        &ctx.db.pool,
        channel,
        chrono::Utc::now() - chrono::Duration::seconds(CLIENT_TIMEOUT_SECS),
    )
    .await?;
    let ids: Vec<Uuid> = rows.iter().filter_map(|r| r.user_id).collect();
    let users = ProjectService::load_users(ctx, &ids).await?;
    Ok(Value::Array(
        rows.iter()
            .map(|r| client_json(&r.client_id, r.user_id.and_then(|u| users.get(&u))))
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cs(v: Value) -> ChangeSet {
        ChangeSet::from_json(&v).unwrap()
    }

    /// What a client sent, moved behind what the server applied before.
    fn rebased(updates: Value, server: &ChangeSet) -> ClientUpdate {
        let mut ours = ClientUpdate::read(updates.as_array().unwrap()).unwrap();
        ours.rebase(server).unwrap();
        ours
    }

    #[test]
    fn concurrent_inserts_converge() {
        // "hello": the server applied ">> " at 0, the client appended " world" at 5.
        let server = cs(json!([[0, ">> "], 5]));
        let cursor = json!({"ranges": [{"anchor": 11, "head": 11}], "main": 0});
        let sent = json!([{"changes": [5, [0, " world"]], "selection": cursor}]);
        let ours = rebased(sent, &server);
        let doc = server.apply_str("hello").unwrap();
        assert_eq!(ours.changes.apply_str(&doc).unwrap(), ">> hello world");
        assert_eq!(ours.selection.unwrap().main_range().head, 14);
    }

    #[test]
    fn rebase_a_sequence_of_client_updates() {
        // Client typed "a" then "b" at the end of "xy"; the server inserted "Q" at 1.
        let server = cs(json!([1, [0, "Q"], 1]));
        let sent = json!([{"changes": [2, [0, "a"]]}, {"changes": [3, [0, "b"]]}]);
        let doc = server.apply_str("xy").unwrap();
        let doc = rebased(sent, &server).changes.apply_str(&doc).unwrap();
        assert_eq!(doc, "xQyab");
        // The same edits seen from the client: its own changes first, the server's rebased.
        let mine = cs(json!([2, [0, "a"]]))
            .compose(&cs(json!([3, [0, "b"]])))
            .unwrap();
        let theirs = server.map(&mine, true).unwrap();
        let client = theirs.apply_str(&mine.apply_str("xy").unwrap()).unwrap();
        assert_eq!(client, doc);
    }

    #[test]
    fn same_position_puts_the_server_first() {
        let server = cs(json!([2, [0, "S"]]));
        let ours = rebased(json!([{"changes": [2, [0, "C"]]}]), &server);
        let doc = server.apply_str("ab").unwrap();
        let doc = ours.changes.apply_str(&doc).unwrap();
        assert_eq!(doc, "abSC");
    }

    #[test]
    fn client_ids_belong_to_their_owner() {
        assert!(client_id_belongs("u1", "u1/abc123"));
        assert!(!client_id_belongs("u1", "u2/abc"));
        assert!(!client_id_belongs("u1", "u1/"));
        assert!(!client_id_belongs("u1", "u1/a b"));
        assert!(choose_client_id("u1", Some("someone-else/abc")).starts_with("u1/"));
        assert_eq!(choose_client_id("u1", Some("u1/keep")), "u1/keep");
    }

    #[test]
    fn errors_read_well() {
        let e = ApiError::field("title", "The title cannot change.");
        let m = error_message(&e, Some("notes.x.title"));
        assert_eq!(m["message"], "title: The title cannot change.");
        assert_eq!(m["path"], "notes.x.title");
        assert_eq!(error_message(&resync(), None)["code"], "resync");
    }
}
