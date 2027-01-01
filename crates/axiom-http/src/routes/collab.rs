//! Real-time collaboration transports: websockets (`/api/ws/…`, `/api/public/ws/…`) and the
//! HTTP fallback (`…/fallback/`). The protocol itself lives in `axiom_core::collab::session`.
//!
//! Websocket handshakes are checked before the upgrade (same-origin `Origin`, authentication,
//! access to the channel), so refused clients get an ordinary HTTP error. The fallback answers
//! `GET` with the `collab.init` message and `POST {version, client_id, messages}` with the
//! events since `version`, the replies to `messages`, the current version and the clients.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axiom_core::collab::Envelope;
use axiom_core::collab::session::{
    CLOSE_FORBIDDEN, Channel, Outcome, Principal, Session as CollabSession, Transport,
};
use axiom_core::{ApiError, AppContext};
use axum::Json;
use axum::body::Bytes;
use axum::extract::ws::{CloseFrame, Message, Utf8Bytes, WebSocket, WebSocketUpgrade, close_code};
use axum::extract::{Path, Query, State};
use axum::response::Response;
use futures_util::SinkExt;
use futures_util::stream::{SplitSink, StreamExt};
use http::HeaderMap;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use uuid::Uuid;

use super::support::{object, parse_id, path_user};
use crate::csrf::origin_header_allowed;
use crate::error::ApiResult;
use crate::extract::{ApiJson, AuthUser};
use crate::session::{SESSION_COOKIE, Session, cookie_value, still_signed_in};

/// Largest accepted websocket message (drawings can be large).
const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
/// Housekeeping interval of a connected socket (keep-alive in the client list, access check).
const TICK: Duration = Duration::from_secs(30);
/// Somebody of whom nothing was heard for so long is not there any more.
const SILENT: Duration = Duration::from_secs(75);
/// Messages are answered this long without looking at the credentials again.
const TRUSTED: Duration = Duration::from_secs(1);
/// Session key of share-link password proofs (see `routes::shares`).
const SHARE_PROOFS: &str = "shared_notes";

type Query_ = Query<HashMap<String, String>>;

/// What a websocket was opened with. It is checked again while the socket is open.
enum Credentials {
    /// Session cookie of a signed-in user.
    Cookie { key: String, user: Uuid },
    /// An API token.
    Token(Uuid),
    /// A public link. The session checks it itself.
    Link,
}

fn credentials(headers: &HeaderMap, auth: &AuthUser) -> Credentials {
    match &auth.token {
        Some(token) => Credentials::Token(token.id),
        None => Credentials::Cookie {
            key: cookie_value(headers, SESSION_COOKIE).unwrap_or_default(),
            user: auth.user.id,
        },
    }
}

impl Credentials {
    /// Whether they give administrator rights now; nothing when they ended.
    async fn check(&self, ctx: &AppContext) -> Result<Option<bool>, ApiError> {
        match self {
            Credentials::Cookie { key, user } => still_signed_in(ctx, key, *user).await,
            Credentials::Token(id) => axiom_core::apitoken::still_allows(ctx, *id).await,
            Credentials::Link => Ok(Some(false)),
        }
    }
}

/// Ends the session, or changes what it may do, when that has changed for its credentials.
async fn check_credentials(
    ctx: &AppContext,
    session: &mut CollabSession,
    creds: &Credentials,
) -> Option<Outcome> {
    match creds.check(ctx).await {
        Ok(Some(admin)) => session.admin_mode(ctx, admin).await,
        Ok(None) => Some(Outcome {
            send: Vec::new(),
            close: Some((CLOSE_FORBIDDEN, "Signed out".into())),
        }),
        // Nobody knows. The next check will tell.
        Err(_) => None,
    }
}

fn check_handshake(ctx: &AppContext, headers: &HeaderMap) -> Result<(), ApiError> {
    if ctx.settings.disable_websockets {
        return Err(ApiError::permission_denied_code(
            "Websockets are disabled; use the HTTP fallback.",
            "websockets_disabled",
        ));
    }
    if !origin_header_allowed(ctx, headers) {
        return Err(ApiError::permission_denied("Origin checking failed."));
    }
    Ok(())
}

