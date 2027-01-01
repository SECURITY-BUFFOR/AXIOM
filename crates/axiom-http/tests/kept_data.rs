//! What people stored stays: changes that arrive at the same moment, designs that change below
//! a project, folders, and archives that ask for ids of others.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test kept_data -- --include-ignored`.

mod common;

use std::time::Duration;

use axiom_core::{AppContext, collab};
use axiom_db::sqlx;
use common::*;
use http::{Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

/// Runs a request of `c` while somebody else writes to the project, and `meanwhile` at the
/// end of that write.
async fn while_others_write(
    ctx: &AppContext,
    c: &mut Client,
    project: &str,
    request: (Method, &str, Value),
    meanwhile: &str,
) -> (StatusCode, Value) {
    let pid = id_of(project);
    let batch = collab::begin(ctx, pid).await.unwrap();
    let (method, path, body) = request;
    let path = format!("/api/v1/pentestprojects/{project}/{path}");
    let other = async {
        // Time enough to arrive at the lock.
        tokio::time::sleep(Duration::from_millis(400)).await;
        sqlx::query(meanwhile)
            .bind(pid)
            .execute(&ctx.db.pool)
            .await
            .unwrap();
        batch.commit(ctx).await.unwrap();
    };
    let ((status, answer, _), ()) = tokio::join!(c.call(method, &path, Some(body), &[]), other);
    (status, answer)
}

const FINISH: &str = "UPDATE projects SET readonly = true, finished = now() WHERE id = $1";

/// The archive with another id for the project in it.
async fn with_id(archive: &[u8], old: &str, new: &str) -> Vec<u8> {
    use std::io::Read;
    let mut from = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    let mut to = axiom_core::import_export::ArchiveWriter::start();
    for entry in from.entries().unwrap() {
        let mut entry = entry.unwrap();
        let path = entry.path().unwrap().to_string_lossy().replace(old, new);
        let mut content = Vec::new();
        entry.read_to_end(&mut content).unwrap();
        if path == format!("{new}.json") {
            let json = String::from_utf8(content).unwrap().replace(old, new);
            content = json.into_bytes();
        }
        to.add_file(&path, content).await;
    }
    to.finish().await.unwrap()
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn settings_that_were_saved_late_keep_what_others_changed() {
    let Some(ctx) = context().await else { return };
    let mut a = admin_mode(&ctx).await;
    let pid = new_project(&mut a, "Late").await;
    let tags = (Method::PATCH, "", json!({"tags": ["web"]}));
    let (s, saved) = while_others_write(&ctx, &mut a, &pid, tags, FINISH).await;
    assert_eq!(s, StatusCode::OK, "{saved}");
    let (_, p) = a.get(&format!("/api/v1/pentestprojects/{pid}/")).await;
    assert_eq!(p["readonly"], true, "it is finished: {p}");
    assert_eq!(p["tags"], json!(["web"]));

    let meanwhile = "UPDATE projects SET tags = '{external}' WHERE id = $1";
    let reopen = (Method::PATCH, "readonly/", json!({"readonly": false}));
    let (s, saved) = while_others_write(&ctx, &mut a, &pid, reopen, meanwhile).await;
    assert_eq!(s, StatusCode::OK, "{saved}");
    let (_, p) = a.get(&format!("/api/v1/pentestprojects/{pid}/")).await;
    assert_eq!(p["readonly"], false);
    assert_eq!(p["tags"], json!(["external"]), "tags of somebody else");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_finished_project_takes_no_change_that_was_waiting() {
    let Some(ctx) = context().await else { return };
    let mut a = admin_mode(&ctx).await;
    let pid = new_project(&mut a, "Finished").await;
    let base = format!("/api/v1/pentestprojects/{pid}");
    let new = json!({"data": {"title": "Before"}});
    let (_, finding) = a.post(&format!("{base}/findings/"), new).await;
    let finding = format!("findings/{}/", text(&finding["id"]));
    let (_, note) = a
        .post(&format!("{base}/notes/"), json!({"title": "Before"}))
        .await;
    let note = format!("notes/{}/", text(&note["id"]));
    let late = |title: &str| json!({"title": title, "text": title, "data": {"title": title}});
    for (method, path) in [
        (Method::PATCH, finding.as_str()),
        (Method::POST, "findings/"),
        (Method::DELETE, finding.as_str()),
        (Method::PATCH, note.as_str()),
        (Method::POST, "notes/"),
        (Method::DELETE, note.as_str()),
        (Method::POST, "fieldwork/folders/"),
        (Method::POST, "customize-projecttype/"),
    ] {
        let name = format!("{method} {path}");
        let body = match path {
            "fieldwork/folders/" => json!({"name": "late"}),
            _ => late("Late"),
        };
        let request = (method, path, body);
        let (s, answer) = while_others_write(&ctx, &mut a, &pid, request, FINISH).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{name}: {answer}");
        sqlx::query("UPDATE projects SET readonly = false, finished = NULL WHERE id = $1")
            .bind(id_of(&pid))
            .execute(&ctx.db.pool)
            .await
            .unwrap();
    }
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_design_that_is_customized_twice_at_once_keeps_its_files() {
    let Some(ctx) = context().await else { return };
    let mut a = admin_mode(&ctx).await;
    let design = json!({"name": "With a logo", "scope": "global"});
    let (_, design) = a.post("/api/v1/projecttypes/", design).await;
    let assets = format!("/api/v1/projecttypes/{}/assets/", text(&design["id"]));
    let logo = Some(("file", "logo.png", &tiny_png()[..]));
    let (s, stored) = a
        .post_multipart(&assets, &[("name", "logo.png")], logo)
        .await;
    assert_eq!(s, StatusCode::CREATED, "{stored}");
    let project = json!({"name": "Twice", "project_type": design["id"]});
    let (_, project) = a.post("/api/v1/pentestprojects/", project).await;
    let pid = text(&project["id"]);
    let path = format!("/api/v1/pentestprojects/{pid}/customize-projecttype/");
    let mut b = Client::new(ctx.clone());
    b.cookies = a.cookies.clone();
    let (one, two) = tokio::join!(a.post(&path, json!({})), b.post(&path, json!({})));
    assert_eq!(
        (one.0, two.0),
        (StatusCode::OK, StatusCode::OK),
        "{one:?} {two:?}"
    );

    let (_, project) = a.get(&format!("/api/v1/pentestprojects/{pid}/")).await;
    let assets = format!(
        "/api/v1/projecttypes/{}/assets/",
        text(&project["project_type"])
    );
    let (_, files) = a.get(&assets).await;
    assert_eq!(files.as_array().map(Vec::len), Some(1), "the logo: {files}");
    let copies: i64 = sqlx::query_scalar("SELECT count(*) FROM designs WHERE project_id = $1")
        .bind(id_of(&pid))
        .fetch_one(&ctx.db.pool)
        .await
        .unwrap();
    assert_eq!(copies, 1, "one design of the project");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn an_imported_project_does_not_get_the_id_of_a_user() {
    let Some(ctx) = context().await else { return };
    let mut a = admin_mode(&ctx).await;
    let pid = new_project(&mut a, "Taken").await;
    let (victim, _) = create_user(&ctx, false).await;
    let victim = axiom_db::users::by_username(&ctx.db.pool, &victim)
        .await
        .unwrap()
        .unwrap()
        .id;
    let export = format!("/api/v1/pentestprojects/{pid}/export/");
    let (_, archive, _) = a.raw(Method::POST, &export, Some(json!({}))).await;
    let archive = with_id(&archive, &pid, &victim.to_string()).await;
    let path = "/api/v1/pentestprojects/import/";
    let file = Some(("file", "p.tar.gz", &archive[..]));
    let (s, created) = a.post_multipart(path, &[("keep_ids", "true")], file).await;
    assert_eq!(s, StatusCode::CREATED, "{created}");
    assert_ne!(created[0]["id"], victim.to_string());
}

async fn folder(c: &mut Client, base: &str, name: &str) -> String {
    let (s, f) = c
        .post(&format!("{base}/folders/"), json!({"name": name}))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{f}");
    text(&f["id"])
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn folders_moved_into_each_other_at_once_stay_a_tree() {
    let Some(ctx) = context().await else { return };
    let mut a = admin_mode(&ctx).await;
    let pid = new_project(&mut a, "Moves").await;
    let base = format!("/api/v1/pentestprojects/{pid}/fieldwork");
    let mut b = Client::new(ctx.clone());
    b.cookies = a.cookies.clone();
    for round in 0..10 {
        let one = folder(&mut a, &base, &format!("one {round}")).await;
        let two = folder(&mut a, &base, &format!("two {round}")).await;
        let (into_two, into_one) = (json!({"parent": two}), json!({"parent": one}));
        let paths = [format!("{base}/{one}/"), format!("{base}/{two}/")];
        let (x, y) = tokio::join!(a.patch(&paths[0], into_two), b.patch(&paths[1], into_one));
        let moved = [x.0, y.0].iter().filter(|s| s.is_success()).count();
        assert_eq!(moved, 1, "round {round}: {x:?} {y:?}");
    }
    let name = |n: &str| json!({"name": n});
    let path = format!("{base}/folders/");
    let (x, y) = tokio::join!(a.post(&path, name("same")), b.post(&path, name("same")));
    let made = [x.0, y.0].iter().filter(|s| s.is_success()).count();
    assert_eq!(made, 1, "one folder of a name: {x:?} {y:?}");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_loop_of_folders_ends_nothing_but_itself() {
    let Some(ctx) = context().await else { return };
    let mut a = admin_mode(&ctx).await;
    let pid = new_project(&mut a, "Loop").await;
    let base = format!("/api/v1/pentestprojects/{pid}/fieldwork");
    let one = folder(&mut a, &base, "one").await;
    let two = folder(&mut a, &base, "two").await;
    for (id, parent) in [(&one, &two), (&two, &one)] {
        sqlx::query("UPDATE fieldwork_items SET parent_id = $2 WHERE id = $1")
            .bind(id_of(id))
            .bind(id_of(parent))
            .execute(&ctx.db.pool)
            .await
            .unwrap();
    }
    let mut tx = ctx.db.pool.begin().await.unwrap();
    sqlx::query("SET LOCAL statement_timeout = '3s'")
        .execute(&mut *tx)
        .await
        .unwrap();
    let below = axiom_db::fieldwork::subtree(&mut *tx, id_of(&pid), id_of(&one)).await;
    assert_eq!(below.expect("ends by itself").len(), 2);
    drop(tx);
    // Downloading everything ends as well, and so does deleting.
    let (s, _, _) = a.raw(Method::GET, &format!("{base}/archive/"), None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, answer) = a.delete(&format!("{base}/{one}/")).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{answer}");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_note_with_a_move_that_is_refused_stays_as_it_was() {
    let Some(ctx) = context().await else { return };
    let mut a = admin_mode(&ctx).await;
    let pid = new_project(&mut a, "Refused").await;
    let notes = format!("/api/v1/pentestprojects/{pid}/notes/");
    let (_, note) = a.post(&notes, json!({"title": "N", "text": "old"})).await;
    let path = format!("{notes}{}/", text(&note["id"]));
    for parent in [Uuid::new_v4().to_string(), text(&note["id"])] {
        let change = json!({"text": "new", "parent": parent});
        let (s, answer) = a.patch(&path, change).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{answer}");
        let (_, now) = a.get(&path).await;
        assert_eq!(now["text"], "old", "nothing of a refused change is kept");
    }
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_project_follows_the_fields_of_its_own_design() {
    let Some(ctx) = context().await else { return };
    let mut a = admin_mode(&ctx).await;
    let pid = new_project(&mut a, "Own design").await;
    let base = format!("/api/v1/pentestprojects/{pid}");
    let (_, project) = a.get(&format!("{base}/")).await;
    let design_path = format!("/api/v1/projecttypes/{}/", text(&project["project_type"]));
    let field = |id: &str, kind: &str| json!({"id": id, "type": kind, "label": id, "origin": "custom", "required": false});
    let title = json!({"id": "title", "type": "string", "label": "Title", "origin": "core", "required": true});
    let sections = json!([
        {"id": "first", "label": "First", "fields": [title, field("client", "string"), field("scope", "string")]},
        {"id": "second", "label": "Second", "fields": [field("city", "string")]},
    ]);
    let findings = json!([title, field("effort", "string")]);
    let fields =
        json!({"report_sections": sections, "finding_fields": findings, "finding_ordering": []});
    let (s, design) = a.patch(&design_path, fields).await;
    assert_eq!(s, StatusCode::OK, "{design}");
    let first = format!("{base}/sections/first/");
    let data = json!({"data": {"client": "ACME", "scope": "all"}});
    let (s, answer) = a.patch(&first, data).await;
    assert_eq!(s, StatusCode::OK, "a new section can be written: {answer}");
    let finding = json!({"data": {"title": "F", "effort": "high"}});
    let (_, finding) = a.post(&format!("{base}/findings/"), finding).await;
    let finding = format!("{base}/findings/{}/", text(&finding["id"]));

    // `scope` moves to the second section, `effort` becomes a number.
    let sections = json!([
        {"id": "first", "label": "First", "fields": [title, field("client", "string")]},
        {"id": "second", "label": "Second", "fields": [field("city", "string"), field("scope", "string")]},
    ]);
    let findings = json!([title, field("effort", "number")]);
    let fields =
        json!({"report_sections": sections, "finding_fields": findings, "finding_ordering": []});
    let (s, design) = a.patch(&design_path, fields).await;
    assert_eq!(s, StatusCode::OK, "{design}");
    let (_, second) = a.get(&format!("{base}/sections/second/")).await;
    assert_eq!(
        second["data"]["scope"], "all",
        "the value moves with its field"
    );
    let (_, first) = a.get(&first).await;
    assert_eq!(first["data"]["client"], "ACME", "{first}");
    let (s, saved) = a
        .patch(&finding, json!({"data": {"title": "Renamed"}}))
        .await;
    assert_eq!(
        s,
        StatusCode::OK,
        "a finding with an old value can be saved: {saved}"
    );
    assert_eq!(saved["data"]["title"], "Renamed");
}

/// A design with these fields for findings.
async fn design_with(c: &mut Client, fields: Value) -> String {
    let title = json!({"id": "title", "type": "string", "label": "Title", "origin": "core", "required": true});
    let mut all = vec![title];
    all.extend(fields.as_array().unwrap().iter().cloned());
    let design = json!({"name": "Fields", "scope": "global"});
    let (_, design) = c.post("/api/v1/projecttypes/", design).await;
    let id = text(&design["id"]);
    let fields = json!({"finding_fields": all, "finding_ordering": []});
    let path = format!("/api/v1/projecttypes/{id}/");
    let (s, answer) = c.patch(&path, fields).await;
    assert_eq!(s, StatusCode::OK, "{answer}");
    id
}

fn hosts(kind_of_port: &str) -> Value {
    json!({"id": "hosts", "type": "list", "label": "Hosts", "origin": "custom", "required": false,
    "items": {"id": "", "type": "object", "label": "", "properties": [
        {"id": "name", "type": "string", "label": "Name"},
        {"id": "port", "type": kind_of_port, "label": "Port"},
    ]}})
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn another_design_keeps_what_fits_and_the_first_one_brings_the_rest_back() {
    let Some(ctx) = context().await else { return };
    let mut a = admin_mode(&ctx).await;
    let due = |kind: &str| json!({"id": "due", "type": kind, "label": "Due", "origin": "custom", "required": false});
    let texts = design_with(&mut a, json!([hosts("string"), due("string")])).await;
    let numbers = design_with(&mut a, json!([hosts("number"), due("date")])).await;
    let project = json!({"name": "Between designs", "project_type": texts});
    let (_, project) = a.post("/api/v1/pentestprojects/", project).await;
    let base = format!("/api/v1/pentestprojects/{}", text(&project["id"]));
    let written = json!([{"name": "one", "port": "http"}, {"name": "two", "port": "0443"}]);
    let data = json!({"data": {"title": "F", "hosts": written, "due": "Q3 2026"}});
    let mut findings = Vec::new();
    for _ in 0..2 {
        let (s, f) = a.post(&format!("{base}/findings/"), data.clone()).await;
        assert_eq!(s, StatusCode::CREATED, "{f}");
        findings.push(format!("{base}/findings/{}/", text(&f["id"])));
    }

    let (s, answer) = a
        .patch(&format!("{base}/"), json!({"project_type": numbers}))
        .await;
    assert_eq!(s, StatusCode::OK, "{answer}");
    let (_, f) = a.get(&findings[0]).await;
    let fits = json!([{"name": "one", "port": null}, {"name": "two", "port": 443}]);
    assert_eq!(f["data"]["hosts"], fits, "only what does not fit is gone");
    assert_eq!(f["data"]["due"], Value::Null);
    let (s, answer) = a
        .patch(&findings[0], json!({"data": {"title": "New"}}))
        .await;
    assert_eq!(s, StatusCode::OK, "it can be saved: {answer}");
    let (s, answer) = a
        .patch(&findings[1], json!({"data": {"due": "2026-09-30"}}))
        .await;
    assert_eq!(s, StatusCode::OK, "{answer}");

    let (s, answer) = a
        .patch(&format!("{base}/"), json!({"project_type": texts}))
        .await;
    assert_eq!(s, StatusCode::OK, "{answer}");
    let (_, f) = a.get(&findings[0]).await;
    assert_eq!(f["data"]["hosts"], written, "as it was typed");
    assert_eq!(f["data"]["due"], "Q3 2026");
    let (_, f) = a.get(&findings[1]).await;
    assert_eq!(f["data"]["due"], "2026-09-30", "what was typed later stays");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn an_object_field_that_is_new_in_the_design_can_be_filled_in() {
    let Some(ctx) = context().await else { return };
    let mut a = admin_mode(&ctx).await;
    let pid = new_project(&mut a, "New object").await;
    let base = format!("/api/v1/pentestprojects/{pid}");
    let (_, finding) = a
        .post(
            &format!("{base}/findings/"),
            json!({"data": {"title": "F"}}),
        )
        .await;
    let finding = format!("{base}/findings/{}/", text(&finding["id"]));
    let (_, project) = a.get(&format!("{base}/")).await;
    let contact = json!({"id": "contact", "type": "object", "label": "Contact", "origin": "custom", "properties": [
        {"id": "name", "type": "string", "label": "Name"},
    ]});
    let title = json!({"id": "title", "type": "string", "label": "Title", "origin": "core", "required": true});
    let fields = json!({"finding_fields": [title, contact], "finding_ordering": []});
    let design = format!("/api/v1/projecttypes/{}/", text(&project["project_type"]));
    let (s, answer) = a.patch(&design, fields).await;
    assert_eq!(s, StatusCode::OK, "{answer}");
    let (_, f) = a.get(&finding).await;
    assert!(
        f["data"]["contact"].is_object(),
        "its fields can be typed into: {f}"
    );
}

/// A picture of one pixel.
fn pixel(color: [u8; 3]) -> Vec<u8> {
    use std::io::Write;
    let mut data = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    data.write_all(&[0, color[0], color[1], color[2]]).unwrap();
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let header = [0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0];
    for (kind, content) in [
        (b"IHDR", header.to_vec()),
        (b"IDAT", data.finish().unwrap()),
        (b"IEND", Vec::new()),
    ] {
        let mut sum = flate2::Crc::new();
        sum.update(kind);
        sum.update(&content);
        png.extend((content.len() as u32).to_be_bytes());
        png.extend(kind);
        png.extend(content);
        png.extend(sum.sum().to_be_bytes());
    }
    png
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_finding_from_a_template_shows_the_picture_of_the_template() {
    let Some(ctx) = context().await else { return };
    let mut admin = admin_mode(&ctx).await;
    let project = new_project(&mut admin, "Two pictures of one name").await;
    let (_, project_json) = admin
        .get(&format!("/api/v1/pentestprojects/{project}/"))
        .await;
    let link = "![Proof](/images/name/proof.png)";
    let translation = json!({
        "is_main": true, "language": project_json["language"],
        "data": {"title": "From a template", "description": link},
    });
    let (s, template) = admin
        .post(
            "/api/v1/findingtemplates/",
            json!({"translations": [translation]}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{template}");
    let template = text(&template["id"]);
    let of_project = format!("/api/v1/pentestprojects/{project}");
    let (red, blue) = (pixel([255, 0, 0]), pixel([0, 0, 255]));
    for (path, picture) in [
        (format!("/api/v1/findingtemplates/{template}/images/"), &red),
        (format!("{of_project}/images/"), &blue),
    ] {
        let file = Some(("file", "proof.png", &picture[..]));
        let (s, stored) = admin
            .post_multipart(&path, &[("name", "proof.png")], file)
            .await;
        assert_eq!(s, StatusCode::CREATED, "{stored}");
        assert_eq!(stored["name"], "proof.png");
    }

    let findings = format!("{of_project}/findings/fromtemplate/");
    // What the caller adds means the pictures of the project.
    let given = json!({"template": template, "data": {"recommendation": link}});
    let (s, finding) = admin.post(&findings, given).await;
    assert_eq!(s, StatusCode::CREATED, "{finding}");
    for (field, picture) in [("description", red), ("recommendation", blue)] {
        let written = text(&finding["data"][field]);
        let name = written.rsplit('/').next().unwrap().trim_end_matches(')');
        let path = format!("{of_project}/images/name/{name}");
        let (s, found, _) = admin.raw(Method::GET, &path, None).await;
        assert_eq!(s, StatusCode::OK, "{written}");
        assert!(found == picture, "{field}: {written}");
    }
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_copy_keeps_its_pictures_when_the_original_loses_them() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut admin = admin_mode(&ctx).await;
    let project = new_project(&mut admin, "Original").await;
    upload_picture(&mut admin, &project, "scan.png").await;
    let images = format!("/api/v1/pentestprojects/{project}/images/");
    let (_, all) = admin.get(&images).await;
    let picture = format!("{images}{}/", text(&all[0]["id"]));
    // Time enough for the other request while the row of the copy is written.
    sqlx::raw_sql(
        "CREATE FUNCTION slowly() RETURNS trigger LANGUAGE plpgsql AS \
         'BEGIN PERFORM pg_sleep(1); RETURN NEW; END'; \
         CREATE TRIGGER slowly BEFORE INSERT ON stored_files FOR EACH ROW EXECUTE FUNCTION slowly()",
    )
    .execute(&ctx.db.pool)
    .await
    .unwrap();
    let mut other = admin_mode(&ctx).await;
    let copy = format!("/api/v1/pentestprojects/{project}/copy/");
    let ((s, copy), ()) = tokio::join!(admin.post(&copy, json!({})), async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(other.delete(&picture).await.0, StatusCode::NO_CONTENT);
    });
    assert_eq!(s, StatusCode::CREATED, "{copy}");

    let images = format!("/api/v1/pentestprojects/{}/images/", text(&copy["id"]));
    let (_, all) = other.get(&images).await;
    for picture in all.as_array().unwrap() {
        let path = format!("{images}name/{}", text(&picture["name"]));
        let (s, _, _) = other.raw(Method::GET, &path, None).await;
        assert_eq!(s, StatusCode::OK, "{picture}");
    }
    assert_eq!(all.as_array().unwrap().len(), 1);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_damaged_project_does_not_stop_the_search() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut admin = admin_mode(&ctx).await;
    let damaged = new_project(&mut admin, "Damaged zanzibar").await;
    sqlx::query("UPDATE sections SET data = 'x' WHERE project_id = $1")
        .bind(id_of(&damaged))
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    let whole = new_project(&mut admin, "Whole zanzibar").await;
    let (s, found) = admin.get("/api/v1/pentestprojects/?search=zanzibar").await;
    assert_eq!(s, StatusCode::OK, "{found}");
    let ids: Vec<&Value> = found["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| &p["id"])
        .collect();
    assert!(ids.contains(&&json!(whole)), "{found}");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_copy_that_fails_leaves_nothing_behind() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut admin = admin_mode(&ctx).await;
    let damaged = new_project(&mut admin, "Damaged").await;
    sqlx::query("UPDATE sections SET data = 'x' WHERE project_id = $1")
        .bind(id_of(&damaged))
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    let copy = format!("/api/v1/pentestprojects/{damaged}/copy/");
    let (s, answer) = admin.post(&copy, json!({})).await;
    assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
    let (_, all) = admin.get("/api/v1/pentestprojects/").await;
    assert_eq!(all["results"].as_array().unwrap().len(), 1, "{all}");
    let designs: i64 = sqlx::query_scalar("SELECT count(*) FROM designs WHERE scope = 'project'")
        .fetch_one(&ctx.db.pool)
        .await
        .unwrap();
    assert_eq!(designs, 1);
}
