//! Plugins end-to-end: the demo WebAssembly plugin, builtins (scanimport, hooks, numbering,
//! mdexport, branding; two of them enabled by their former names) and a sidecar, against a
//! real database.
//!
//! Needs `tests/plugins/demoplugin/backend/plugin.wasm` (run `tests/plugins/demoplugin/build.sh`).
//! Run with `DATABASE_URL=… cargo test -p axiom-plugins --test plugins -- --include-ignored`.

#![allow(clippy::result_large_err)]

#[path = "../../axiom-http/tests/common/mod.rs"]
mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use common::*;
use http::{Method, StatusCode};
use serde_json::{Value, json};

const DEMO: &str = "53c38b8f-206b-4f0c-bafe-ecab1063dfa9";
const SIDECAR_ID: &str = "8d0a2c55-3b0e-4c2b-9b8b-6f0d4c3a2e11";

#[derive(Clone, Default)]
struct Mock {
    received: Arc<Mutex<Vec<(String, Value, HeaderMap)>>>,
    secret: Arc<Mutex<String>>,
}

/// Verify AXIOM's signature on a sidecar request.
fn verified(secret: &str, h: &HeaderMap, method: &str, path: &str) -> bool {
    let get = |k: &str| {
        h.get(k)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    };
    axiom_plugins::sidecar::sign(
        secret,
        &get("x-axiom-timestamp"),
        &get("x-axiom-request-id"),
        method,
        path,
        &get("x-axiom-user"),
    ) == get("x-axiom-signature")
}