async fn share_principal(session: &Session, sid: Uuid) -> Principal {
    let proof = session
        .snapshot()
        .await
        .get_object(SHARE_PROOFS)
        .get(&sid.to_string())
        .and_then(Value::as_str)
        .map(str::to_string);
    Principal::Share {
        share_id: sid,
        proof,
    }
}

/// Opens the session (access check, init) and upgrades the connection.
async fn upgrade(
    ctx: AppContext,
    ws: WebSocketUpgrade,
    channel: Channel,
    principal: Principal,
    requested: Option<&str>,
    creds: Credentials,
) -> ApiResult<Response> {
    // Listen before the snapshot, so nothing published after it is missed.
    let bus = ctx.collab.subscribe();
    let (session, init) =
        CollabSession::open(&ctx, channel, principal, requested, Transport::Websocket).await?;
    Ok(ws
        .max_message_size(MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| {
            let stopping = ctx.stopping.clone();
            stopping.track(run(ctx, socket, session, init, bus, creds))
        }))
}

type Sink = SplitSink<WebSocket, Message>;

/// False when it could not be sent, or nobody takes it.
async fn send(sink: &mut Sink, message: Message) -> bool {
    let sent = tokio::time::timeout(TICK, sink.send(message)).await;
    matches!(sent, Ok(Ok(())))
}

async fn send_json(sink: &mut Sink, v: &Value) -> bool {
    send(sink, Message::Text(v.to_string().into())).await
}

/// Sends an outcome; false when the socket must end.
async fn deliver(sink: &mut Sink, out: Outcome) -> bool {
    for m in &out.send {
        if !send_json(sink, m).await {
            return false;
        }
    }
    if let Some((code, reason)) = out.close {
        say_goodbye(sink, code, reason).await;
        return false;
    }
    true
}

async fn say_goodbye(sink: &mut Sink, code: u16, reason: impl Into<Utf8Bytes>) {
    let reason = reason.into();
    send(sink, Message::Close(Some(CloseFrame { code, reason }))).await;
}

