//! Archiving with key splitting end-to-end: users register OpenPGP keys, a finished project is
//! archived, and two key holders together restore it.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test archive -- --include-ignored`.

#![allow(clippy::result_large_err)]

mod common;

use axiom_crypto::openpgp::testkeys;
use http::{Method, StatusCode};
use serde_json::{Value, json};

use common::*;

/// Register a generated key for the logged-in client; returns the secret key.
async fn register_key(c: &mut Client, name: &str) -> pgp::composed::SignedSecretKey {
    let (secret, public) = testkeys::generate(&format!("{name} <{name}@example.com>"));
    let (s, begin) = c
        .post(
            "/api/v1/pentestusers/self/publickeys/register/begin/",
            json!({"name": name, "public_key": public}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{begin}");
    assert_eq!(begin["status"], "verify-key");
    let verification = String::from_utf8(testkeys::decrypt(
        &secret,
        begin["verification"].as_str().unwrap(),
    ))
    .unwrap();
    let (s, key) = c
        .post(
            "/api/v1/pentestusers/self/publickeys/register/complete/",
            json!({"verification": verification}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{key}");
    assert!(
        key["public_key_info"]["fingerprint"]
            .as_str()
            .unwrap()
            .len()
            >= 32
    );
    secret
}

async fn release(
    c: &mut Client,
    archive: &str,
    secret: &pgp::composed::SignedSecretKey,
    user_id: &Value,
) -> Value {
    let (_, parts) = c
        .get(&format!("/api/v1/archivedprojects/{archive}/keyparts/"))
        .await;
    let part = parts
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["user"]["id"] == *user_id)
        .unwrap()
        .clone();
    let pid = part["id"].as_str().unwrap();
    let (s, data) = c
        .get(&format!(
            "/api/v1/archivedprojects/{archive}/keyparts/{pid}/public-key-encrypted-data/"
        ))
        .await;
    assert_eq!(s, StatusCode::OK, "{data}");
    let plain = String::from_utf8(testkeys::decrypt(
        secret,
        data[0]["encrypted_data"].as_str().unwrap(),
    ))
    .unwrap();
    let (s, out) = c
        .post(
            &format!("/api/v1/archivedprojects/{archive}/keyparts/{pid}/decrypt/"),
            json!({"data": plain}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{out}");
    out
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn archive_and_restore_with_two_key_holders() {
    let Some(ctx) = context().await else { return };
    let (admin_name, admin_pw) = create_user(&ctx, true).await;
    let (b_name, b_pw) = create_user(&ctx, false).await;
    let (c_name, c_pw) = create_user(&ctx, false).await;
    let mut a = Client::new(ctx.clone());
    for _ in 0..2 {
        assert_eq!(
            a.post(
                "/api/v1/auth/login/",
                json!({"username": &admin_name, "password": &admin_pw})
            )
            .await
            .0,
            StatusCode::OK
        );
    }
    assert_eq!(
        a.post("/api/v1/pentestusers/self/admin/enable/", json!({}))
            .await
            .0,
        StatusCode::OK
    );
    let mut b = confirmed(&ctx, &b_name, &b_pw).await;
    let mut c = confirmed(&ctx, &c_name, &c_pw).await;
    let (_, a_self) = a.get("/api/v1/pentestusers/self/").await;
    let (_, b_self) = b.get("/api/v1/pentestusers/self/").await;
    let (_, c_self) = c.get("/api/v1/pentestusers/self/").await;

    // Keys: invalid keys and wrong proofs are rejected.
    let (s, _) = a
        .post(
            "/api/v1/pentestusers/self/publickeys/register/begin/",
            json!({"name": "x", "public_key": "garbage"}),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (_, pubkey) = testkeys::generate("Mallory");
    a.post(
        "/api/v1/pentestusers/self/publickeys/register/begin/",
        json!({"name": "m", "public_key": pubkey}),
    )
    .await;
    let (s, _) = a
        .post(
            "/api/v1/pentestusers/self/publickeys/register/complete/",
            json!({"verification": "guess"}),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let a_secret = register_key(&mut a, "alice").await;
    let b_secret = register_key(&mut b, "bob").await;

    // A finished project with an image.
    let (_, design) = a
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "Archive Design", "scope": "global"}),
        )
        .await;
    let name = format!("Archive me {}", axiom_crypto::hash::random_hex(3));
    let (_, project) = a
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": name, "project_type": design["id"], "members": [
                {"id": a_self["id"], "roles": ["lead"]}, {"id": b_self["id"], "roles": ["pentester"]}, {"id": c_self["id"], "roles": ["reviewer"]}
            ]}),
        )
        .await;
    let pid = project["id"].as_str().unwrap().to_string();
    let (_, img) = a
        .post_multipart(
            &format!("/api/v1/pentestprojects/{pid}/upload/"),
            &[],
            Some(("file", "proof.png", &tiny_png())),
        )
        .await;
    let img_name = img["name"].as_str().unwrap().to_string();
    a.post(&format!("/api/v1/pentestprojects/{pid}/findings/"), json!({"data": {"title": "Archived finding", "description": format!("![p](/images/name/{img_name})")}})).await;

    let (_, check) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/archive-check/"))
        .await;
    assert_eq!(
        check["can_archive"], false,
        "only finished projects: {check}"
    );
    assert_eq!(
        a.post(
            &format!("/api/v1/pentestprojects/{pid}/archive/"),
            json!({})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    a.patch(
        &format!("/api/v1/pentestprojects/{pid}/readonly/"),
        json!({"readonly": true}),
    )
    .await;
    let (_, check) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/archive-check/"))
        .await;
    assert_eq!(check["can_archive"], true, "{check}");
    assert_eq!(check["threshold"], 2);
    let can_restore = |id: &Value| {
        check["users"]
            .as_array()
            .unwrap()
            .iter()
            .find(|u| u["id"] == *id)
            .unwrap()["can_restore"]
            .clone()
    };
    assert_eq!(can_restore(&a_self["id"]), true);
    assert_eq!(can_restore(&c_self["id"]), false);

    // Archive: the project is gone, the archive lists one key part per key holder.
    let (s, archive) = a
        .post(
            &format!("/api/v1/pentestprojects/{pid}/archive/"),
            json!({}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{archive}");
    let aid = archive["id"].as_str().unwrap().to_string();
    // Global archivers get a part of every archive, and another test creates one: ask only for these people.
    let has_part = |user: &Value| {
        let parts = archive["key_parts"].as_array().unwrap().iter();
        parts.filter(|p| p["user"]["id"] == user["id"]).count()
    };
    assert_eq!(
        [&a_self, &b_self, &c_self].map(has_part),
        [1, 1, 0],
        "{archive}"
    );
    assert_eq!(
        a.get(&format!("/api/v1/pentestprojects/{pid}/")).await.0,
        StatusCode::NOT_FOUND
    );
    let (_, listed) = b.get("/api/v1/archivedprojects/").await;
    assert!(
        listed["results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["id"] == aid.as_str())
    );
    assert_eq!(
        c.get(&format!("/api/v1/archivedprojects/{aid}/")).await.0,
        StatusCode::NOT_FOUND,
        "no key part, no access"
    );
    // The archive file is encrypted: neither the name nor the finding is readable in it.
    let file: String = axiom_db::sqlx::query_scalar(
        "SELECT storage_key FROM archived_projects WHERE id = $1::uuid",
    )
    .bind(&aid)
    .fetch_one(&ctx.db.pool)
    .await
    .unwrap();
    let raw = ctx.storages.archived.get_raw(&file).await.unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains("Archived finding"));
    let (_, notes) = b.get("/api/v1/pentestusers/self/notifications/").await;
    assert!(
        notes
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["type"] == "archived")
    );

    // Keys and users protecting archives cannot be deleted.
    let (_, keys) = a.get("/api/v1/pentestusers/self/publickeys/").await;
    let kid = keys[0]["id"].as_str().unwrap();
    assert_eq!(
        a.delete(&format!("/api/v1/pentestusers/self/publickeys/{kid}/"))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        a.delete(&format!(
            "/api/v1/pentestusers/{}/",
            b_self["id"].as_str().unwrap()
        ))
        .await
        .0,
        StatusCode::BAD_REQUEST
    );

    // Restore: holders only release their own part; one part is not enough.
    let (_, parts) = b
        .get(&format!("/api/v1/archivedprojects/{aid}/keyparts/"))
        .await;
    let a_part = parts
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["user"]["id"] == a_self["id"])
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (s, _) = b
        .get(&format!(
            "/api/v1/archivedprojects/{aid}/keyparts/{a_part}/public-key-encrypted-data/"
        ))
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let b_part = parts
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["user"]["id"] == b_self["id"])
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (s, _) = b
        .post(
            &format!("/api/v1/archivedprojects/{aid}/keyparts/{b_part}/decrypt/"),
            json!({"data": "{\"key\": \"forged\"}"}),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let out = release(&mut b, &aid, &b_secret, &b_self["id"]).await;
    assert_eq!(out["status"], "key-part-decrypted");
    let (_, arch) = a.get(&format!("/api/v1/archivedprojects/{aid}/")).await;
    assert!(arch["reencrypt_key_parts_after_inactivity_date"].is_string());
    let out = release(&mut a, &aid, &a_secret, &a_self["id"]).await;
    assert_eq!(out["status"], "project-restored", "{out}");
    let new_pid = out["project_id"].as_str().unwrap().to_string();

    // The project is back with its findings, files and members; the archive is gone.
    let (s, restored) = b.get(&format!("/api/v1/pentestprojects/{new_pid}/")).await;
    assert_eq!(s, StatusCode::OK, "{restored}");
    assert_eq!(restored["name"], name.as_str());
    let (_, findings) = b
        .get(&format!("/api/v1/pentestprojects/{new_pid}/findings/"))
        .await;
    assert_eq!(findings[0]["data"]["title"], "Archived finding");
    let (s, _, _) = b
        .raw(
            Method::GET,
            &format!("/api/v1/pentestprojects/{new_pid}/images/name/{img_name}"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        a.get(&format!("/api/v1/archivedprojects/{aid}/")).await.0,
        StatusCode::NOT_FOUND
    );
    // With the archive gone, the key can be deleted again.
    assert_eq!(
        a.delete(&format!("/api/v1/pentestusers/self/publickeys/{kid}/"))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
}

/// A user with the given roles; returns `(username, password)`.
async fn role_user(ctx: &axiom_core::AppContext, guest: bool, archiver: bool) -> (String, String) {
    let username = format!("arch-{}", axiom_crypto::hash::random_hex(6));
    let password = format!("Pw-{}-xyz!", axiom_crypto::hash::random_hex(8));
    axiom_core::users::UserService::create(
        ctx,
        axiom_core::users::CreateUserInput {
            username: username.clone(),
            password: Some(password.clone()),
            is_active: true,
            is_guest: guest,
            is_global_archiver: archiver,
            can_login_local: true,
            ..Default::default()
        },
    )
    .await
    .expect("create user");
    (username, password)
}

fn member_ids(project: &Value) -> Vec<String> {
    project["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap().to_string())
        .collect()
}

/// A restore is not an import: a guest without the import permission can complete it, and
/// whoever completes it is not added as a member (members come from the archive).
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn restore_is_not_an_import() {
    let Some(ctx) = context().await else { return };
    let (admin_name, admin_pw) = create_user(&ctx, true).await;
    let (g_name, g_pw) = role_user(&ctx, true, false).await;
    let (r_name, r_pw) = role_user(&ctx, false, true).await;
    let mut a = Client::new(ctx.clone());
    for _ in 0..2 {
        a.post(
            "/api/v1/auth/login/",
            json!({"username": &admin_name, "password": &admin_pw}),
        )
        .await;
    }
    a.post("/api/v1/pentestusers/self/admin/enable/", json!({}))
        .await;
    let mut g = confirmed(&ctx, &g_name, &g_pw).await;
    let mut r = confirmed(&ctx, &r_name, &r_pw).await;
    let (_, a_self) = a.get("/api/v1/pentestusers/self/").await;
    let (_, g_self) = g.get("/api/v1/pentestusers/self/").await;
    let (_, r_self) = r.get("/api/v1/pentestusers/self/").await;
    let g_secret = register_key(&mut g, "guest").await;
    let r_secret = register_key(&mut r, "archiver").await;

    // The guest may not import projects (default setting).
    let (s, _) = g
        .post_multipart(
            "/api/v1/pentestprojects/import/",
            &[],
            Some(("file", "p.tar.gz", b"not an archive")),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    let (_, design) = a
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "Restore Design", "scope": "global"}),
        )
        .await;
    let (_, project) = a
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": format!("Restore me {}", axiom_crypto::hash::random_hex(3)),
                   "project_type": design["id"], "members": [
                {"id": a_self["id"], "roles": ["lead"]}, {"id": g_self["id"], "roles": ["pentester"]}
            ]}),
        )
        .await;
    let mut pid = project["id"].as_str().unwrap().to_string();
    let rid = r_self["id"].as_str().unwrap().to_string();
    let gid = g_self["id"].as_str().unwrap().to_string();

    // Round 1: the guest completes the restore; round 2: the archiver (not a member) does.
    for guest_last in [true, false] {
        a.patch(
            &format!("/api/v1/pentestprojects/{pid}/readonly/"),
            json!({"readonly": true}),
        )
        .await;
        let (s, archive) = a
            .post(
                &format!("/api/v1/pentestprojects/{pid}/archive/"),
                json!({}),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{archive}");
        let aid = archive["id"].as_str().unwrap().to_string();
        let out = if guest_last {
            release(&mut r, &aid, &r_secret, &r_self["id"]).await;
            release(&mut g, &aid, &g_secret, &g_self["id"]).await
        } else {
            release(&mut g, &aid, &g_secret, &g_self["id"]).await;
            release(&mut r, &aid, &r_secret, &r_self["id"]).await
        };
        assert_eq!(out["status"], "project-restored", "{out}");
        pid = out["project_id"].as_str().unwrap().to_string();
        let (s, restored) = a.get(&format!("/api/v1/pentestprojects/{pid}/")).await;
        assert_eq!(s, StatusCode::OK, "{restored}");
        let members = member_ids(&restored);
        assert!(members.contains(&gid), "archived member stays: {members:?}");
        assert!(
            !members.contains(&rid),
            "the restorer is not added: {members:?}"
        );
        assert_eq!(restored["readonly"], true);
    }
}

/// Two people with keys who are members of a new project.
struct Holders {
    a: Client,
    b: Client,
    a_secret: pgp::composed::SignedSecretKey,
    b_secret: pgp::composed::SignedSecretKey,
    a_id: Value,
    b_id: Value,
    project: String,
}

impl Holders {
    async fn new(ctx: &axiom_core::AppContext) -> Self {
        let mut a = admin_mode(ctx).await;
        let (name, password) = create_user(ctx, false).await;
        let mut b = confirmed(ctx, &name, &password).await;
        let a_id = a.get("/api/v1/pentestusers/self/").await.1["id"].clone();
        let b_id = b.get("/api/v1/pentestusers/self/").await.1["id"].clone();
        let a_secret = register_key(&mut a, "first").await;
        let b_secret = register_key(&mut b, "second").await;
        let project = new_project(&mut a, "Archived").await;
        let members = json!({"members": [
            {"id": a_id, "roles": ["lead"]}, {"id": b_id, "roles": ["pentester"]}
        ]});
        let path = format!("/api/v1/pentestprojects/{project}/");
        let (s, answer) = a.patch(&path, members).await;
        assert_eq!(s, StatusCode::OK, "{answer}");
        Self {
            a,
            b,
            a_secret,
            b_secret,
            a_id,
            b_id,
            project,
        }
    }

    async fn finish(&mut self) {
        let path = format!("/api/v1/pentestprojects/{}/readonly/", self.project);
        let (s, answer) = self.a.patch(&path, json!({"readonly": true})).await;
        assert_eq!(s, StatusCode::OK, "{answer}");
    }

    async fn archive(&mut self) -> (StatusCode, Value) {
        let path = format!("/api/v1/pentestprojects/{}/archive/", self.project);
        self.a.post(&path, json!({})).await
    }

    /// Both release their part; returns the answer to the second one.
    async fn restore(&mut self, archive: &str) -> Value {
        release(&mut self.a, archive, &self.a_secret, &self.a_id).await;
        release(&mut self.b, archive, &self.b_secret, &self.b_id).await
    }
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn an_archive_comes_back_whatever_the_limits_for_imports_are() {
    let change = |s: &mut axiom_config::Settings| {
        s.import_limits.max_entries = 1;
        s.import_limits.max_json_bytes = 10;
        s.import_limits.max_unpacked_bytes = 10;
    };
    let Some(ctx) = own_context(change).await else {
        return;
    };
    let mut h = Holders::new(&ctx).await;
    upload_picture(&mut h.a, &h.project, "proof.png").await;
    h.finish().await;
    let (s, archive) = h.archive().await;
    assert_eq!(s, StatusCode::CREATED, "{archive}");
    let restored = h.restore(&text(&archive["id"])).await;
    assert_eq!(restored["status"], "project-restored", "{restored}");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_project_that_is_reopened_while_it_is_archived_stays() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut h = Holders::new(&ctx).await;
    h.finish().await;
    let pid = id_of(&h.project);
    let batch = axiom_core::collab::begin(&ctx, pid).await.unwrap();
    let archives = "SELECT count(*) FROM archived_projects";
    let reopen = async {
        // The archive is written before the project is removed.
        let written = async || {
            let n: i64 = axiom_db::sqlx::query_scalar(archives)
                .fetch_one(&ctx.db.pool)
                .await
                .unwrap();
            n == 1
        };
        eventually("an archive", written).await;
        axiom_db::sqlx::query(
            "UPDATE projects SET readonly = false, finished = NULL, updated = now() WHERE id = $1",
        )
        .bind(pid)
        .execute(&ctx.db.pool)
        .await
        .unwrap();
        batch.commit(&ctx).await.unwrap();
    };
    let ((s, answer), ()) = tokio::join!(h.archive(), reopen);
    assert_eq!(s, StatusCode::CONFLICT, "{answer}");
    let (s, project) =
        h.a.get(&format!("/api/v1/pentestprojects/{}/", h.project))
            .await;
    assert_eq!(s, StatusCode::OK, "{project}");
    let left: i64 = axiom_db::sqlx::query_scalar(archives)
        .fetch_one(&ctx.db.pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "no archive of an older state stays");
}

/// Keys end, or lose the part for encryption, long after they were registered.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn only_keys_that_still_work_count_for_an_archive() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut h = Holders::new(&ctx).await;
    h.finish().await;
    let mut only_signs = testkeys::generate("second").0.to_public_key();
    only_signs.public_subkeys.clear();
    let only_signs = only_signs.to_armored_string(Default::default()).unwrap();
    let b = id_of(&text(&h.b_id));
    axiom_db::public_keys::insert(&ctx.db.pool, b, "newer", &only_signs, &json!({}))
        .await
        .unwrap();
    let path = format!("/api/v1/pentestprojects/{}/archive-check/", h.project);
    let (_, check) = h.a.get(&path).await;
    assert_eq!(check["can_archive"], true, "{check}");
    let keys = "UPDATE user_public_keys SET enabled = (name = $1) WHERE user_id = $2";
    for (usable, name) in [(false, "newer"), (true, "second")] {
        axiom_db::sqlx::query(keys)
            .bind(name)
            .bind(b)
            .execute(&ctx.db.pool)
            .await
            .unwrap();
        let (_, check) = h.a.get(&path).await;
        assert_eq!(check["can_archive"], usable, "{check}");
        assert_eq!(check["reasons"]["enough_key_holders"], usable, "{check}");
    }
    axiom_db::sqlx::query("UPDATE user_public_keys SET enabled = true WHERE user_id = $1")
        .bind(b)
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    let (s, archive) = h.archive().await;
    assert_eq!(s, StatusCode::CREATED, "{archive}");
    let restored = h.restore(&text(&archive["id"])).await;
    assert_eq!(restored["status"], "project-restored", "{restored}");
}

/// Values of fields that the design has no longer, groups and the day it was finished.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn a_restored_project_has_everything_it_had() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let mut h = Holders::new(&ctx).await;
    let base = format!("/api/v1/pentestprojects/{}", h.project);
    let (s, group) =
        h.a.post(
            "/api/v1/usergroups/",
            json!({"name": "Red team", "members": [h.b_id]}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{group}");
    let groups = json!({"groups": [{"id": group["id"], "roles": ["pentester"]}]});
    let (s, answer) = h.a.patch(&format!("{base}/"), groups).await;
    assert_eq!(s, StatusCode::OK, "{answer}");
    let kept = json!({"data": {"title": "F", "effort": "high"}});
    let (_, project) = h.a.get(&format!("{base}/")).await;
    let design = format!("/api/v1/projecttypes/{}/", text(&project["project_type"]));
    let title = json!({"id": "title", "type": "string", "label": "Title", "origin": "core", "required": true});
    let effort = json!({"id": "effort", "type": "string", "label": "Effort", "origin": "custom", "required": false});
    let (s, answer) =
        h.a.patch(
            &design,
            json!({"finding_fields": [title, effort], "finding_ordering": []}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{answer}");
    let (s, finding) = h.a.post(&format!("{base}/findings/"), kept).await;
    assert_eq!(s, StatusCode::CREATED, "{finding}");
    let (s, answer) = h.a.patch(&design, json!({"finding_fields": [title]})).await;
    assert_eq!(s, StatusCode::OK, "{answer}");
    h.finish().await;
    axiom_db::sqlx::query("UPDATE projects SET finished = '2020-02-02T00:00:00Z'")
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    let (s, archive) = h.archive().await;
    assert_eq!(s, StatusCode::CREATED, "{archive}");
    let restored = h.restore(&text(&archive["id"])).await;
    let pid = id_of(&text(&restored["project_id"]));

    let project = axiom_core::projects::ProjectService::load(&ctx, pid)
        .await
        .unwrap();
    let finished = project.row.finished.unwrap().to_rfc3339();
    assert!(finished.starts_with("2020-02-02"), "finished at {finished}");
    let findings = axiom_core::reporting::ReportingService::load_findings(&ctx, pid)
        .await
        .unwrap();
    assert_eq!(
        findings[0].data["effort"], "high",
        "a value the design has no field for"
    );
    let path = format!("/api/v1/pentestprojects/{pid}/");
    let (_, project) = h.a.get(&path).await;
    assert_eq!(project["groups"][0]["id"], group["id"], "{project}");
}
