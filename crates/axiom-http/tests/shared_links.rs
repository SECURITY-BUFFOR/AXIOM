//! Links to notes for people without an account: how often a password may be tried, who
//! releases files, and which files a link serves.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test shared_links -- --include-ignored`.

mod common;

use axiom_core::AppContext;
use axiom_db::sqlx;
use common::*;
use http::{Method, StatusCode};
use serde_json::{Value, json};

struct Shared {
    admin: Client,
    project: String,
    notes: String,
    /// The shared note.
    note: String,
    link: String,
}

impl Shared {
    async fn new(ctx: &AppContext, text_of_note: &str, settings: Value) -> Self {
        let mut admin = admin_mode(ctx).await;
        let project = new_project(&mut admin, "Shared").await;
        let notes = format!("/api/v1/pentestprojects/{project}/notes/");
        let note = json!({"title": "Shared", "text": text_of_note});
        let (_, note) = admin.post(&notes, note).await;
        let note = text(&note["id"]);
        let mut link = json!({"expire_date": "2199-01-01"});
        link.as_object_mut()
            .unwrap()
            .extend(settings.as_object().unwrap().clone());
        let links = format!("{notes}{note}/shareinfos/");
        let (s, link) = admin.post(&links, link).await;
        assert_eq!(s, StatusCode::CREATED, "{link}");
        let link = text(&link["id"]);
        Self {
            admin,
            project,
            notes,
            note,
            link,
        }
    }

    async fn write(&mut self, path: &str, method: Method, body: Value) -> Value {
        let path = format!("{}{path}", self.notes);
        let (s, answer, _) = self.admin.call(method, &path, Some(body), &[]).await;
        assert!(s.is_success(), "{path}: {answer}");
        answer
    }

    async fn info(&mut self) -> Value {
        let path = format!("{}{}/shareinfos/{}/", self.notes, self.note, self.link);
        self.admin.get(&path).await.1
    }

    async fn serves(&self, ctx: &AppContext, picture: &str) -> bool {
        let path = format!(
            "/api/public/shareinfos/{}/notes/images/name/{picture}",
            self.link
        );
        let (s, _, _) = Client::new(ctx.clone()).raw(Method::GET, &path, None).await;
        s == StatusCode::OK
    }