async fn run(
    ctx: AppContext,
    socket: WebSocket,
    mut session: CollabSession,
    init: Value,
    mut bus: broadcast::Receiver<Arc<Envelope>>,
    creds: Credentials,
) {
    let (mut sink, mut stream) = socket.split();
    let topics = session.topics();
    if send_json(&mut sink, &init).await {
        let mut tick = tokio::time::interval(TICK);
        tick.tick().await;
        let mut checked = Instant::now();
        let mut heard = Instant::now();
        loop {
            tokio::select! {
                () = ctx.stopping.begun() => {
                    say_goodbye(&mut sink, close_code::AWAY, "The server is being restarted.").await;
                    break;
                }
                incoming = stream.next() => match incoming.inspect(|_| heard = Instant::now()) {
                    Some(Ok(Message::Text(text))) => {
                        if checked.elapsed() > TRUSTED {
                            checked = Instant::now();
                            if let Some(out) = check_credentials(&ctx, &mut session, &creds).await
                                && !deliver(&mut sink, out).await
                            {
                                break;
                            }
                        }
                        let out = match serde_json::from_str::<Value>(&text) {
                            Ok(msg) => session.handle(&ctx, &msg).await,
                            Err(_) => Outcome {
                                send: vec![json!({"type": "error", "message": "Invalid JSON."})],
                                close: None,
                            },
                        };
                        if !deliver(&mut sink, out).await {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(_)) => {}
                },
                env = bus.recv() => match env {
                    Ok(env) => {
                        if !topics.contains(&env.topic) {
                            continue;
                        }
                        let out = session.on_bus(&ctx, &env).await;
                        if !deliver(&mut sink, out).await {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let send = match session.catch_up(&ctx, None).await {
                            Ok(msgs) => msgs,
                            Err(_) => vec![json!({
                                "type": "error",
                                "code": "resync",
                                "message": "Updates were missed; load the data again.",
                            })],
                        };
                        if !deliver(&mut sink, Outcome { send, close: None }).await {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                _ = tick.tick() => {
                    // Every client answers a ping by itself. Computers that fell asleep do not.
                    if heard.elapsed() > SILENT || !send(&mut sink, Message::Ping(Bytes::new())).await {
                        break;
                    }
                    checked = Instant::now();
                    if let Some(out) = check_credentials(&ctx, &mut session, &creds).await
                        && !deliver(&mut sink, out).await
                    {
                        break;
                    }
                    let out = session.tick(&ctx).await;
                    if !deliver(&mut sink, out).await {
                        break;
                    }
                }
            }
        }
    }
    session.close(&ctx).await;
}

// ---- fallback ----

/// `POST …/fallback/ {version, client_id, messages}`.
async fn fallback_post(
    ctx: &AppContext,
    channel: Channel,
    principal: Principal,
    body: Value,
) -> ApiResult<Json<Value>> {
    let body = object(body)?;
    let version = match body.get("version").and_then(Value::as_f64) {
        Some(v) if v.is_finite() && v >= 0.0 => v.floor() as i64,
        _ => return Err(ApiError::field("version", "A valid number is required.").into()),
    };
    let client_id = body
        .get("client_id")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::field("client_id", "This field is required."))?;
    let messages = match body.get("messages") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a.clone(),
        Some(_) => return Err(ApiError::field("messages", "Expected a list.").into()),
    };
    let mut session = CollabSession::resume(ctx, channel, principal, client_id, version).await?;
    let mut replies = Vec::new();
    for m in &messages {
        let out = session.handle(ctx, m).await;
        if out.close.is_some() {
            return Err(ApiError::denied().into());
        }
        replies.extend(out.send);
    }
    let mut out = match session.poll(ctx).await {
        Ok(events) => events,
        Err(e) if e.status == 409 => vec![json!({
            "type": "error",
            "code": "resync",
            "message": e.message(),
        })],
        Err(e) => return Err(e.into()),
    };
    out.extend(replies);
    Ok(Json(json!({
        "version": session.head(ctx).await?,
        "client_id": session.client_id,
        "clients": session.clients(ctx).await?,
        "permissions": {"read": true, "write": session.can_write()},
        "messages": out,
    })))
}

/// `GET …/fallback/`: the `collab.init` message for a polling client.
async fn fallback_get(
    ctx: &AppContext,
    channel: Channel,
    principal: Principal,
    q: &HashMap<String, String>,
) -> ApiResult<Json<Value>> {
    let (_, init) = CollabSession::open(
        ctx,
        channel,
        principal,
        q.get("client_id").map(String::as_str),
        Transport::Fallback,
    )
    .await?;
    Ok(Json(init))
}

// ---- project reporting ----

pub async fn reporting_ws(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    auth: AuthUser,
    Path(id): Path<String>,
    Query(q): Query_,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    check_handshake(&ctx, &headers)?;
    let creds = credentials(&headers, &auth);
    let channel = Channel::Reporting(parse_id(&id)?);
    let principal = Principal::User(auth.caller());
    upgrade(
        ctx,
        ws,
        channel,
        principal,
        q.get("client_id").map(String::as_str),
        creds,
    )
    .await
}

pub async fn reporting_fallback_get(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    Query(q): Query_,
) -> ApiResult<Json<Value>> {
    let channel = Channel::Reporting(parse_id(&id)?);
    fallback_get(&ctx, channel, Principal::User(auth.caller()), &q).await
}

pub async fn reporting_fallback_post(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let channel = Channel::Reporting(parse_id(&id)?);
    fallback_post(&ctx, channel, Principal::User(auth.caller()), body).await
}

// ---- project notes ----

pub async fn project_notes_ws(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    auth: AuthUser,
    Path(id): Path<String>,
    Query(q): Query_,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    check_handshake(&ctx, &headers)?;
    let creds = credentials(&headers, &auth);
    let channel = Channel::ProjectNotes(parse_id(&id)?);
    let principal = Principal::User(auth.caller());
    upgrade(
        ctx,
        ws,
        channel,
        principal,
        q.get("client_id").map(String::as_str),
        creds,
    )
    .await
}

pub async fn project_notes_fallback_get(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    Query(q): Query_,
) -> ApiResult<Json<Value>> {
    let channel = Channel::ProjectNotes(parse_id(&id)?);
    fallback_get(&ctx, channel, Principal::User(auth.caller()), &q).await
}

pub async fn project_notes_fallback_post(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let channel = Channel::ProjectNotes(parse_id(&id)?);
    fallback_post(&ctx, channel, Principal::User(auth.caller()), body).await
}

pub async fn project_drawing_ws(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    auth: AuthUser,
    Path((id, nid)): Path<(String, String)>,
    Query(q): Query_,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    check_handshake(&ctx, &headers)?;
    let creds = credentials(&headers, &auth);
    let channel = Channel::ProjectDrawing(parse_id(&id)?, parse_id(&nid)?);
    let principal = Principal::User(auth.caller());
    upgrade(
        ctx,
        ws,
        channel,
        principal,
        q.get("client_id").map(String::as_str),
        creds,
    )
    .await
}

// ---- personal notes ----

async fn user_channel(ctx: &AppContext, auth: &AuthUser, uid: &str) -> Result<Uuid, ApiError> {
    Ok(path_user(ctx, auth, uid).await?.id)
}

pub async fn user_notes_ws(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    auth: AuthUser,
    Path(uid): Path<String>,
    Query(q): Query_,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    check_handshake(&ctx, &headers)?;
    let creds = credentials(&headers, &auth);
    let channel = Channel::UserNotes(user_channel(&ctx, &auth, &uid).await?);
    let principal = Principal::User(auth.caller());
    upgrade(
        ctx,
        ws,
        channel,
        principal,
        q.get("client_id").map(String::as_str),
        creds,
    )
    .await
}

pub async fn user_notes_fallback_get(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
    Query(q): Query_,
) -> ApiResult<Json<Value>> {
    let channel = Channel::UserNotes(user_channel(&ctx, &auth, &uid).await?);
    fallback_get(&ctx, channel, Principal::User(auth.caller()), &q).await
}

pub async fn user_notes_fallback_post(
    State(ctx): State<AppContext>,
    auth: AuthUser,
    Path(uid): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let channel = Channel::UserNotes(user_channel(&ctx, &auth, &uid).await?);
    fallback_post(&ctx, channel, Principal::User(auth.caller()), body).await
}

pub async fn user_drawing_ws(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    auth: AuthUser,
    Path((uid, nid)): Path<(String, String)>,
    Query(q): Query_,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    check_handshake(&ctx, &headers)?;
    let creds = credentials(&headers, &auth);
    let channel = Channel::UserDrawing(user_channel(&ctx, &auth, &uid).await?, parse_id(&nid)?);
    let principal = Principal::User(auth.caller());
    upgrade(
        ctx,
        ws,
        channel,
        principal,
        q.get("client_id").map(String::as_str),
        creds,
    )
    .await
}

// ---- share links (public) ----

pub async fn shared_notes_ws(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    session: Session,
    Path(sid): Path<String>,
    Query(q): Query_,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    check_handshake(&ctx, &headers)?;
    let sid = parse_id(&sid)?;
    let principal = share_principal(&session, sid).await;
    upgrade(
        ctx,
        ws,
        Channel::SharedNotes(sid),
        principal,
        q.get("client_id").map(String::as_str),
        Credentials::Link,
    )
    .await
}

pub async fn shared_notes_fallback_get(
    State(ctx): State<AppContext>,
    session: Session,
    Path(sid): Path<String>,
    Query(q): Query_,
) -> ApiResult<Json<Value>> {
    let sid = parse_id(&sid)?;
    let principal = share_principal(&session, sid).await;
    fallback_get(&ctx, Channel::SharedNotes(sid), principal, &q).await
}

pub async fn shared_notes_fallback_post(
    State(ctx): State<AppContext>,
    session: Session,
    Path(sid): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Json<Value>> {
    let sid = parse_id(&sid)?;
    let principal = share_principal(&session, sid).await;
    fallback_post(&ctx, Channel::SharedNotes(sid), principal, body).await
}

pub async fn shared_drawing_ws(
    State(ctx): State<AppContext>,
    headers: HeaderMap,
    session: Session,
    Path((sid, nid)): Path<(String, String)>,
    Query(q): Query_,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    check_handshake(&ctx, &headers)?;
    let sid = parse_id(&sid)?;
    let principal = share_principal(&session, sid).await;
    upgrade(
        ctx,
        ws,
        Channel::SharedDrawing(sid, parse_id(&nid)?),
        principal,
        q.get("client_id").map(String::as_str),
        Credentials::Link,
    )
    .await
}