async fn spawn_mock(mock: Mock) -> String {
    use axum::routing::{get, post};
    let app = axum::Router::new()
        .route(
            "/echo",
            get(|State(m): State<Mock>, h: HeaderMap| async move {
                use base64::Engine;
                let ok = verified(&m.secret.lock().unwrap(), &h, "GET", "/echo");
                let user = h
                    .get("x-axiom-user")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                let user: Value = serde_json::from_slice(
                    &base64::engine::general_purpose::STANDARD
                        .decode(user)
                        .unwrap_or_default(),
                )
                .unwrap_or(Value::Null);
                Json(json!({"signature_ok": ok, "user": user}))
            }),
        )
        .route(
            "/events",
            post(
                |State(m): State<Mock>, h: HeaderMap, Json(v): Json<Value>| async move {
                    let ok = verified(&m.secret.lock().unwrap(), &h, "POST", "/events");
                    m.received.lock().unwrap().push((
                        "sidecar".into(),
                        json!({"ok": ok, "event": v["event"]}),
                        h,
                    ));
                    Json(json!({}))
                },
            ),
        )
        .route(
            "/hook",
            post(
                |State(m): State<Mock>, h: HeaderMap, body: axum::body::Bytes| async move {
                    let sig = h
                        .get("x-axiom-signature")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    let ok = sig == axiom_plugins::builtin::hooks::signature("hook-secret", &body);
                    // Body: {event, timestamp, data: {project_id, object_id, user_id, details}}.
                    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    let ok = ok && v["timestamp"].is_string();
                    m.received.lock().unwrap().push((
                        "webhook".into(),
                        json!({"ok": ok, "event": {"type": v["event"], "project_id": v["data"]["project_id"]}}),
                        h,
                    ));
                    Json(json!({}))
                },
            ),
        )
        .with_state(mock);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

/// Entries of a ZIP archive (`name`, text), read through the local file headers.
fn unzip(data: &[u8]) -> Vec<(String, String)> {
    use std::io::Read;
    let mut out = Vec::new();
    let mut i = 0;
    while data.len() >= i + 30 && data[i..i + 4] == *b"PK\x03\x04" {
        let u16_at = |o: usize| u16::from_le_bytes([data[o], data[o + 1]]) as usize;
        let csize = u32::from_le_bytes(data[i + 18..i + 22].try_into().unwrap()) as usize;
        let (nlen, xlen) = (u16_at(i + 26), u16_at(i + 28));
        let name = String::from_utf8(data[i + 30..i + 30 + nlen].to_vec()).unwrap();
        let start = i + 30 + nlen + xlen;
        let mut text = Vec::new();
        flate2::read::DeflateDecoder::new(&data[start..start + csize])
            .read_to_end(&mut text)
            .unwrap();
        out.push((name, String::from_utf8_lossy(&text).into_owned()));
        i = start + csize;
    }
    out
}

async fn wait_for(mut check: impl FnMut() -> bool) {
    for _ in 0..50 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn plugins_end_to_end() {
    let Some(mut ctx) = context().await else {
        return;
    };
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    assert!(
        repo.join("tests/plugins/demoplugin/backend/plugin.wasm")
            .exists(),
        "build the demo plugin first"
    );

    // A sidecar plugin pointing at the mock server.
    let mock = Mock::default();
    let base = spawn_mock(mock.clone()).await;
    let side_dir = std::env::temp_dir().join(format!(
        "axiom-plugin-test-{}",
        axiom_crypto::hash::random_hex(4)
    ));
    std::fs::create_dir_all(side_dir.join("sidecarplug")).unwrap();
    std::fs::write(
        side_dir.join("sidecarplug/plugin.toml"),
        format!("id = \"{SIDECAR_ID}\"\nname = \"sidecarplug\"\nversion = \"1.0.0\"\n[backend]\nkind = \"sidecar\"\nurl = \"{base}\"\n[hooks]\nevents = [\"project.created\"]\n"),
    )
    .unwrap();
    let mut settings = (*ctx.settings).clone();
    settings.plugin_dirs = vec![repo.join("tests/plugins"), side_dir.clone()];
    ctx.settings = Arc::new(settings);
    let mut db = std::collections::HashMap::new();
    db.insert(
        "ENABLED_PLUGINS".to_string(),
        // `markdownexport` and `customizetheme` are former names (deprecated aliases).
        json!([
            "demoplugin",
            "scanimport",
            "hooks",
            "numbering",
            "markdownexport",
            "customizetheme",
            "sidecarplug"
        ]),
    );
    db.insert("PLUGIN_HOOKS_ENDPOINTS".to_string(), json!(format!("[{{\"url\": \"{base}/hook\", \"events\": [\"project.created\", \"finding.*\"], \"secret\": \"hook-secret\"}}]")));
    db.insert("PLUGIN_NUMBERING_FORMAT".to_string(), json!("#T-{n:03}"));
    db.insert(
        "PLUGIN_BRANDING_APP_NAME".to_string(),
        json!("Acme Reports"),
    );
    db.insert("PLUGIN_BRANDING_ACCENT_DARK".to_string(), json!("#ff8800"));
    db.insert("PLUGIN_DEMOPLUGIN_GREETING".to_string(), json!("Howdy"));
    ctx.config.set_db_values(db);
    *mock.secret.lock().unwrap() =
        axiom_plugins::sidecar::derived_secret(&ctx, SIDECAR_ID.parse().unwrap());

    let (router, registry) = axiom_plugins::app(&ctx);
    let mut a = Client::with_router(router.clone());
    let (admin_name, admin_pw) = create_user(&ctx, true).await;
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
    let mut anon = Client::with_router(router.clone());

    // Discovery and the frontend contract.
    let (_, list) = a.get("/api/v1/utils/plugins/").await;
    let names: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["enabled"] == true)
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    for n in [
        "demoplugin",
        "scanimport",
        "hooks",
        "numbering",
        "mdexport",
        "branding",
        "sidecarplug",
    ] {
        assert!(names.contains(&n), "{n} not enabled: {list}");
    }
    // Former names work, with a deprecation warning.
    let mdexport = list
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "mdexport")
        .unwrap();
    assert!(
        mdexport["warnings"][0]
            .as_str()
            .unwrap()
            .contains("\"markdownexport\" is the former name"),
        "{mdexport}"
    );
    assert_eq!(mdexport["aliases"], json!(["markdownexport"]));
    let (_, settings) = anon.get("/api/public/utils/settings/").await;
    let demo = settings["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "demoplugin")
        .unwrap();
    assert_eq!(
        demo["frontend_entry"],
        format!("/static/plugins/{DEMO}/plugin.js")
    );
    let (s, js, h) = anon
        .raw(
            Method::GET,
            &format!("/static/plugins/{DEMO}/plugin.js"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(h["content-type"].to_str().unwrap().contains("javascript"));
    assert!(String::from_utf8_lossy(&js).contains("addRoute"));
    let (s, _, _) = anon
        .raw(
            Method::GET,
            &format!("/static/plugins/{DEMO}/..%2Fplugin.toml"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _, _) = anon
        .raw(
            Method::GET,
            &format!(
                "/static/plugins/{}/plugin.js",
                axiom_plugins::builtin::scans::ID
            ),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "builtin frontends are served too");
    let (_, def) = a.get("/api/v1/utils/configuration/definition/").await;
    // Plugin settings are listed with the plugin's id and name as group (S12 registry).
    let plugin_settings = def["plugins"].as_array().unwrap();
    assert!(
        plugin_settings
            .iter()
            .any(|p| p["plugin"] == DEMO && p["id"] == "PLUGIN_DEMOPLUGIN_GREETING"),
        "{def}"
    );
    assert!(
        plugin_settings
            .iter()
            .any(|p| p["id"] == "PLUGIN_HOOKS_ENDPOINTS" && p["group"] == "hooks")
    );
    // Former settings are kept but hidden.
    assert!(
        !plugin_settings
            .iter()
            .any(|p| p["id"] == "PLUGIN_WEBHOOKS_WEBHOOKS")
    );

    // Branding: public theme for the login page, announced in the public settings.
    let branding = settings["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "branding")
        .unwrap();
    let theme_url = branding["frontend_settings"]["theme_url"].as_str().unwrap();
    let (s, theme) = anon.get(theme_url).await;
    assert_eq!(s, StatusCode::OK, "{theme}");
    assert_eq!(theme["app_name"], "Acme Reports");
    assert_eq!(theme["themes"]["dark"]["colors"]["primary"], "#ff8800");
    assert_eq!(theme["themes"]["light"]["colors"], json!({}));
    assert_eq!(theme["logo"], Value::Null);
    // Invalid values are refused by the settings registry.
    let (s, err) = a
        .patch(
            "/api/v1/utils/configuration/",
            json!({"PLUGIN_BRANDING_ACCENT_LIGHT": "red; x"}),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{err}");

    // WebAssembly plugin: route, settings, storage.
    assert_eq!(
        anon.get(&format!("/api/plugins/{DEMO}/api/hello")).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (s, hello) = a.get(&format!("/api/plugins/{DEMO}/api/hello")).await;
    assert_eq!(s, StatusCode::OK, "{hello}");
    // Test users have no full name: they are greeted by user name.
    assert_eq!(hello["message"], format!("Howdy, {admin_name}!"), "{hello}");
    let (s, note) = a
        .post(
            &format!("/api/plugins/{DEMO}/api/notes"),
            json!({"text": "from the test"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{note}");
    let (_, notes) = a.get(&format!("/api/plugins/{DEMO}/api/notes")).await;
    assert!(
        notes
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["text"] == "from the test")
    );
    assert_eq!(
        a.get(&format!("/api/plugins/{DEMO}/api/nope")).await.0,
        StatusCode::NOT_FOUND
    );

    // Events: a new project reaches the WASM plugin, numbering, the webhook and the sidecar.
    let (_, before) = a.get(&format!("/api/plugins/{DEMO}/api/events")).await;
    let before = before["project.created"].as_i64().unwrap_or(0);
    let (_, design) = a
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "Plugin Design", "scope": "global"}),
        )
        .await;
    let pname = format!("Plugin project {}", axiom_crypto::hash::random_hex(3));
    let (_, project) = a
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": pname, "project_type": design["id"]}),
        )
        .await;
    let pid = project["id"].as_str().unwrap().to_string();
    let mut counted = 0;
    for _ in 0..50 {
        let (_, ev) = a.get(&format!("/api/plugins/{DEMO}/api/events")).await;
        counted = ev["project.created"].as_i64().unwrap_or(0);
        if counted > before {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(counted, before + 1);
    wait_for(|| {
        mock.received
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.1["event"]["project_id"] == pid.as_str())
            .count()
            >= 2
    })
    .await;
    let received = mock.received.lock().unwrap().clone();
    let hook = received
        .iter()
        .find(|r| r.0 == "webhook" && r.1["event"]["project_id"] == pid.as_str())
        .expect("webhook delivered");
    assert_eq!(hook.1["ok"], true, "webhook signature");
    assert_eq!(hook.1["event"]["type"], "project.created");
    let side = received
        .iter()
        .find(|r| r.0 == "sidecar" && r.1["event"]["project_id"] == pid.as_str())
        .expect("sidecar event delivered");
    assert_eq!(side.1["ok"], true, "sidecar event signature");
    let mut tagged = false;
    for _ in 0..30 {
        let (_, p) = a.get(&format!("/api/v1/pentestprojects/{pid}/")).await;
        if p["tags"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t.as_str().unwrap_or("").starts_with("#T-"))
        {
            tagged = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(tagged, "numbering tag");
    let numbering = axiom_plugins::builtin::numbering::ID;
    let (_, number) = a
        .get(&format!("/api/plugins/{numbering}/api/projects/{pid}"))
        .await;
    let tag = number["tag"].as_str().unwrap().to_string();
    assert!(
        tag.len() == 6 && tag.starts_with("#T-") && number["number"].is_number(),
        "{number}"
    );
    // Numbers keep counting up.
    let (_, second) = a
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": format!("{pname} 2"), "project_type": design["id"]}),
        )
        .await;
    let mut next = Value::Null;
    for _ in 0..30 {
        let (_, n) = a
            .get(&format!(
                "/api/plugins/{numbering}/api/projects/{}",
                second["id"].as_str().unwrap()
            ))
            .await;
        if n["number"].is_number() {
            next = n;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        next["number"].as_i64(),
        number["number"].as_i64().map(|n| n + 1),
        "{next}"
    );

    // The WASM plugin calls the AXIOM API as the requesting user.
    let (_, projects) = a.get(&format!("/api/plugins/{DEMO}/api/projects")).await;
    assert!(
        projects["names"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n == pname.as_str()),
        "{projects}"
    );

    // Sidecar proxy with signed identity.
    let sid = SIDECAR_ID;
    let (s, echo) = a.get(&format!("/api/plugins/{sid}/api/echo")).await;
    assert_eq!(s, StatusCode::OK, "{echo}");
    assert_eq!(echo["signature_ok"], true);
    assert_eq!(echo["user"]["username"], admin_name.as_str());

    // scanimport: a Nessus report becomes findings; a tagged template is used when present.
    // (Templates of earlier runs with the same tag are removed, so this one is chosen.)
    let (_, old) = a
        .get("/api/v1/findingtemplates/?tag=import:nessus:900003&page_size=100")
        .await;
    for t in old["results"].as_array().into_iter().flatten() {
        let id = t["id"].as_str().unwrap();
        let (s, _) = a.delete(&format!("/api/v1/findingtemplates/{id}/")).await;
        assert!(s.is_success(), "{s}");
    }
    let (_, tmpl) = a
        .post(
            "/api/v1/findingtemplates/",
            json!({"tags": ["import:nessus:900003"], "translations": [{"language": "en-US", "is_main": true, "data": {"title": "Weak SSH MACs (template)", "description": "Template text"}}]}),
        )
        .await;
    assert!(tmpl["id"].is_string(), "{tmpl}");
    let nessus = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sample.nessus"),
    )
    .unwrap();
    let scan = axiom_plugins::builtin::scans::ID;
    let (s, formats) = a.get(&format!("/api/plugins/{scan}/api/formats")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(formats.as_array().unwrap().len(), 4, "{formats}");
    // One step: read, match and import everything but informational results.
    let (s, res) = a
        .post_multipart(
            &format!("/api/plugins/{scan}/api/projects/{pid}/import"),
            &[],
            Some(("file", "scan.nessus", &nessus)),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{res}");
    assert_eq!(res["created"], 2);
    let (_, findings) = a
        .get(&format!("/api/v1/pentestprojects/{pid}/findings/"))
        .await;
    let titles: Vec<&str> = findings
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["data"]["title"].as_str().unwrap_or(""))
        .collect();
    assert!(titles.contains(&"Weak TLS protocol enabled"), "{titles:?}");
    assert!(titles.contains(&"Weak SSH MACs (template)"), "{titles:?}");
    let tls = findings
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["data"]["title"] == "Weak TLS protocol enabled")
        .unwrap();
    assert_eq!(
        tls["data"]["affected_components"],
        json!(["10.0.0.5:443/tcp (www)", "10.0.0.6:443/tcp (www)"])
    );
    assert_eq!(
        tls["data"]["cvss"],
        "CVSS:3.0/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:N/A:N"
    );
    let ssh = findings
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["data"]["title"] == "Weak SSH MACs (template)")
        .unwrap();
    assert_eq!(
        ssh["template"], tmpl["id"],
        "the template link is kept: {ssh}"
    );
    assert_eq!(ssh["data"]["description"], "Template text");
    assert_eq!(
        ssh["data"]["affected_components"],
        json!(["10.0.0.6:22/tcp (ssh)"])
    );
    // Review flow: the preview lists what would be added (informational results too, not
    // selected) …
    let (s, parsed) = a
        .post_multipart(
            &format!("/api/plugins/{scan}/api/projects/{pid}/preview"),
            &[],
            Some(("file", "scan.nessus", &nessus)),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{parsed}");
    assert_eq!(parsed["files"][0]["tool"], "nessus");
    let found = parsed["findings"].as_array().unwrap();
    assert_eq!(found.len(), 3, "informational results are offered too");
    assert_eq!(
        found[0]["title"], "Weak TLS protocol enabled",
        "highest level first"
    );
    assert_eq!(found[0]["level"], "high");
    let info = found.iter().find(|f| f["level"] == "info").unwrap();
    assert_eq!(info["selected"], false);
    let ssh = found.iter().find(|f| f["key"] == "nessus:900003").unwrap();
    assert_eq!(ssh["template"]["matched_by"], "tag");
    assert_eq!(ssh["template"]["tag"], "import:nessus:900003");
    assert_eq!(ssh["template"]["id"], tmpl["id"]);
    assert_eq!(ssh["title"], "Weak SSH MACs (template)");
    assert_eq!(ssh["scanner_title"], "SSH weak MAC algorithms");
    // … Nmap results become one finding listing the open services …
    let nmap = br#"<?xml version="1.0"?><nmaprun><host><address addr="10.9.9.9" addrtype="ipv4"/><ports><port protocol="tcp" portid="22"><state state="open"/><service name="ssh"/></port><port protocol="tcp" portid="23"><state state="closed"/></port></ports></host></nmaprun>"#;
    let (s, parsed) = a
        .post_multipart(
            &format!("/api/plugins/{scan}/api/projects/{pid}/preview"),
            &[],
            Some(("file", "scan.xml", nmap)),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{parsed}");
    let offered = parsed["findings"].as_array().unwrap().clone();
    assert_eq!(offered.len(), 1, "{parsed}");
    assert_eq!(offered[0]["title"], "Open network services");
    assert_eq!(offered[0]["selected"], true);
    assert_eq!(
        offered[0]["affected_components"],
        json!(["10.9.9.9:22/tcp (ssh)"])
    );
    // … and import creates the selection as sent back.
    let (s, made) = a
        .post(
            &format!("/api/plugins/{scan}/api/projects/{pid}/import"),
            json!({"findings": offered}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{made}");
    assert_eq!(made["created"], 1);
    let (_, services) = a
        .get(&format!(
            "/api/v1/pentestprojects/{pid}/findings/{}/",
            made["findings"][0]["id"].as_str().unwrap()
        ))
        .await;
    assert_eq!(
        services["data"]["affected_components"],
        json!(["10.9.9.9:22/tcp (ssh)"]),
        "{services}"
    );
    // Unreadable files and empty selections are rejected.
    let (s, err) = a
        .post_multipart(
            &format!("/api/plugins/{scan}/api/projects/{pid}/import"),
            &[],
            Some(("file", "x.txt", b"hello")),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{err}");
    assert!(
        err["detail"]
            .as_str()
            .unwrap()
            .starts_with("Unknown file format"),
        "{err}"
    );
    let (s, err) = a
        .post(
            &format!("/api/plugins/{scan}/api/projects/{pid}/import"),
            json!({"findings": []}),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{err}");
    // Finding events from the import reached the webhook too.
    wait_for(|| {
        mock.received
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.0 == "webhook" && r.1["event"]["type"] == "finding.created")
    })
    .await;
    assert!(
        mock.received
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.0 == "webhook" && r.1["event"]["type"] == "finding.created")
    );

    // mdexport: a ZIP with one file per section and finding …
    let mdx = axiom_plugins::builtin::mdexport::ID;
    let (s, zip, h) = a
        .raw(
            Method::GET,
            &format!("/api/plugins/{mdx}/api/projects/{pid}/export"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h["content-type"], "application/zip");
    let files = unzip(&zip);
    let readme = files
        .iter()
        .find(|(n, _)| n.ends_with("/README.md"))
        .expect("README.md");
    assert!(readme.1.starts_with(&format!("# {pname}")), "{}", readme.1);
    let tls = files
        .iter()
        .find(|(n, _)| n.contains("/findings/") && n.ends_with("-weak-tls-protocol-enabled.md"))
        .unwrap_or_else(|| panic!("{:?}", files.iter().map(|f| &f.0).collect::<Vec<_>>()));
    assert!(
        tls.1
            .starts_with("---\ntitle: \"Weak TLS protocol enabled\"\n")
            && tls
                .1
                .contains("\ncvss: \"CVSS:3.0/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:N/A:N\"\n")
            && tls.1.contains("\nseverity: \"high\"\n")
            && tls.1.contains("- 10.0.0.6:443/tcp (www)"),
        "{}",
        tls.1
    );
    assert!(readme.1.contains("Weak TLS protocol enabled](findings/"));
    assert!(files.iter().any(|(n, _)| n.contains("/sections/")));
    // … or one document.
    let (s, md, h) = a
        .raw(
            Method::GET,
            &format!("/api/plugins/{mdx}/api/projects/{pid}/export?format=md"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        h["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/markdown")
    );
    let md = String::from_utf8(md).unwrap();
    assert!(
        md.starts_with(&format!("# {pname}"))
            && md.contains("## Weak TLS protocol enabled")
            && md.contains("10.0.0.6:443/tcp"),
        "{md}"
    );

    // hooks: the delivery log for administrators.
    let hooks = axiom_plugins::builtin::hooks::ID;
    let (s, log) = a.get(&format!("/api/plugins/{hooks}/api/deliveries")).await;
    assert_eq!(s, StatusCode::OK, "{log}");
    assert!(
        log.as_array()
            .unwrap()
            .iter()
            .any(|d| d["event"] == "project.created" && d["status"] == "delivered"),
        "{log}"
    );
    let (s, eps) = a.get(&format!("/api/plugins/{hooks}/api/endpoints")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(eps["endpoints"][0]["url"], format!("{base}/hook"));
    let (s, _) = a
        .post(&format!("/api/plugins/{hooks}/api/test"), json!({}))
        .await;
    assert_eq!(s, StatusCode::OK);
    wait_for(|| {
        mock.received
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.0 == "webhook" && r.1["event"]["type"] == "ping")
    })
    .await;
    assert!(
        mock.received
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.0 == "webhook" && r.1["event"]["type"] == "ping" && r.1["ok"] == true)
    );

    // Disabled or unknown plugins are not reachable.
    assert_eq!(
        a.get("/api/plugins/00000000-0000-0000-0000-000000000000/api/hello")
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    drop(registry);
    let _ = std::fs::remove_dir_all(side_dir);
}
