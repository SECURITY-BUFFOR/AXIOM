//! Regression tests for the security review of December 2026: user files never run as active
//! content, changes to how one signs in need a confirmed identity, and second factors hold
//! against parallel requests.
//!
//! Run with `DATABASE_URL=… cargo test -p axiom-http --test security -- --include-ignored`.

mod common;

use std::sync::Arc;

use axiom_core::AppContext;
use axiom_core::users::{CreateUserInput, UserService};
use common::*;
use http::{HeaderMap, Method, StatusCode, header};
use serde_json::{Value, json};

const SELF: &str = "/api/v1/pentestusers/self/";

/// Superuser in admin mode.
async fn admin(ctx: &AppContext) -> Client {
    let (name, pw) = create_user(ctx, true).await;
    let mut a = confirmed(ctx, &name, &pw).await;
    let (s, body) = a
        .post("/api/v1/pentestusers/self/admin/enable/", json!({}))
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    a
}

/// Signed in and confirmed the identity a moment ago (a second sign-in in the session).
async fn confirmed(ctx: &AppContext, name: &str, pw: &str) -> Client {
    let mut c = login(ctx, name, pw).await;
    let (s, body) = c
        .post(
            "/api/v1/auth/login/",
            json!({"username": name, "password": pw}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    c
}

/// A client that uses an API token of the account.
async fn with_token(ctx: &AppContext, name: &str, pw: &str) -> Client {
    let mut c = confirmed(ctx, name, pw).await;
    let (s, tok) = c
        .post(
            "/api/v1/pentestusers/self/apitokens/",
            json!({"name": "test"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{tok}");
    let mut t = Client::new(ctx.clone());
    t.bearer = Some(tok["token"].as_str().unwrap().to_string());
    t
}

async fn user_manager(ctx: &AppContext) -> (String, String) {
    let username = format!("manager-{}", axiom_crypto::hash::random_hex(6));
    let password = format!("Pw-{}-xyz!", axiom_crypto::hash::random_hex(8));
    UserService::create(
        ctx,
        CreateUserInput {
            username: username.clone(),
            password: Some(password.clone()),
            is_active: true,
            is_user_manager: true,
            can_login_local: true,
            ..Default::default()
        },
    )
    .await
    .expect("create user manager");
    (username, password)
}

fn assert_refused(what: &str, (status, body): (StatusCode, Value), code: &str) {
    assert_eq!(status, StatusCode::FORBIDDEN, "{what}: {body}");
    assert_eq!(body["code"], code, "{what}: {body}");
}

// ---- user files ----

fn text(h: &HeaderMap, name: header::HeaderName) -> String {
    h.get(name)
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default()
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn user_files_never_run_as_active_content() {
    let Some(ctx) = context().await else { return };
    let mut a = admin(&ctx).await;
    let (_, design) = a
        .post(
            "/api/v1/projecttypes/",
            json!({"name": "Files", "scope": "global"}),
        )
        .await;
    let base = format!(
        "/api/v1/projecttypes/{}/assets/",
        design["id"].as_str().unwrap()
    );
    let png = tiny_png();
    let script: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>";
    // (name, content, expected type, shown in the browser)
    let cases: [(&str, &[u8], &str, bool); 9] = [
        ("logo.png", &png, "image/png", true),
        ("font.woff2", b"wOF2", "font/woff2", true),
        ("drawing.svg", script, "image/svg+xml", false),
        ("page.html", script, "application/octet-stream", false),
        ("page.xhtml", script, "application/octet-stream", false),
        ("page.xml", script, "application/octet-stream", false),
        ("page.mht", script, "application/octet-stream", false),
        ("code.js", b"alert(1)", "application/octet-stream", false),
        ("code.mjs", b"alert(1)", "application/octet-stream", false),
    ];
    for (name, data, content_type, inline) in cases {
        let (s, up) = a
            .post_multipart(&base, &[("name", name)], Some(("file", name, data)))
            .await;
        assert_eq!(s, StatusCode::CREATED, "{name}: {up}");
        for url in [
            format!("{base}{}/", up["id"].as_str().unwrap()),
            format!("{base}name/{name}"),
        ] {
            let (s, body, h) = a.raw(Method::GET, &url, None).await;
            assert_eq!(s, StatusCode::OK, "{url}");
            if text(&h, header::CONTENT_TYPE) == "application/json" {
                continue; // The detail route answers with the file's data, not its content.
            }
            assert_eq!(body, data, "{url}");
            assert_eq!(text(&h, header::CONTENT_TYPE), content_type, "{name}");
            let disposition = text(&h, header::CONTENT_DISPOSITION);
            assert_eq!(disposition.starts_with("inline"), inline, "{name}");
            assert_eq!(disposition.starts_with("attachment"), !inline, "{name}");
            let csp = text(&h, header::CONTENT_SECURITY_POLICY);
            assert!(
                csp.contains("sandbox") && csp.contains("default-src 'none'"),
                "{name}: {csp}"
            );
            assert!(!csp.contains("script-src"), "{name}: {csp}");
            assert_eq!(text(&h, header::X_CONTENT_TYPE_OPTIONS), "nosniff");
        }
    }

    // Project files and working files: a script must not be loadable from AXIOM's own origin.
    let (_, project) = a
        .post(
            "/api/v1/pentestprojects/",
            json!({"name": "Files", "project_type": design["id"]}),
        )
        .await;
    let project = format!(
        "/api/v1/pentestprojects/{}",
        project["id"].as_str().unwrap()
    );
    let (s, up) = a
        .post_multipart(
            &format!("{project}/upload/"),
            &[("name", "code.js")],
            Some(("file", "code.js", b"alert(1)")),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{up}");
    let (s, up) = a
        .post_multipart(
            &format!("{project}/fieldwork/upload/"),
            &[],
            Some(("file", "code.js", b"alert(1)")),
        )
        .await;
    assert!(s.is_success(), "{up}");
    let item = up["id"]
        .as_str()
        .or_else(|| up[0]["id"].as_str())
        .unwrap_or_else(|| panic!("{up}"));
    for url in [
        format!("{project}/files/name/code.js"),
        format!("{project}/fieldwork/{item}/download/"),
    ] {
        let (s, body, h) = a.raw(Method::GET, &url, None).await;
        assert_eq!(s, StatusCode::OK, "{url}");
        assert_eq!(body, b"alert(1)");
        assert_eq!(
            text(&h, header::CONTENT_TYPE),
            "application/octet-stream",
            "{url}"
        );
        assert!(text(&h, header::CONTENT_DISPOSITION).starts_with("attachment"));
    }
}

// ---- changing how one signs in ----

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn own_email_and_username_need_a_confirmed_identity() {
    let Some(ctx) = context().await else { return };
    let (name, pw) = create_user(&ctx, false).await;
    let mut c = login(&ctx, &name, &pw).await;
    let mut t = with_token(&ctx, &name, &pw).await;
    let id = c.get(SELF).await.1["id"].as_str().unwrap().to_string();
    let by_id = format!("/api/v1/pentestusers/{id}/");

    // The email address receives password-reset links: whoever changes it owns the account.
    for path in [SELF, by_id.as_str()] {
        for change in [
            json!({"email": "attacker@example.test"}),
            json!({"username": format!("{name}-x")}),
        ] {
            assert_refused(
                "browser session",
                c.patch(path, change.clone()).await,
                "reauth-required",
            );
            assert_refused(
                "API token",
                t.patch(path, change).await,
                "permission_denied_with_apitoken_auth",
            );
        }
    }
    let (_, me) = c.get(SELF).await;
    assert_eq!(me["email"], Value::Null);
    assert_eq!(me["username"], name.as_str());

    // Other personal data, also sent together with an unchanged address, as the form does.
    for client in [&mut c, &mut t] {
        let (s, body) = client
            .patch(
                SELF,
                json!({"username": name, "email": "", "first_name": "Ada", "phone": "1"}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["first_name"], "Ada");
    }

    let mut ok = confirmed(&ctx, &name, &pw).await;
    let (s, body) = ok.patch(SELF, json!({"email": "owner@example.test"})).await;
    assert_eq!(s, StatusCode::OK, "{body}");
    assert_eq!(body["email"], "owner@example.test");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn user_managers_confirm_their_identity_for_their_own_account() {
    let Some(ctx) = context().await else { return };
    let (name, pw) = user_manager(&ctx).await;
    let (other, _) = create_user(&ctx, false).await;
    let mut c = login(&ctx, &name, &pw).await;
    let mut t = with_token(&ctx, &name, &pw).await;
    let id = c.get(SELF).await.1["id"].as_str().unwrap().to_string();
    let new_pw = json!({"password": "Another-Pw-2026!"});
    let email = json!({"email": "attacker@example.test"});
    let identity = json!({"provider": "sso", "identifier": "attacker"});

    for uid in ["self", id.as_str()] {
        let base = format!("/api/v1/pentestusers/{uid}");
        for (client, code) in [
            (&mut c, "reauth-required"),
            (&mut t, "permission_denied_with_apitoken_auth"),
        ] {
            assert_refused(
                "own password",
                client
                    .post(&format!("{base}/reset-password/"), new_pw.clone())
                    .await,
                code,
            );
            assert_refused(
                "own email",
                client.patch(&format!("{base}/"), email.clone()).await,
                code,
            );
            assert_refused(
                "own identity",
                client
                    .post(&format!("{base}/identities/"), identity.clone())
                    .await,
                code,
            );
        }
    }
    // The old password still works.
    let mut ok = confirmed(&ctx, &name, &pw).await;

    // Managing other accounts works as before.
    let (_, found) = c
        .get(&format!("/api/v1/pentestusers/?search={other}"))
        .await;
    let other_id = found["results"][0]["id"].as_str().unwrap().to_string();
    let (s, body) = c
        .post(
            &format!("/api/v1/pentestusers/{other_id}/reset-password/"),
            new_pw.clone(),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    let (s, body) = c
        .patch(
            &format!("/api/v1/pentestusers/{other_id}/"),
            json!({"email": "other@example.test"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");

    // And so does the own account after confirming the identity.
    let (s, body) = ok
        .post(
            &format!("/api/v1/pentestusers/{id}/reset-password/"),
            new_pw,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{body}");
}

// ---- second factors ----

/// Registers a TOTP app and backup codes; returns `(name, password, totp, backup codes)`.
async fn user_with_mfa(ctx: &AppContext) -> (String, String, totp_rs::TOTP, Vec<String>) {
    let (name, pw) = create_user(ctx, false).await;
    let mut c = confirmed(ctx, &name, &pw).await;
    let mfa = "/api/v1/pentestusers/self/mfa/register";
    let (_, begin) = c.post(&format!("{mfa}/totp/begin/"), json!({})).await;
    let secret = begin["s"].as_str().unwrap().to_string();
    let totp = totp_rs::TOTP::new_unchecked(
        totp_rs::Algorithm::SHA1,
        6,
        1,
        30,
        totp_rs::Secret::Encoded(secret).to_bytes().unwrap(),
        None,
        String::new(),
    );
    let (s, body) = c
        .post(
            &format!("{mfa}/totp/complete/"),
            json!({"code": totp.generate_current().unwrap()}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{body}");
    let (_, codes) = c.post(&format!("{mfa}/backup/begin/"), json!({})).await;
    let (s, body) = c.post(&format!("{mfa}/backup/complete/"), json!({})).await;
    assert_eq!(s, StatusCode::CREATED, "{body}");
    let codes = codes["backup_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_string())
        .collect();
    (name, pw, totp, codes)
}

/// Signs in with one code per entry of `codes`, all second steps at the same time.
async fn parallel_codes(
    ctx: &AppContext,
    name: &str,
    pw: &str,
    method: &str,
    codes: Vec<String>,
) -> Vec<(StatusCode, Value)> {
    let mut waiting = Vec::new();
    for code in codes {
        let mut c = Client::new(ctx.clone());
        let (s, body) = c
            .post(
                "/api/v1/auth/login/",
                json!({"username": name, "password": pw}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["status"], "mfa-required", "{body}");
        let id = body["mfa"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["method_type"] == method)
            .unwrap()["id"]
            .clone();
        waiting.push((c, json!({"id": id, "code": code})));
    }
    let barrier = Arc::new(tokio::sync::Barrier::new(waiting.len()));
    let tasks: Vec<_> = waiting
        .into_iter()
        .map(|(mut c, body)| {
            let barrier = barrier.clone();
            tokio::spawn(async move {
                barrier.wait().await;
                c.post("/api/v1/auth/login/code/", body).await
            })
        })
        .collect();
    let mut out = Vec::new();
    for t in tasks {
        out.push(t.await.unwrap());
    }
    out
}

fn successes(answers: &[(StatusCode, Value)]) -> usize {
    answers.iter().filter(|a| a.0 == StatusCode::OK).count()
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn the_code_of_the_registration_signs_nobody_in() {
    let Some(ctx) = context().await else { return };
    let (name, pw, totp, _) = user_with_mfa(&ctx).await;
    // Neither that code nor one from before it, in case the next half minute has begun.
    let seen = totp.generate(chrono::Utc::now().timestamp() as u64 - 30);
    let current = totp.generate_current().unwrap();
    let answers = parallel_codes(&ctx, &name, &pw, "totp", vec![seen]).await;
    assert_eq!(successes(&answers), 0, "{answers:?}");
    let answers = parallel_codes(&ctx, &name, &pw, "totp", vec![current]).await;
    assert_eq!(successes(&answers), 0, "{answers:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs DATABASE_URL"]
async fn a_second_factor_code_works_once() {
    let Some(ctx) = context().await else { return };
    let (name, pw, totp, backup) = user_with_mfa(&ctx).await;
    // The code after the one of the registration.
    let code = totp.generate(chrono::Utc::now().timestamp() as u64 + 30);
    let answers = parallel_codes(&ctx, &name, &pw, "totp", vec![code; 12]).await;
    assert_eq!(successes(&answers), 1, "TOTP code: {answers:?}");

    let answers = parallel_codes(&ctx, &name, &pw, "backup", vec![backup[0].clone(); 12]).await;
    assert_eq!(successes(&answers), 1, "backup code: {answers:?}");

    // Different codes at the same time all work, and every one of them is used up.
    let several = backup[1..7].to_vec();
    let answers = parallel_codes(&ctx, &name, &pw, "backup", several.clone()).await;
    assert_eq!(successes(&answers), 6, "different codes: {answers:?}");
    let answers = parallel_codes(&ctx, &name, &pw, "backup", several).await;
    assert_eq!(successes(&answers), 0, "used codes: {answers:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs DATABASE_URL"]
async fn parallel_wrong_codes_stop_at_the_limit() {
    let Some(mut ctx) = context().await else {
        return;
    };
    let mut settings = (*ctx.settings).clone();
    settings.mfa_max_failed_attempts = 3;
    ctx.settings = Arc::new(settings);
    let (name, pw, totp, _) = user_with_mfa(&ctx).await;
    // Not a valid code now or in the neighbouring time steps.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let valid: Vec<String> = (0..6).map(|i| totp.generate(now - 60 + i * 30)).collect();
    let wrong: Vec<String> = (0..)
        .map(|n| format!("{n:06}"))
        .filter(|c| !valid.contains(c))
        .take(12)
        .collect();
    let answers = parallel_codes(&ctx, &name, &pw, "totp", wrong).await;
    let checked = answers
        .iter()
        .filter(|a| a.0 == StatusCode::BAD_REQUEST)
        .count();
    let locked = answers
        .iter()
        .filter(|a| a.1["code"] == "mfa-locked")
        .count();
    assert_eq!((checked, locked), (3, 9), "{answers:?}");
}

const REGISTER: &str = "/api/v1/pentestusers/self/mfa/register";

async fn factor_names(c: &mut Client) -> Vec<String> {
    let (_, all) = c.get("/api/v1/pentestusers/self/mfa/").await;
    let mut names: Vec<String> = all
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap().to_string())
        .collect();
    names.sort();
    names
}

/// Gives an account an authenticator app that nobody has.
async fn add_app(ctx: &AppContext, id: uuid::Uuid) {
    let sealed = ctx.cipher.enc_json(&json!({"secret": "A"})).unwrap();
    axiom_db::mfa::insert(&ctx.db.pool, id, "totp", "Phone", true, &sealed)
        .await
        .unwrap();
}

/// The codes are for the day when somebody does not have their phone with them. On their own, they
/// would be a second password that the browser keeps next to the first.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn backup_codes_are_no_second_factor_of_their_own() {
    let Some(ctx) = context().await else { return };
    let (name, pw) = create_user(&ctx, false).await;
    let mut c = confirmed(&ctx, &name, &pw).await;
    let (_, me) = c.get("/api/v1/pentestusers/self/").await;
    let id = me["id"].as_str().unwrap().parse().unwrap();
    let (begin, complete) = (
        format!("{REGISTER}/backup/begin/"),
        format!("{REGISTER}/backup/complete/"),
    );
    let (status, v) = c.post(&begin, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["detail"].as_str().unwrap().contains("app"), "{v}");

    // They take their phone away while they look at the codes.
    add_app(&ctx, id).await;
    let (status, v) = c.post(&begin, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    axiom_db::mfa::delete_all(&ctx.db.pool, id).await.unwrap();
    let (status, v) = c.post(&complete, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");
    let (_, me) = c.get("/api/v1/pentestusers/self/").await;
    assert_eq!(me["is_mfa_enabled"], false);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn old_backup_codes_stay_until_new_ones_are_stored() {
    let Some(ctx) = own_context(|_| {}).await else {
        return;
    };
    let (name, pw) = create_user(&ctx, false).await;
    let mut c = confirmed(&ctx, &name, &pw).await;
    let (_, me) = c.get("/api/v1/pentestusers/self/").await;
    add_app(&ctx, me["id"].as_str().unwrap().parse().unwrap()).await;
    let mut store = async |name: &str| {
        let (status, _) = c
            .post(&format!("{REGISTER}/backup/begin/"), json!({}))
            .await;
        assert_eq!(status, StatusCode::OK);
        let url = format!("{REGISTER}/backup/complete/");
        let (status, _) = c.post(&url, json!({"name": name})).await;
        (status, factor_names(&mut c).await)
    };
    assert_eq!(store("First").await.1, ["First", "Phone"]);
    axiom_db::sqlx::query("ALTER TABLE mfa_methods ADD CHECK (name <> 'Broken')")
        .execute(&ctx.db.pool)
        .await
        .unwrap();
    let (status, names) = store("Broken").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(names, ["First", "Phone"]);
    let (status, names) = store("Second").await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(names, ["Phone", "Second"]);
}

/// Browsers remember it, so it must not come from a server that also answers without TLS.
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn browsers_are_told_to_use_https_only_behind_tls() {
    for tls in [true, false] {
        let Some(ctx) = own_context(|s| s.secure_cookies = tls).await else {
            return;
        };
        let mut c = Client::new(ctx);
        let page = "/api/public/utils/healthcheck/";
        let (_, _, headers) = c.raw(Method::GET, page, None).await;
        let hsts = headers.get("strict-transport-security");
        let hsts = hsts.map(|h| h.to_str().unwrap().to_string());
        assert_eq!(hsts, tls.then(|| "max-age=31536000".to_string()));
    }
}
