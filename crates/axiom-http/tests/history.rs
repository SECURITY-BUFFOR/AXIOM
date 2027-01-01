//! Older versions: who changed what, and that an older version can still be opened completely.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test history -- --include-ignored`.

mod common;

use axiom_core::{AppContext, file_cleanup, history};
use axiom_db::sqlx;
use common::*;
use http::{Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

/// `(type, user)` of the entries of an object, the oldest first.
async fn entries(ctx: &AppContext, model: &str, id: &str) -> Vec<(String, Option<Uuid>)> {
    sqlx::query_as(
        "SELECT history_type, user_id FROM history_entries WHERE model = $1 AND object_id = $2 \
         ORDER BY id",
    )
    .bind(model)
    .bind(id)
    .fetch_all(&ctx.db.pool)
    .await
    .unwrap()
}

async fn types(ctx: &AppContext, model: &str, id: &str) -> String {
    let entries = entries(ctx, model, id).await;
    entries.into_iter().map(|(t, _)| t).collect()
}

async fn in_the_past(ctx: &AppContext, sql: &str) {
    sqlx::query(sql).execute(&ctx.db.pool).await.unwrap();
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn two_people_typing_at_once_have_one_entry_each() {
    let Some(ctx) = context().await else { return };
    let (mut one, mut two) = (admin_mode(&ctx).await, admin_mode(&ctx).await);
    let project = new_project(&mut one, "Both type").await;
    let findings = format!("/api/v1/pentestprojects/{project}/findings/");
    let (_, finding) = one.post(&findings, json!({"data": {"title": "F"}})).await;
    let id = text(&finding["id"]);
    let path = format!("{findings}{id}/");
    for n in 0..5 {
        for (who, name) in [(&mut one, "one"), (&mut two, "two")] {
            let change = json!({"data": {"title": format!("{name} {n}")}});
            let (s, answer) = who.patch(&path, change).await;
            assert_eq!(s, StatusCode::OK, "{answer}");
        }
    }
    let entries = entries(&ctx, "finding", &id).await;
    assert_eq!(entries.len(), 3, "{entries:?}");
    assert_ne!(entries[1].1, entries[2].1);
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.6f");
    let then = format!("/api/v1/pentestprojects/{project}/history/{now}/findings/{id}/");
    let (_, then) = one.get(&then).await;
    assert_eq!(then["data"]["title"], "two 4", "{then}");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn changes_of_one_translation_are_in_the_history() {
    let Some(ctx) = context().await else { return };
    let mut admin = admin_mode(&ctx).await;
    let template = json!({"translations": [
        {"is_main": true, "language": "en-US", "data": {"title": "Weak password"}},
    ]});
    let (_, template) = admin.post("/api/v1/findingtemplates/", template).await;
    let id = text(&template["id"]);
    let translations = format!("/api/v1/findingtemplates/{id}/translations/");
    let new = json!({"language": "de-DE", "data": {"title": "Schwaches Kennwort"}});
    let (s, new) = admin.post(&translations, new).await;
    assert_eq!(s, StatusCode::CREATED, "{new}");
    let tid = text(&new["id"]);
    assert_eq!(types(&ctx, "template_translation", &tid).await, "+");
    assert_eq!(types(&ctx, "template", &id).await, "+~");

    let translation = format!("{translations}{tid}/");
    let change = json!({"data": {"title": "Schwaches Passwort"}});
    assert_eq!(admin.patch(&translation, change).await.0, StatusCode::OK);
    assert_eq!(types(&ctx, "template_translation", &tid).await, "+~");

    assert_eq!(admin.delete(&translation).await.0, StatusCode::NO_CONTENT);
    assert_eq!(types(&ctx, "template_translation", &tid).await, "+~-");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn it_stays_known_who_created_something() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut admin = admin_mode(&ctx).await;
    let project = new_project(&mut admin, "Thin").await;
    let findings = format!("/api/v1/pentestprojects/{project}/findings/");
    let (_, finding) = admin.post(&findings, json!({"data": {"title": "F"}})).await;
    let id = text(&finding["id"]);
    for title in ["A", "B"] {
        admin
            .patch(
                &format!("{findings}{id}/"),
                json!({"data": {"title": title}}),
            )
            .await;
        in_the_past(
            &ctx,
            "UPDATE history_entries SET window_start = window_start - interval '1 hour'",
        )
        .await;
    }
    assert_eq!(types(&ctx, "finding", &id).await, "+~~");
    in_the_past(
        &ctx,
        "UPDATE history_entries SET history_date = date_trunc('hour', now()) - interval '2 days' \
         + id * interval '1 second'",
    )
    .await;
    history::thin(&ctx).await.unwrap();
    assert_eq!(types(&ctx, "finding", &id).await, "+~");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn older_versions_of_a_template_keep_their_pictures() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut admin = admin_mode(&ctx).await;
    let translation = |title: &str, description: String| {
        json!({"translations": [{
            "is_main": true, "language": "en-US",
            "data": {"title": title, "description": description},
        }]})
    };
    let first = translation("Weak password", String::new());
    let (_, template) = admin.post("/api/v1/findingtemplates/", first).await;
    let base = format!("/api/v1/findingtemplates/{}/", text(&template["id"]));
    let mut names = Vec::new();
    for name in ["shown.png", "never.png"] {
        let file = Some(("file", name, &tiny_png()[..]));
        let (s, picture) = admin
            .post_multipart(&format!("{base}images/"), &[], file)
            .await;
        assert_eq!(s, StatusCode::CREATED, "{picture}");
        names.push(text(&picture["name"]));
    }
    let shown = format!("![](/images/name/{})", names[0]);
    let (s, answer) = admin
        .patch(&base, translation("Weak password", shown))
        .await;
    assert_eq!(s, StatusCode::OK, "{answer}");
    let then = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.6f");
    in_the_past(
        &ctx,
        "UPDATE history_entries SET window_start = window_start - interval '1 hour'",
    )
    .await;
    let without = translation("Weak password", String::new());
    assert_eq!(admin.patch(&base, without).await.0, StatusCode::OK);
    in_the_past(
        &ctx,
        "UPDATE stored_files SET created = now() - interval '9 days'",
    )
    .await;
    file_cleanup::run(&ctx).await.unwrap();

    let mut status = Vec::new();
    for name in &names {
        let path = format!("{base}history/{then}/images/name/{name}");
        status.push(admin.raw(Method::GET, &path, None).await.0);
    }
    assert_eq!(status, [StatusCode::OK, StatusCode::NOT_FOUND]);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn nothing_of_personal_notes_is_left_after_the_account() {
    let Some(ctx) = context().await else { return };
    let (name, password) = create_user(&ctx, false).await;
    let mut user = login(&ctx, &name, &password).await;
    let (_, me) = user.get("/api/v1/pentestusers/self/").await;
    let id = id_of(&text(&me["id"]));
    let notes = "/api/v1/pentestusers/self/notes/";
    let (s, note) = user.post(notes, json!({"title": "Private"})).await;
    assert_eq!(s, StatusCode::CREATED, "{note}");
    let addr = spawn_server(ctx.clone()).await;
    // Changes are kept for everybody who has the notes open.
    let ws = "/api/ws/pentestusers/self/notes/";
    let mut open = ws_connect_path(addr, ws, &user.cookies, &format!("http://{addr}")).await;
    recv(&mut open).await.unwrap();
    let change = json!({"text": "Nobody else should read this."});
    let path = format!("{notes}{}/", text(&note["id"]));
    assert_eq!(user.patch(&path, change).await.0, StatusCode::OK);
    let file = Some(("file", "private.png", &tiny_png()[..]));
    let (s, picture) = user
        .post_multipart("/api/v1/pentestusers/self/notes/upload/", &[], file)
        .await;
    assert_eq!(s, StatusCode::CREATED, "{picture}");
    drop(open);

    let mut admin = admin_mode(&ctx).await;
    let account = format!("/api/v1/pentestusers/{id}/");
    assert_eq!(admin.delete(&account).await.0, StatusCode::NO_CONTENT);
    for (table, column) in [
        ("notes", "owner_id"),
        ("collab_events", "related_id"),
        ("collab_pruned", "related_id"),
        ("stored_files", "owner_id"),
    ] {
        let left: i64 =
            sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE {column} = $1"))
                .bind(id)
                .fetch_one(&ctx.db.pool)
                .await
                .unwrap();
        assert_eq!(left, 0, "{table}");
    }
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn comments_move_with_their_field() {
    let Some(ctx) = context().await else { return };
    let mut admin = admin_mode(&ctx).await;
    let project = new_project(&mut admin, "Moved comment").await;
    let base = format!("/api/v1/pentestprojects/{project}");
    let (_, p) = admin.get(&format!("{base}/")).await;
    let design = format!("/api/v1/projecttypes/{}/", text(&p["project_type"]));
    let field = |id: &str| json!({"id": id, "type": "string", "label": id, "origin": "custom"});
    let title = json!({"id": "title", "type": "string", "label": "Title", "origin": "core", "required": true});
    let sections = |first: Value, second: Value| {
        json!({"report_sections": [
            {"id": "first", "label": "First", "fields": first},
            {"id": "second", "label": "Second", "fields": second},
        ]})
    };
    let fields = sections(json!([title, field("scope")]), json!([field("city")]));
    let (s, answer) = admin.patch(&design, fields).await;
    assert_eq!(s, StatusCode::OK, "{answer}");
    let mut ids = Vec::new();
    for path in ["sections.first.data.scope", "sections.first.data.title"] {
        let comment = json!({"path": path, "text": "Please check"});
        let (s, comment) = admin.post(&format!("{base}/comments/"), comment).await;
        assert_eq!(s, StatusCode::CREATED, "{comment}");
        ids.push(text(&comment["id"]));
    }
    let fields = sections(json!([title]), json!([field("city"), field("scope")]));
    let (s, answer) = admin.patch(&design, fields).await;
    assert_eq!(s, StatusCode::OK, "{answer}");
    let mut paths = Vec::new();
    for id in &ids {
        let (_, comment) = admin.get(&format!("{base}/comments/{id}/")).await;
        paths.push(text(&comment["path"]));
    }
    assert_eq!(
        paths,
        ["sections.second.data.scope", "sections.first.data.title"]
    );
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_translation_has_its_history_under_its_own_template() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut admin = admin_mode(&ctx).await;
    let mut templates = Vec::new();
    for title in ["Weak password", "Old software"] {
        let translation = |main: bool, language: &str| json!({"is_main": main, "language": language, "data": {"title": title}});
        let new =
            json!({"translations": [translation(true, "en-US"), translation(false, "de-DE")]});
        let (s, template) = admin.post("/api/v1/findingtemplates/", new).await;
        assert_eq!(s, StatusCode::CREATED, "{template}");
        templates.push(template);
    }
    let path = |template: &Value, translation: &Value| {
        let (id, tid) = (text(&template["id"]), text(&translation["id"]));
        format!("/api/v1/findingtemplates/{id}/translations/{tid}/history-timeline/")
    };
    let (own, other) = (&templates[0], &templates[1]);
    let german = &own["translations"][1];
    assert_eq!(admin.get(&path(own, german)).await.0, StatusCode::OK);
    assert_eq!(
        admin.get(&path(other, german)).await.0,
        StatusCode::NOT_FOUND
    );
    // It keeps its history when it is deleted.
    let base = format!("/api/v1/findingtemplates/{}/", text(&own["id"]));
    let only = json!({"translations": [own["translations"][0]]});
    assert_eq!(admin.patch(&base, only).await.0, StatusCode::OK);
    assert_eq!(admin.get(&path(own, german)).await.0, StatusCode::OK);
}
