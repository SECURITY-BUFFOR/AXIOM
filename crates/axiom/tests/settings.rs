//! Settings that cannot be used: every program says which one, and does not start.

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const KEYS: &str = r#"[{"id":"a","key":"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="},
    {"id":"gone","key":"ICEiIyQlJicoKSorLC0uLzAxMjM0NTY3ODk6Ozw9Pj8=","revoked":true}]"#;

/// Runs a program that has everything it needs but a database, for ten seconds at most.
fn run(folder: &Path, command: &str, settings: &[(&str, &str)]) -> Output {
    let mut program = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .arg(command)
        .current_dir(folder)
        .env_clear()
        .env("DATABASE_URL", "postgres://nobody@127.0.0.1:1/none")
        .env(
            "SECRET_KEY",
            "only-for-this-test-0123456789-0123456789-0123456789",
        )
        .env("ENCRYPTION_KEYS", KEYS)
        .env("DEFAULT_ENCRYPTION_KEY_ID", "a")
        .env("BIND_ADDRESS", "127.0.0.1:0")
        .envs(settings.iter().copied())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let began = Instant::now();
    while program.try_wait().unwrap().is_none() {
        if began.elapsed() > Duration::from_secs(10) {
            program.kill().unwrap();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    program.wait_with_output().unwrap()
}

#[test]
fn a_setting_that_cannot_be_used_stops_every_program() {
    let folder = std::env::temp_dir();
    let plaintext = ("ENCRYPTION_PLAINTEXT_FALLBACK", "true");
    let wrong: &[&[(&str, &str)]] = &[
        &[("DISABLE_SHARING", "maybe")],
        &[("GUEST_USERS_CAN_DELETE_PROJECTS", "nein")],
        &[("ARCHIVING_THRESHOLD", "two")],
        &[("DATABASE_POOL_MAX", "many")],
        &[("PDF_RENDER_CONCURRENCY", "0")],
        &[("EMAIL_PORT", "587/tls")],
        &[("SESSION_COOKIE_AGE", "0")],
        &[("PDF_RENDERING_TIME_LIMIT", "0")],
        &[("DEFAULT_ENCRYPTION_KEY_ID", "b")],
        &[("DEFAULT_ENCRYPTION_KEY_ID", "b"), plaintext],
        &[("DEFAULT_ENCRYPTION_KEY_ID", "gone"), plaintext],
        &[("DEFAULT_ENCRYPTION_KEY_ID", ""), plaintext],
        &[("ENCRYPTION_KEYS", "[ ]")],
    ];
    std::thread::scope(|scope| {
        for settings in wrong {
            for command in ["check", "serve", "worker"] {
                let folder = &folder;
                scope.spawn(move || {
                    let out = run(folder, command, settings);
                    let said = [out.stdout, out.stderr].concat();
                    let said = String::from_utf8_lossy(&said);
                    assert!(!out.status.success(), "{command} {settings:?}: {said}");
                    let error = said.lines().find(|l| l.to_lowercase().starts_with("error"));
                    let named = error.is_some_and(|l| l.contains(settings[0].0));
                    assert!(named, "{command} {settings:?}: {said}");
                    assert!(!said.contains("AAECAwQF"), "{said}");
                });
            }
        }
    });
}
