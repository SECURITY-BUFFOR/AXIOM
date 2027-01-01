//! Designs, projects, findings, templates and files beyond the smoke flow: visibility,
//! membership and assignment notifications, edit locks, changing and customising a project's
//! design (data of removed fields is kept), manual order, finished projects, upload names.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test reporting -- --include-ignored`.

mod common;

use common::*;
use http::{Method, StatusCode};
use serde_json::{Value, json};

async fn admin(ctx: &axiom_core::AppContext) -> (Client, String) {
    let (name, pw) = create_user(ctx, true).await;
    let mut a = Client::new(ctx.clone());
    for _ in 0..2 {
        a.post(
            "/api/v1/auth/login/",
            json!({"username": &name, "password": &pw}),
        )
        .await;
    }
    assert_eq!(
        a.post("/api/v1/pentestusers/self/admin/enable/", json!({}))
            .await
            .0,
        StatusCode::OK
    );
    let (_, me) = a.get("/api/v1/pentestusers/self/").await;
    (a, me["id"].as_str().unwrap().to_string())
}

async fn user(ctx: &axiom_core::AppContext) -> (Client, String) {
    let (name, pw) = create_user(ctx, false).await;
    let mut c = login(ctx, &name, &pw).await;
    let (_, me) = c.get("/api/v1/pentestusers/self/").await;
    (c, me["id"].as_str().unwrap().to_string())
}

async fn put(c: &mut Client, path: &str, body: Value) -> (StatusCode, Value) {
    let (s, v, _) = c.call(Method::PUT, path, Some(body), &[]).await;
    (s, v)
}

