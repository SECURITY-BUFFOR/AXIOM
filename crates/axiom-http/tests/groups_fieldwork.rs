//! User groups (project access follows the group) and project fieldwork files.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test groups_fieldwork -- --include-ignored`.

mod common;

use common::*;
use http::{Method, StatusCode};
use serde_json::{Value, json};

async fn login(ctx: &axiom_core::AppContext, name: &str, pw: &str, admin: bool) -> Client {
    let mut c = Client::new(ctx.clone());
    for _ in 0..if admin { 2 } else { 1 } {
        c.post(
            "/api/v1/auth/login/",
            json!({"username": name, "password": pw}),
        )
        .await;
    }
    if admin {
        c.post("/api/v1/pentestusers/self/admin/enable/", json!({}))
            .await;
    }
    c
}

async fn user_id(ctx: &axiom_core::AppContext, name: &str) -> String {
    axiom_core::users::UserService::by_username(ctx, name)
        .await
        .unwrap()
        .unwrap()
        .id
        .to_string()
}

async fn new_project(admin: &mut Client, name: &str) -> String {
    let (s, design) = admin
        .post(
            "/api/v1/projecttypes/",
            json!({"name": format!("{name} design"), "scope": "global"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{design}");
    let (s, p) = admin
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": name, "project_type": design["id"]}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{p}");
    p["id"].as_str().unwrap().to_string()
}

fn member<'a>(project: &'a Value, uid: &str) -> Option<&'a Value> {
    project["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == uid)
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn group_membership_follows_the_group() {
    let Some(ctx) = context().await else { return };
    let (an, ap) = create_user(&ctx, true).await;
    let (n1, p1) = create_user(&ctx, false).await;
    let (n2, p2) = create_user(&ctx, false).await;
    let (u1, u2) = (user_id(&ctx, &n1).await, user_id(&ctx, &n2).await);
    let mut admin = login(&ctx, &an, &ap, true).await;
    let mut c1 = login(&ctx, &n1, &p1, false).await;
    let mut c2 = login(&ctx, &n2, &p2, false).await;

    // Regular users cannot manage groups.
    let (s, _) = c1
        .post("/api/v1/usergroups/", json!({"name": "nope"}))
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    let gname = format!("Red team {}", axiom_crypto::hash::random_hex(3));
    let (s, group) = admin
        .post(
            "/api/v1/usergroups/",
            json!({"name": gname, "description": "Offensive", "members": [u1]}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{group}");
    let gid = group["id"].as_str().unwrap().to_string();
    let (s, dup) = admin
        .post("/api/v1/usergroups/", json!({"name": gname.to_uppercase()}))
        .await;
    assert_eq!(
        s,
        StatusCode::BAD_REQUEST,
        "names are unique ignoring case: {dup}"
    );

    let pid = new_project(
        &mut admin,
        &format!("Group project {}", axiom_crypto::hash::random_hex(3)),
    )
    .await;
    let (s, _) = c1.get(&format!("/api/v1/pentestprojects/{pid}/")).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "not a member yet");

    // Attach the group: u1 becomes a member through it, with the group's roles.
    let (s, p) = admin
        .patch(
            &format!("/api/v1/pentestprojects/{pid}/"),
            json!({"groups": [{"id": gid, "roles": ["pentester"]}]}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{p}");
    let (_, p) = admin.get(&format!("/api/v1/pentestprojects/{pid}/")).await;
    assert_eq!(p["groups"][0]["id"], gid.as_str());
    let m = member(&p, &u1).expect("u1 is a member via the group");
    assert_eq!(m["direct"], false);
    assert_eq!(m["via_groups"], json!([gid]));
    assert_eq!(m["roles"], json!(["pentester"]));
    let (s, _) = c1.get(&format!("/api/v1/pentestprojects/{pid}/")).await;
    assert_eq!(s, StatusCode::OK);

    // Group membership changes move project access with them.
    let (s, g) = admin
        .patch(
            &format!("/api/v1/usergroups/{gid}/"),
            json!({"members": [u2]}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{g}");
    let (s, _) = c1.get(&format!("/api/v1/pentestprojects/{pid}/")).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "u1 left the group");
    let (s, _) = c2.get(&format!("/api/v1/pentestprojects/{pid}/")).await;
    assert_eq!(s, StatusCode::OK, "u2 joined the group");

    // Saving the individual member list keeps group members; an individual membership survives
    // the group's removal, with only its own roles.
    let direct: Vec<Value> = p["members"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["direct"] == true)
        .map(|m| json!({"id": m["id"], "roles": m["direct_roles"]}))
        .collect();
    let (s, _) = admin
        .patch(
            &format!("/api/v1/pentestprojects/{pid}/"),
            json!({"members": direct}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (_, p) = admin.get(&format!("/api/v1/pentestprojects/{pid}/")).await;
    assert!(member(&p, &u2).is_some(), "group member kept: {p}");
    let mut direct: Vec<Value> = p["members"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["direct"] == true)
        .map(|m| json!({"id": m["id"], "roles": m["direct_roles"]}))
        .collect();
    direct.push(json!({"id": u2, "roles": ["reviewer"]}));
    admin
        .patch(
            &format!("/api/v1/pentestprojects/{pid}/"),
            json!({"members": direct}),
        )
        .await;
    let (_, p) = admin.get(&format!("/api/v1/pentestprojects/{pid}/")).await;
    let roles = member(&p, &u2).unwrap()["roles"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        roles.contains(&json!("reviewer")) && roles.contains(&json!("pentester")),
        "{roles:?}"
    );

    let (s, _) = admin.delete(&format!("/api/v1/usergroups/{gid}/")).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, p) = admin.get(&format!("/api/v1/pentestprojects/{pid}/")).await;
    assert_eq!(p["groups"], json!([]));
    let m = member(&p, &u2).expect("individual membership stays");
    assert_eq!(m["roles"], json!(["reviewer"]));
    assert_eq!(m["direct"], true);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn fieldwork_folders_and_files() {
    let Some(ctx) = context().await else { return };
    let (an, ap) = create_user(&ctx, true).await;
    let (on, op) = create_user(&ctx, false).await;
    let mut admin = login(&ctx, &an, &ap, true).await;
    let mut outsider = login(&ctx, &on, &op, false).await;
    let pid = new_project(
        &mut admin,
        &format!("Fieldwork {}", axiom_crypto::hash::random_hex(3)),
    )
    .await;
    let base = format!("/api/v1/pentestprojects/{pid}/fieldwork");

    let (s, scans) = admin
        .post(&format!("{base}/folders/"), json!({"name": "scans"}))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{scans}");
    let scans_id = scans["id"].as_str().unwrap().to_string();
    let (s, _) = admin
        .post(&format!("{base}/folders/"), json!({"name": "scans"}))
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "duplicate folder name");
    let (s, _) = admin
        .post(&format!("{base}/folders/"), json!({"name": "../etc"}))
        .await;
    assert_eq!(
        s,
        StatusCode::CREATED,
        "slashes are stripped, not interpreted"
    );

    let xml = b"<nmaprun>open ports</nmaprun>";
    let (s, f1) = admin
        .post_multipart(
            &format!("{base}/upload/"),
            &[("parent", &scans_id)],
            Some(("file", "nmap.xml", xml)),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{f1}");
    assert_eq!(f1["parent"], scans_id.as_str());
    assert_eq!(f1["size"], xml.len());
    let (_, f2) = admin
        .post_multipart(
            &format!("{base}/upload/"),
            &[("parent", &scans_id)],
            Some(("file", "nmap.xml", b"second")),
        )
        .await;
    assert_eq!(f2["name"], "nmap (2).xml");

    let (_, deep) = admin
        .post(
            &format!("{base}/folders/"),
            json!({"name": "deep", "parent": scans_id}),
        )
        .await;
    let deep_id = deep["id"].as_str().unwrap().to_string();
    let f1_id = f1["id"].as_str().unwrap();
    let (s, moved) = admin
        .patch(
            &format!("{base}/{f1_id}/"),
            json!({"parent": deep_id, "name": "tcp.xml"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{moved}");
    assert_eq!(moved["name"], "tcp.xml");
    let (s, _) = admin
        .patch(&format!("{base}/{scans_id}/"), json!({"parent": deep_id}))
        .await;
    assert_eq!(
        s,
        StatusCode::BAD_REQUEST,
        "a folder cannot go into its own subfolder"
    );

    let (s, body, _) = admin
        .raw(Method::GET, &format!("{base}/{f1_id}/download/"), None)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body, xml);
    let (s, tgz, _) = admin
        .raw(
            Method::GET,
            &format!("{base}/archive/?folder={scans_id}"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let mut names = Vec::new();
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(tgz.as_slice()));
    for e in ar.entries().unwrap() {
        names.push(e.unwrap().path().unwrap().to_string_lossy().to_string());
    }
    assert!(
        names.contains(&"scans/deep/tcp.xml".to_string())
            && names.contains(&"scans/nmap (2).xml".to_string()),
        "{names:?}"
    );

    // Members only.
    let (s, _) = outsider.get(&format!("{base}/")).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // Full export keeps fieldwork (archiving relies on it); import recreates the tree.
    let (s, archive, _) = admin
        .raw(
            Method::POST,
            &format!("/api/v1/pentestprojects/{pid}/export/"),
            Some(json!({"export_all": true})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, imported) = admin
        .post_multipart(
            "/api/v1/pentestprojects/import/",
            &[],
            Some(("file", "p.tar.gz", &archive)),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{imported}");
    let new_pid = imported[0]["id"].as_str().unwrap();
    let (_, items) = admin
        .get(&format!("/api/v1/pentestprojects/{new_pid}/fieldwork/"))
        .await;
    let items = items.as_array().unwrap();
    let tcp = items
        .iter()
        .find(|i| i["name"] == "tcp.xml")
        .expect("file imported");
    let parent = items
        .iter()
        .find(|i| i["id"] == tcp["parent"])
        .expect("parent folder");
    assert_eq!(parent["name"], "deep");
    let (_, body, _) = admin
        .raw(
            Method::GET,
            &format!(
                "/api/v1/pentestprojects/{new_pid}/fieldwork/{}/download/",
                tcp["id"].as_str().unwrap()
            ),
            None,
        )
        .await;
    assert_eq!(body, xml);

    let (s, _) = admin.delete(&format!("{base}/{scans_id}/")).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, left) = admin.get(&format!("{base}/")).await;
    assert_eq!(
        left.as_array().unwrap().len(),
        1,
        "only the other folder is left: {left}"
    );
}