    async fn failures(&self, ctx: &AppContext) -> i32 {
        sqlx::query_scalar("SELECT failed_passwords FROM note_shares WHERE id = $1")
            .bind(id_of(&self.link))
            .fetch_one(&ctx.db.pool)
            .await
            .unwrap()
    }
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn passwords_of_a_link_are_counted_before_they_are_compared() {
    let Some(ctx) = context().await else { return };
    let shared = Shared::new(&ctx, "x", json!({"password": "right"})).await;
    let path = format!("/api/public/shareinfos/{}/auth/", shared.link);
    let tries = (0..40).map(|i| {
        let (mut c, path) = (Client::new(ctx.clone()), path.clone());
        async move {
            c.post(&path, json!({"password": format!("wrong {i}")}))
                .await
        }
    });
    futures_util::future::join_all(tries).await;
    assert!(shared.failures(&ctx).await <= 10, "ten may be compared");

    // Ten wrong ones are under way: a right one comes too late.
    let shared = Shared::new(&ctx, "x", json!({"password": "right"})).await;
    let path = format!("/api/public/shareinfos/{}/auth/", shared.link);
    sqlx::query("UPDATE note_shares SET failed_passwords = 10 WHERE id = $1")
        .bind(id_of(&shared.link))
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    let mut c = Client::new(ctx.clone());
    let (s, answer) = c.post(&path, json!({"password": "right"})).await;
    assert!(s.is_client_error(), "{answer}");

    // A right one in time sets the count back.
    let shared = Shared::new(&ctx, "x", json!({"password": "right"})).await;
    let path = format!("/api/public/shareinfos/{}/auth/", shared.link);
    for (password, count) in [("wrong", 1), ("wrong again", 2), ("right", 0)] {
        c.post(&path, json!({"password": password})).await;
        assert_eq!(shared.failures(&ctx).await, count, "after “{password}”");
    }
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn only_who_may_share_releases_files() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut shared = Shared::new(&ctx, "x", json!({})).await;
    let picture = upload_picture(&mut shared.admin, &shared.project, "late.png").await;
    let change = json!({"text": format!("![](/images/name/{picture})")});
    let note = format!("{}/", shared.note);
    shared.write(&note, Method::PATCH, change).await;
    let waiting = shared.info().await;
    let file = waiting["pending_files"][0].clone();
    assert!(!file.is_null(), "a file waits: {waiting}");

    let (name, password) = create_user(&ctx, false).await;
    sqlx::query("UPDATE users SET is_guest = true WHERE username = $1")
        .bind(&name)
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    let mut guest = login(&ctx, &name, &password).await;
    let (_, me) = guest.get("/api/v1/pentestusers/self/").await;
    let members = json!({"members": [{"id": me["id"], "roles": ["pentester"]}]});
    let project = format!("/api/v1/pentestprojects/{}/", shared.project);
    let (s, answer) = shared.admin.patch(&project, members).await;
    assert_eq!(s, StatusCode::OK, "{answer}");
    let path = format!(
        "{}{}/shareinfos/{}/approve-pending-files/",
        shared.notes, shared.note, shared.link
    );
    let ids = json!({"file_ids": [file["id"]]});
    let (s, answer) = guest.post(&path, ids.clone()).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{answer}");
    assert!(!shared.serves(&ctx, &picture).await);

    let (s, answer) = shared.admin.post(&path, ids).await;
    assert_eq!(s, StatusCode::OK, "{answer}");
    assert!(shared.serves(&ctx, &picture).await);
    let logged: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE event = 'share.link.updated'")
            .fetch_one(&ctx.db.pool)
            .await
            .unwrap();
    assert_eq!(logged, 1, "the release is in the audit log");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn files_come_and_go_with_their_note() {
    let Some(ctx) = context().await else { return };
    let mut shared = Shared::new(&ctx, "x", json!({})).await;
    let picture = upload_picture(&mut shared.admin, &shared.project, "plan.png").await;
    let other = json!({"title": "Other", "text": format!("![](/images/name/{picture})")});
    let other = text(&shared.write("", Method::POST, other).await["id"]);
    assert_eq!(
        shared.info().await["pending_files"],
        json!([]),
        "not below the link"
    );

    // Moved below the shared note: somebody has to release the file.
    let into = json!([{"id": other, "parent": shared.note, "order": 1}]);
    shared.write("sort/", Method::POST, into).await;
    let info = shared.info().await;
    let file = info["pending_files"][0].clone();
    assert_eq!(file["name"], picture.as_str(), "{info}");
    let path = format!(
        "{}/shareinfos/{}/approve-pending-files/",
        shared.note, shared.link
    );
    shared
        .write(&path, Method::POST, json!({"file_ids": [file["id"]]}))
        .await;
    assert!(shared.serves(&ctx, &picture).await);

    // Moved away again: the link serves it no longer.
    let away = json!([{"id": other, "parent": null, "order": 1}]);
    shared.write("sort/", Method::POST, away).await;
    assert!(
        !shared.serves(&ctx, &picture).await,
        "the note is not shared any more"
    );

    // A copy made below the shared note asks as well.
    let mut shared = Shared::new(&ctx, "x", json!({})).await;
    let picture = upload_picture(&mut shared.admin, &shared.project, "copy.png").await;
    let below = json!({"title": "Below", "text": "", "parent": shared.note});
    let below = text(&shared.write("", Method::POST, below).await["id"]);
    let change = json!({"text": format!("![](/images/name/{picture})")});
    let change_path = format!("{below}/");
    shared.write(&change_path, Method::PATCH, change).await;
    assert_eq!(
        shared.info().await["pending_files"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn visitors_do_not_learn_ids_of_members() {
    let Some(ctx) = context().await else { return };
    let addr = spawn_server(ctx.clone()).await;
    let origin = format!("http://{addr}");
    let mut shared = Shared::new(&ctx, "x", json!({})).await;
    let (_, me) = shared.admin.get("/api/v1/pentestusers/self/").await;
    let me = text(&me["id"]);
    let path = format!("/api/ws/pentestprojects/{}/notes/", shared.project);
    let mut member = ws_connect_path(addr, &path, &shared.admin.cookies, &origin).await;
    let init = recv_until(&mut member, "init", |v| is_type(v, "collab.init")).await;
    let version = init["version"].clone();
    assert!(text(&init["client_id"]).contains(&me));

    let path = format!("/api/public/ws/shareinfos/{}/notes/", shared.link);
    let mut visitor = ws_connect_path(addr, &path, &Default::default(), &origin).await;
    let init = recv_until(&mut visitor, "init", |v| is_type(v, "collab.init")).await;
    assert!(!init.to_string().contains(&me), "{init}");
    let path = format!("notes.{}.text", shared.note);
    let updates = json!([{"changes": [1, [0, "y"]]}]);
    let change =
        json!({"type": "collab.update_text", "path": path, "version": version, "updates": updates});
    send(&mut member, change).await;
    let event = recv_until(&mut visitor, "text", |v| is_type(v, "collab.update_text")).await;
    assert!(!event.to_string().contains(&me), "{event}");

    // Drawings go another way.
    let drawing = json!({"title": "Plan", "type": "excalidraw", "parent": shared.note});
    let drawing = text(&shared.write("", Method::POST, drawing).await["id"]);
    let path = format!(
        "/api/ws/pentestprojects/{}/notes/{drawing}/excalidraw/",
        shared.project
    );
    let mut member = ws_connect_path(addr, &path, &shared.admin.cookies, &origin).await;
    recv_until(&mut member, "init", |v| is_type(v, "collab.init")).await;
    let path = format!(
        "/api/public/ws/shareinfos/{}/notes/{drawing}/excalidraw/",
        shared.link
    );
    let mut visitor = ws_connect_path(addr, &path, &Default::default(), &origin).await;
    recv_until(&mut visitor, "init", |v| is_type(v, "collab.init")).await;
    let elements = json!([{"id": "r1", "version": 1, "versionNonce": 1, "type": "rectangle"}]);
    let change = json!({"type": "collab.update_excalidraw", "elements": elements});
    send(&mut member, change).await;
    let event = recv_until(&mut visitor, "drawing", |v| {
        is_type(v, "collab.update_excalidraw")
    })
    .await;
    assert!(!event.to_string().contains(&me), "{event}");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_link_is_closed_also_when_the_project_is_finished() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut shared = Shared::new(&ctx, "Found it", json!({})).await;
    let finish = format!("/api/v1/pentestprojects/{}/readonly/", shared.project);
    let (s, _) = shared.admin.patch(&finish, json!({"readonly": true})).await;
    assert_eq!(s, StatusCode::OK);
    let public = format!("/api/public/shareinfos/{}/", shared.link);
    let mut visitor = Client::new(ctx.clone());
    assert_eq!(visitor.get(&public).await.0, StatusCode::OK);

    let link = format!(
        "{}{}/shareinfos/{}/",
        shared.notes, shared.note, shared.link
    );
    let longer = json!({"is_revoked": true, "expire_date": "2199-02-02"});
    for more in [longer, json!({"is_revoked": false}), json!({})] {
        let (s, answer) = shared.admin.patch(&link, more).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{answer}");
    }
    let (name, password) = create_user(&ctx, false).await;
    let mut stranger = login(&ctx, &name, &password).await;
    let revoke = json!({"is_revoked": true});
    let (s, _) = stranger.patch(&link, revoke.clone()).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, answer) = shared.admin.patch(&link, revoke).await;
    assert_eq!(s, StatusCode::OK, "{answer}");
    assert_eq!(visitor.get(&public).await.0, StatusCode::NOT_FOUND);
}