fn ids(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn designs_projects_and_permissions() {
    let Some(ctx) = context().await else { return };
    let (mut a, a_id) = admin(&ctx).await;
    let (mut b, b_id) = user(&ctx).await;
    let (mut c, c_id) = user(&ctx).await;

    // A global design with a custom finding field.
    let (s, d) = a
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "Domain Design", "scope": "global", "tags": ["dom"]}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{d}");
    let did = d["id"].as_str().unwrap().to_string();
    let mut ff = d["finding_fields"].clone();
    ff.as_array_mut()
        .unwrap()
        .push(json!({"id": "custom_note", "type": "string", "label": "Note"}));
    let (s, body) = a
        .patch(
            &format!("/api/v1/projecttypes/{did}/"),
            json!({"finding_fields": ff}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    // Invalid definitions are refused with the location.
    let (s, body) = a
        .patch(
            &format!("/api/v1/projecttypes/{did}/"),
            json!({"finding_fields": [{"id": "title", "type": "enum", "label": "T", "choices": []}]}),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["finding_fields"].is_array(), "{body}");
    let (_, tags) = a.get("/api/v1/projecttypes/tags/").await;
    assert!(tags.as_array().unwrap().iter().any(|t| t == "dom"));

    // Plain users cannot create global designs, nor private ones unless enabled.
    assert_eq!(
        c.post(
            "/api/v1/projecttypes/",
            json!({"name": "x", "scope": "global"})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );

    // Project with two members: B is notified.
    let (s, p) = a
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "Domain Project", "project_type": did, "language": "en-US",
                   "members": [{"id": a_id, "roles": ["lead"]}, {"id": b_id, "roles": ["pentester"]}]}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{p}");
    let pid = p["id"].as_str().unwrap().to_string();
    let snapshot = p["project_type"].as_str().unwrap().to_string();
    let (_, notes) = b.get("/api/v1/pentestusers/self/notifications/").await;
    assert!(
        notes
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["type"] == "member" && n["project"] == pid.as_str()),
        "{notes}"
    );
    let (_, audit) = a
        .get("/api/v1/utils/auditlog/?type=project.member.added")
        .await;
    assert!(
        audit["results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["data"]["project"]["id"] == pid.as_str()),
        "{audit}"
    );

    // Outsiders see neither the project nor its design copy; global designs are public.
    assert_eq!(
        c.get(&format!("/api/v1/pentestprojects/{pid}/")).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.get(&format!("/api/v1/projecttypes/{snapshot}/")).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.get(&format!("/api/v1/projecttypes/{did}/")).await.0,
        StatusCode::OK
    );
    let (_, list) = c.get("/api/v1/pentestprojects/").await;
    assert!(!ids(&list["results"]).contains(&pid));
    assert_eq!(
        b.get(&format!("/api/v1/projecttypes/{snapshot}/")).await.0,
        StatusCode::OK
    );

    // Findings: member B creates one (assigned to B), A assigns it back and forth.
    let findings = format!("/api/v1/pentestprojects/{pid}/findings");
    let (s, f1) = b
        .post(
            &format!("{findings}/"),
            json!({"data": {"title": "Kept note", "custom_note": "keep me",
                 "cvss": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:L/I:N/A:N"}}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{f1}");
    assert_eq!(f1["assignee"]["id"], b_id.as_str());
    let f1_id = f1["id"].as_str().unwrap().to_string();
    let (s, body) = a
        .patch(&format!("{findings}/{f1_id}/"), json!({"assignee": c_id}))
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "only members: {body}");
    a.patch(&format!("{findings}/{f1_id}/"), json!({"assignee": a_id}))
        .await;
    let (s, body) = a
        .patch(
            &format!("{findings}/{f1_id}/"),
            json!({"assignee": b_id, "status": "finished"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "finished");
    let (_, notes) = b.get("/api/v1/pentestusers/self/notifications/").await;
    let assigned = notes
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["type"] == "assigned")
        .expect("assignment notification");
    assert!(
        assigned["content"]["link_url"]
            .as_str()
            .unwrap()
            .ends_with(&format!("reporting/findings/{f1_id}"))
    );
    assert_eq!(
        a.patch(
            &format!("{findings}/{f1_id}/"),
            json!({"status": "nonsense"})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );

    // Change the design to one without the custom field: the value is hidden but kept.
    let (_, d2) = a
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "Plain Design", "scope": "global"}),
        )
        .await;
    let d2id = d2["id"].as_str().unwrap().to_string();
    let (s, p2) = b
        .patch(
            &format!("/api/v1/pentestprojects/{pid}/"),
            json!({"project_type": d2id}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{p2}");
    let new_snapshot = p2["project_type"].as_str().unwrap().to_string();
    assert_ne!(new_snapshot, d2id);
    assert!(
        p2["findings"][0]["data"].get("custom_note").is_none(),
        "{p2}"
    );
    assert_eq!(
        a.get(&format!("/api/v1/projecttypes/{snapshot}/")).await.0,
        StatusCode::NOT_FOUND
    );
    let (_, p3) = b
        .patch(
            &format!("/api/v1/pentestprojects/{pid}/"),
            json!({"project_type": did}),
        )
        .await;
    assert_eq!(p3["findings"][0]["data"]["custom_note"], "keep me", "{p3}");
    let (_, orig) = a.get(&format!("/api/v1/projecttypes/{did}/")).await;
    assert_eq!(orig["usage_count"], 2);

    // The project has its own copy of the design, which members may change.
    let (s, p4) = b
        .post(
            &format!("/api/v1/pentestprojects/{pid}/customize-projecttype/"),
            json!({}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{p4}");
    let custom = p4["project_type"].as_str().unwrap().to_string();
    let (_, cd) = b.get(&format!("/api/v1/projecttypes/{custom}/")).await;
    assert_eq!(cd["source"], "customized");
    assert_eq!(cd["scope"], "project");
    let mut ff = cd["finding_fields"].clone();
    ff.as_array_mut()
        .unwrap()
        .push(json!({"id": "extra", "type": "number", "label": "Extra"}));
    let (s, body) = b
        .patch(
            &format!("/api/v1/projecttypes/{custom}/"),
            json!({"finding_fields": ff}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    let (_, f) = b.get(&format!("{findings}/{f1_id}/")).await;
    assert!(f["data"].get("extra").is_some(), "{f}");

    // Edit locks: B (now a designer) cannot change the design while A holds the lock.
    a.patch(
        &format!("/api/v1/pentestusers/{b_id}/"),
        json!({"is_designer": true}),
    )
    .await;
    let (s, _) = a
        .post(&format!("/api/v1/projecttypes/{did}/lock/"), json!({}))
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let (s, _) = a
        .post(&format!("/api/v1/projecttypes/{did}/lock/"), json!({}))
        .await;
    assert_eq!(s, StatusCode::OK, "renewing");
    let (s, body) = b
        .patch(
            &format!("/api/v1/projecttypes/{did}/"),
            json!({"name": "taken"}),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "locked");
    assert_eq!(
        b.post(&format!("/api/v1/projecttypes/{did}/lock/"), json!({}))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    a.post(&format!("/api/v1/projecttypes/{did}/unlock/"), json!({}))
        .await;
    assert_eq!(
        b.post(&format!("/api/v1/projecttypes/{did}/lock/"), json!({}))
            .await
            .0,
        StatusCode::CREATED
    );
    let (_, d) = a.get(&format!("/api/v1/projecttypes/{did}/")).await;
    assert_eq!(d["lock_info"]["user"]["id"], b_id.as_str());
    b.post(&format!("/api/v1/projecttypes/{did}/unlock/"), json!({}))
        .await;

    // Copy of a design.
    let (s, copy) = a
        .post(&format!("/api/v1/projecttypes/{did}/copy/"), json!({}))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{copy}");
    assert_eq!(copy["name"], "Copy of Domain Design");
    assert_eq!(copy["copy_of"], did.as_str());

    // Manual order.
    let (_, f2) = b
        .post(
            &format!("{findings}/"),
            json!({"data": {"title": "Critical one",
        "cvss": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"}}),
        )
        .await;
    let (_, f3) = b
        .post(
            &format!("{findings}/"),
            json!({"data": {"title": "No score"}}),
        )
        .await;
    let (f2_id, f3_id) = (
        f2["id"].as_str().unwrap().to_string(),
        f3["id"].as_str().unwrap().to_string(),
    );
    let (_, list) = b.get(&format!("{findings}/")).await;
    assert_eq!(
        ids(&list),
        vec![f2_id.clone(), f1_id.clone(), f3_id.clone()],
        "design order"
    );
    b.post(
        &format!("{findings}/sort/"),
        json!([{"id": f3_id, "order": 1}, {"id": f1_id, "order": 2}, {"id": f2_id, "order": 3}]),
    )
    .await;
    let (_, list) = b.get(&format!("{findings}/")).await;
    assert_eq!(ids(&list)[0], f2_id, "manual order only when enabled");
    b.patch(
        &format!("/api/v1/pentestprojects/{pid}/"),
        json!({"override_finding_order": true}),
    )
    .await;
    let (_, list) = b.get(&format!("{findings}/")).await;
    assert_eq!(
        ids(&list),
        vec![f3_id.clone(), f1_id.clone(), f2_id.clone()]
    );

    // Uploads: names unique per project, delete by id.
    let images = format!("/api/v1/pentestprojects/{pid}/images");
    let (_, i1) = b
        .post_multipart(
            &format!("{images}/"),
            &[("name", "shot.png")],
            Some(("file", "x.png", &tiny_png())),
        )
        .await;
    let (_, i2) = b
        .post_multipart(
            &format!("{images}/"),
            &[("name", "shot.png")],
            Some(("file", "x.png", &tiny_png())),
        )
        .await;
    assert_eq!(i1["name"], "shot.png");
    assert_eq!(i2["name"], "shot-2.png");
    assert_eq!(i2["resource"], "/images/name/shot-2.png");
    let (_, all) = b.get(&format!("{images}/")).await;
    assert_eq!(all.as_array().unwrap().len(), 2);
    assert_eq!(
        b.raw(
            Method::GET,
            &format!("{images}/{}/", i1["id"].as_str().unwrap()),
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        b.delete(&format!("{images}/{}/", i1["id"].as_str().unwrap()))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        b.raw(Method::GET, &format!("{images}/name/shot.png"), None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(c.get(&format!("{images}/")).await.0, StatusCode::NOT_FOUND);

    // Finished projects: content is frozen, settings are not; reopening works.
    assert_eq!(
        put(
            &mut b,
            &format!("/api/v1/pentestprojects/{pid}/readonly/"),
            json!({"readonly": true})
        )
        .await
        .0,
        StatusCode::OK
    );
    let (_, ro) = b
        .get(&format!("/api/v1/pentestprojects/{pid}/readonly/"))
        .await;
    assert_eq!(ro["readonly"], true);
    let (s, _) = b
        .patch(
            &format!("/api/v1/pentestprojects/{pid}/sections/scope/"),
            json!({"data": {"duration": "1 day"}}),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = b
        .post_multipart(
            &format!("{images}/"),
            &[],
            Some(("file", "x.png", &tiny_png())),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(
        b.patch(
            &format!("/api/v1/pentestprojects/{pid}/"),
            json!({"name": "Renamed"})
        )
        .await
        .0,
        StatusCode::OK
    );
    let (_, an) = a.get("/api/v1/pentestusers/self/notifications/").await;
    assert!(
        an.as_array()
            .unwrap()
            .iter()
            .any(|n| n["type"] == "finished" && n["project"] == pid.as_str())
    );
    put(
        &mut b,
        &format!("/api/v1/pentestprojects/{pid}/readonly/"),
        json!({"readonly": false}),
    )
    .await;
    let (s, sec) = b
        .patch(
            &format!("/api/v1/pentestprojects/{pid}/sections/scope/"),
            json!({"data": {"duration": "1 day"}, "assignee": a_id}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{sec}");
    assert_eq!(sec["assignee"]["id"], a_id.as_str());
    assert_eq!(sec["fields"][0], "scope");

    // Templates: field definition from global designs, translations, finding in a language.
    // Unique per run: the database is shared between runs.
    let tag = format!("dom-{}", axiom_crypto::hash::random_hex(4));
    let (_, fd) = a.get("/api/v1/findingtemplates/fielddefinition/").await;
    assert!(
        fd.as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "custom_note")
    );
    assert_eq!(
        c.post(
            "/api/v1/findingtemplates/",
            json!({"translations": [{"language": "en-US", "data": {"title": "x"}}]})
        )
        .await
        .0,
        StatusCode::FORBIDDEN,
        "template editors only"
    );
    let (s, t) = a
        .post("/api/v1/findingtemplates/", json!({"tags": [&tag], "translations": [
            {"language": "en-US", "is_main": true, "data": {"title": "Weak TLS", "summary": "Old protocols.", "cvss": "CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:H/I:N/A:N"}},
            {"language": "de-DE", "data": {"title": "Schwaches TLS"}}]}))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    let tid = t["id"].as_str().unwrap().to_string();
    let de = t["translations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["language"] == "de-DE")
        .unwrap();
    assert_eq!(de["risk_level"], "medium", "inherits the main CVSS");
    let main = t["translations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["is_main"] == true)
        .unwrap();
    assert_eq!(
        a.delete(&format!(
            "/api/v1/findingtemplates/{tid}/translations/{}/",
            main["id"].as_str().unwrap()
        ))
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        a.post(
            &format!("/api/v1/findingtemplates/{tid}/translations/"),
            json!({"language": "de-DE", "data": {"title": "dup"}})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let (_, f) = b
        .post(
            &format!("{findings}/fromtemplate/"),
            json!({"template": tid}),
        )
        .await;
    assert_eq!(
        f["data"]["title"], "Weak TLS",
        "project language en-US: {f}"
    );
    assert_eq!(f["data"]["summary"], "Old protocols.");
    let (_, list) = a
        .get(&format!(
            "/api/v1/findingtemplates/?tag={tag}&search=schwaches"
        ))
        .await;
    assert_eq!(ids(&list["results"]), vec![tid.clone()]);
    let (_, list) = a
        .get("/api/v1/findingtemplates/?search=zz-nothing-zz")
        .await;
    assert!(list["results"].as_array().unwrap().is_empty());

    // Check endpoint lists findings that are not finished, with locations.
    let (_, checks) = b
        .get(&format!("/api/v1/pentestprojects/{pid}/check/"))
        .await;
    let msgs = checks["messages"].as_array().unwrap();
    assert!(
        msgs.iter()
            .any(|m| m["location"]["id"] == f3_id.as_str()
                && m["message"] == "Not marked as finished")
    );
    assert!(
        !msgs
            .iter()
            .any(|m| m["location"]["id"] == f1_id.as_str()
                && m["message"] == "Not marked as finished")
    );

    // Copy keeps members and content; delete removes the project and its design copy.
    let (s, cp) = b
        .post(
            &format!("/api/v1/pentestprojects/{pid}/copy/"),
            json!({"name": "Second"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{cp}");
    assert_eq!(cp["findings"].as_array().unwrap().len(), 4);
    assert_eq!(cp["source"], "copied");
    let cp_id = cp["id"].as_str().unwrap().to_string();
    let (_, imgs) = b
        .get(&format!("/api/v1/pentestprojects/{cp_id}/images/"))
        .await;
    assert_eq!(imgs.as_array().unwrap().len(), 1, "images are copied");
    for id in [&pid, &cp_id] {
        assert_eq!(
            b.delete(&format!("/api/v1/pentestprojects/{id}/")).await.0,
            StatusCode::NO_CONTENT
        );
    }
    assert_eq!(
        a.get(&format!("/api/v1/projecttypes/{custom}/")).await.0,
        StatusCode::NOT_FOUND
    );
    let (_, an) = a.get("/api/v1/pentestusers/self/notifications/").await;
    assert!(
        an.as_array()
            .unwrap()
            .iter()
            .any(|n| n["type"] == "deleted" && n["project"] == pid.as_str())
    );
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn private_designs_need_the_setting() {
    let Some(ctx) = context().await else { return };
    let (mut c, _) = user(&ctx).await;
    let (mut d, _) = user(&ctx).await;
    let mut db = std::collections::HashMap::new();
    db.insert("ENABLE_PRIVATE_DESIGNS".to_string(), json!(false));
    ctx.config.set_db_values(db.clone());
    assert_eq!(
        c.post(
            "/api/v1/projecttypes/",
            json!({"name": "mine", "scope": "private"})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    db.insert("ENABLE_PRIVATE_DESIGNS".to_string(), json!(true));
    ctx.config.set_db_values(db);
    let (s, mine) = c
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "mine", "scope": "private"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{mine}");
    let id = mine["id"].as_str().unwrap();
    assert_eq!(
        d.get(&format!("/api/v1/projecttypes/{id}/")).await.0,
        StatusCode::NOT_FOUND
    );
    let (_, list) = c.get("/api/v1/projecttypes/?scope=private").await;
    assert_eq!(ids(&list["results"]), vec![id.to_string()]);
    let (_, list) = d.get("/api/v1/projecttypes/?scope=private").await;
    assert!(list["results"].as_array().unwrap().is_empty());
    assert_eq!(
        c.delete(&format!("/api/v1/projecttypes/{id}/")).await.0,
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn rest_writes_store_unix_line_breaks() {
    let Some(ctx) = context().await else { return };
    let (mut a, a_id) = admin(&ctx).await;
    let (s, design) = a
        .post("/api/v1/projecttypes/", json!({"name": "Line breaks"}))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{design}");
    let (s, p) = a
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "CRLF", "project_type": design["id"],
                   "members": [{"id": a_id, "roles": ["lead"]}]}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{p}");
    let pid = p["id"].as_str().unwrap();

    // Section field
    let (s, sec) = a
        .patch(
            &format!("/api/v1/pentestprojects/{pid}/sections/executive_summary/"),
            json!({"data": {"executive_summary": "line 1\r\nline 2\r\n"}}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{sec}");
    let (_, sec) = a
        .get(&format!(
            "/api/v1/pentestprojects/{pid}/sections/executive_summary/"
        ))
        .await;
    assert_eq!(sec["data"]["executive_summary"], "line 1\nline 2\n");

    // Finding: create and update
    let (s, f) = a
        .post(
            &format!("/api/v1/pentestprojects/{pid}/findings/"),
            json!({"data": {"title": "T", "description": "a\r\nb"}}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{f}");
    assert_eq!(f["data"]["description"], "a\nb");
    let fid = f["id"].as_str().unwrap();
    let (s, f) = a
        .patch(
            &format!("/api/v1/pentestprojects/{pid}/findings/{fid}/"),
            json!({"data": {"summary": "x\r\n\r\ny"}}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{f}");
    let (_, f) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/findings/{fid}/"))
        .await;
    assert_eq!(f["data"]["summary"], "x\n\ny");

    // Project and personal notes
    let (s, n) = a
        .post(
            &format!("/api/v1/pentestprojects/{pid}/notes/"),
            json!({"title": "N", "text": "1\r\n2"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{n}");
    assert_eq!(n["text"], "1\n2");
    let nid = n["id"].as_str().unwrap();
    let (_, n) = a
        .patch(
            &format!("/api/v1/pentestprojects/{pid}/notes/{nid}/"),
            json!({"text": "3\r\n4"}),
        )
        .await;
    assert_eq!(n["text"], "3\n4");
    let (s, n) = a
        .post(
            "/api/v1/pentestusers/self/notes/",
            json!({"title": "Mine", "text": "5\r\n6"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{n}");
    assert_eq!(n["text"], "5\n6");

    // Finding template translations
    let (s, t) = a
        .post(
            "/api/v1/findingtemplates/",
            json!({"translations": [{"language": "en-US", "is_main": true,
                   "data": {"title": "Tpl", "description": "p\r\nq"}}]}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    assert_eq!(t["translations"][0]["data"]["description"], "p\nq");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn designs_are_found_by_a_part_of_a_tag() {
    let Some(ctx) = context().await else { return };
    let mut a = admin_mode(&ctx).await;
    let tag = format!("Web_App_{}", uuid::Uuid::new_v4().simple());
    let design = json!({"name": "Found by its tag", "tags": [tag, "50%"]});
    let (s, design) = a.post("/api/v1/projecttypes/", design).await;
    assert_eq!(s, StatusCode::CREATED, "{design}");
    for (search, found) in [
        (tag.clone(), true),
        (tag[2..].to_lowercase(), true),
        (tag.replace('_', "-"), false),
    ] {
        let (_, list) = a
            .get(&format!("/api/v1/projecttypes/?search={search}"))
            .await;
        let ids: Vec<_> = list["results"].as_array().unwrap().iter().collect();
        let here = ids.iter().any(|d| d["id"] == design["id"]);
        assert_eq!(here, found, "{search}: {list}");
    }
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_page_of_templates_opens_only_what_it_shows() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut c = admin_mode(&ctx).await;
    let mut ids = Vec::new();
    for title in ["One", "Two", "Three"] {
        let body = json!({"translations": [
            {"language": "en-US", "is_main": true, "data": {"title": title}},
        ]});
        let (s, t) = c.post("/api/v1/findingtemplates/", body).await;
        assert_eq!(s, StatusCode::CREATED, "{t}");
        ids.push(t["id"].clone());
    }
    // The first of them cannot be opened any more.
    axiom_db::sqlx::query("UPDATE template_translations SET data = '\\x00' WHERE template_id = $1")
        .bind(id_of(ids[0].as_str().unwrap()))
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    let all = "/api/v1/findingtemplates/";
    let (s, page) = c.get(&format!("{all}?page_size=2&language=en-US")).await;
    assert_eq!(s, StatusCode::OK, "{page}");
    let shown = page["results"].as_array().unwrap();
    let shown: Vec<&Value> = shown.iter().map(|t| &t["id"]).collect();
    assert_eq!(shown, [&ids[2], &ids[1]]);
    assert!(page["next"].is_string(), "{page}");
    let (_, none) = c.get(&format!("{all}?language=de-DE")).await;
    assert_eq!(none["results"], json!([]));
    let (_, none) = c.get(&format!("{all}?status=finished")).await;
    assert_eq!(none["results"], json!([]));
}
