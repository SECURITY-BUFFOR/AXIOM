//! Render host against real Chromium and the built bundle. Skipped when either is missing;
//! the PDF service part runs when `PDF_SIDECAR_URL` is set.
//!
//! `PDF_RENDER_SCRIPT_PATH=$PWD/web/rendering/dist/bundle.js cargo test -p axiom-render --test host`

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axiom_render::{HostConfig, Job, PdfOptions, RenderHost, Resources};
use bytes::Bytes;
use serde_json::json;

fn config(sidecar: Option<String>) -> Option<HostConfig> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let script = std::env::var("PDF_RENDER_SCRIPT_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| root.join("web/rendering/dist/bundle.js"));
    let chromium = std::env::var("CHROMIUM_EXECUTABLE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/usr/bin/chromium"));
    if !script.is_file() || !chromium.is_file() {
        eprintln!("skipped: bundle or chromium missing");
        return None;
    }
    Some(HostConfig {
        chromium_executable: chromium,
        script_path: script,
        sidecar_url: sidecar,
        time_limit: Duration::from_secs(60),
        concurrency: 2,
    })
}

fn job(template: &str) -> Job {
    Job {
        template: template.to_string(),
        styles: Some("@import \"/assets/global/base.css\";".to_string()),
        data: json!({"report": {"title": "Hello", "language": "de-DE"}, "finding_groups": [], "pentesters": []}),
        language: None,
    }
}

/// A report with one text of a finding, as somebody wrote it.
fn text_job(text: &str) -> Job {
    Job {
        template: "<markdown :text=\"report.text\" />".to_string(),
        styles: None,
        data: json!({"report": {"text": text}, "finding_groups": [], "pentesters": []}),
        language: None,
    }
}

fn no_resources() -> Arc<Resources> {
    Arc::new(Resources::new())
}

/// The host makes a report again after something went wrong with another one.
async fn assert_works(host: &RenderHost) {
    let ok = host.render_html(&job("<p>after</p>"), no_resources()).await;
    assert!(ok.is_ok(), "{:?}", ok.messages);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_script_that_opens_a_dialog_does_not_stop_the_report() {
    let Some(cfg) = config(None) else { return };
    let host = RenderHost::new(cfg);
    let t = Instant::now();
    let out = host
        .render_html(
            &text_job(
                "We sent <img src=x onerror=alert(1001)> in the name.\n\n<script>confirm(1002)</script>",
            ),
            no_resources(),
        )
        .await;
    assert!(t.elapsed() < Duration::from_secs(20), "{:?}", t.elapsed());
    assert!(out.is_ok(), "{:?}", out.messages);
    assert!(out.html.contains("in the name."), "{}", out.html);
    // The picture may only be found missing when the report is done already.
    assert!(
        out.messages.iter().any(|m| !m.is_error()
            && m.message == "A script in the report opened a dialog"
            && m.details.as_deref().unwrap_or_default().contains("1002")),
        "{:?}",
        out.messages
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_million_errors_are_cut() {
    let Some(cfg) = config(None) else { return };
    let host = RenderHost::new(cfg);
    let t = Instant::now();
    let out = host
        .render_html(
            &text_job("<script>for (let i = 0; i < 1e6; i++) dispatchEvent(new ErrorEvent('error', {message: 'e' + i}))</script>"),
            no_resources(),
        )
        .await;
    assert!(t.elapsed() < Duration::from_secs(30), "{:?}", t.elapsed());
    assert!(out.messages.len() <= 501, "{}", out.messages.len());
    assert!(out.messages.iter().any(|m| m.is_error()));
    assert!(
        out.messages
            .iter()
            .any(|m| m.message == "Further messages were omitted")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_that_is_too_large_is_refused() {
    let Some(cfg) = config(None) else { return };
    let host = RenderHost::new(cfg);
    let out = host
        .render_html(
            &text_job("<script>document.title = 'x'.repeat(3e8)</script>"),
            no_resources(),
        )
        .await;
    assert_eq!(out.status, "failed");
    assert!(out.html.is_empty());
    assert!(
        out.messages.iter().any(|m| m
            .details
            .as_deref()
            .unwrap_or_default()
            .contains("too large")),
        "{:?}",
        out.messages
    );
    assert_works(&host).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_hangs_after_the_render_is_given_up() {
    let Some(mut cfg) = config(None) else { return };
    cfg.time_limit = Duration::from_secs(3);
    cfg.concurrency = 1;
    let host = RenderHost::new(cfg);
    let out = tokio::time::timeout(
        Duration::from_secs(30),
        host.render_extract(
            &text_job("<script>addEventListener('axiom-render-done', () => setTimeout(() => { for (;;) {} }, 0))</script>"),
            no_resources(),
            "document.body.innerHTML",
        ),
    )
    .await
    .expect("an answer");
    assert!(
        out.messages
            .iter()
            .any(|m| m.message == "Rendering timed out"),
        "{:?}",
        out.messages
    );
    assert_works(&host).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_storage_fault_is_not_remembered() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let Some(mut cfg) = config(None) else { return };
    cfg.time_limit = Duration::from_secs(3);
    let host = RenderHost::new(cfg);
    let calls = Arc::new(AtomicUsize::new(0));
    // The first request for the picture never ends, the second one fails, the third one works.
    let resources = || {
        let calls = calls.clone();
        let mut r = Resources::new();
        r.add_lazy(
            "/images/name/shot.png",
            "1",
            Arc::new(move || {
                let call = calls.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move {
                    match call {
                        0 => std::future::pending().await,
                        1 => Err("storage fault".to_string()),
                        _ => Ok(b"png".to_vec()),
                    }
                })
            }),
        );
        Arc::new(r)
    };
    let job = text_job("![Shot](/images/name/shot.png)");
    let slow = host.render_html(&job, resources()).await;
    assert_eq!(slow.status, "timeout", "{:?}", slow.messages);
    let fault = host.render_html(&job, resources()).await;
    assert!(
        fault
            .messages
            .iter()
            .any(|m| m.message == "Resource could not be loaded"),
        "{:?}",
        fault.messages
    );
    let works = host.render_html(&job, resources()).await;
    assert!(works.is_ok() && works.messages.is_empty(), "{works:?}");
}

/// A program in the place of Chromium.
fn fake_browser(name: &str, script: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("axiom-fake-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let browser = dir.join("browser");
    std::fs::write(&browser, format!("#!/bin/bash\n{script}\n")).unwrap();
    std::fs::set_permissions(&browser, std::fs::Permissions::from_mode(0o755)).unwrap();
    browser
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_browser_and_the_reader_learn_nothing_about_the_server() {
    let database = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = database.local_addr().unwrap().port();
    // It is started twice, the second time without the sandbox of Chromium, like in a container.
    let browser = fake_browser(
        "curious",
        &format!(
            "cd \"$(dirname \"$0\")\"
env > own.txt
tr '\\0' '\\n' > server.txt < /proc/$PPID/environ
(: < /dev/tcp/127.0.0.1/{port}) 2> /dev/null && echo reached > network.txt || echo refused > network.txt
echo 'a line of the log' >&2
exit 1"
        ),
    );
    let host = RenderHost::new(HostConfig {
        chromium_executable: browser.clone(),
        script_path: browser.clone(),
        sidecar_url: None,
        time_limit: Duration::from_secs(10),
        concurrency: 1,
    });
    let out = host.render_html(&job("<p>x</p>"), no_resources()).await;
    let read = |name: &str| std::fs::read_to_string(browser.with_file_name(name)).unwrap();
    // Cargo sets this variable for tests; it stands for DATABASE_URL and the keys.
    assert!(!read("own.txt").contains("CARGO_MANIFEST_DIR"));
    assert!(read("own.txt").contains("PATH="));
    let details = out.messages[0].details.clone().unwrap();
    assert!(details.contains("administrator"), "{details}");
    assert!(!details.contains("a line of the log"), "{details}");
    assert!(!details.contains("axiom-fake"), "{details}");
    let modules = std::fs::read_to_string("/sys/kernel/security/lsm").unwrap_or_default();
    if modules.contains("landlock") {
        assert_eq!(read("server.txt"), "");
        assert_eq!(read("network.txt"), "refused\n");
    } else {
        eprintln!("not checked: this kernel has no Landlock");
    }
    std::fs::remove_dir_all(browser.parent().unwrap()).unwrap();
}

/// In many containers Chromium starts only without its sandbox.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reports_are_made_without_the_sandbox_of_chromium() {
    let Some(mut cfg) = config(None) else { return };
    let real = cfg.chromium_executable.display();
    let script = format!("[[ \" $* \" == *' --no-sandbox '* ]] || exit 1\nexec {real} \"$@\"");
    cfg.chromium_executable = fake_browser("no-sandbox", &script);
    let dir = cfg.chromium_executable.parent().unwrap().to_path_buf();
    let host = RenderHost::new(cfg);
    assert_works(&host).await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_job_is_rendered_once() {
    let Some(cfg) = config(None) else { return };
    let host = RenderHost::new(cfg);
    let slow = slow_job("once", 3.0);
    let first = host.render_html(&slow, no_resources()).await;
    assert!(first.is_ok(), "{:?}", first.messages);
    let t = Instant::now();
    let again = host.render_html(&slow, no_resources()).await;
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    assert_eq!(again.html, first.html);
}

/// Keeps the page busy for some seconds.
fn slow_job(label: &str, seconds: f32) -> Job {
    let ms = (seconds * 1000.0) as u32;
    job(&format!(
        "<p>{label} {{{{ (() => {{ const end = Date.now() + {ms}; while (Date.now() < end) {{}} return 'done' }})() }}}}</p>"
    ))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn waiting_takes_no_time_from_the_render() {
    let Some(mut cfg) = config(None) else { return };
    // Enough for one of them on a slow machine, but not for both.
    cfg.time_limit = Duration::from_secs(11);
    cfg.concurrency = 1;
    let host = RenderHost::new(cfg);
    let (first, second) = (slow_job("first", 6.0), slow_job("second", 6.0));
    let (a, b) = tokio::join!(
        host.render_html(&first, no_resources()),
        host.render_html(&second, no_resources())
    );
    assert!(a.is_ok(), "{:?}", a.messages);
    assert!(b.is_ok(), "{:?}", b.messages);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_queue_says_that_the_server_is_busy() {
    let Some(mut cfg) = config(None) else { return };
    cfg.concurrency = 1;
    let host = Arc::new(RenderHost::new(cfg));
    let mut waiting = tokio::task::JoinSet::new();
    for i in 0..60 {
        let host = host.clone();
        waiting.spawn(async move {
            host.render_html(&slow_job(&i.to_string(), 3.0), no_resources())
                .await
        });
    }
    let first = tokio::time::timeout(Duration::from_secs(2), waiting.join_next())
        .await
        .expect("an answer at once")
        .unwrap()
        .unwrap();
    assert!(
        first
            .messages
            .iter()
            .any(|m| m.message == "The server is busy"),
        "{:?}",
        first.messages
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn html_stage_requests_and_errors() {
    let Some(cfg) = config(None) else { return };
    let host = RenderHost::new(cfg);
    let mut res = Resources::new();
    res.add_bytes(
        "/assets/name/logo.png",
        Bytes::from_static(b"not really a png"),
        "1",
    );
    let res = Arc::new(res);

    let t = Instant::now();
    let out = host
        .render_html(
            &job(r#"<h1>{{ report.title }}</h1><img src="/assets/name/logo.png"><img src="/images/name/missing.png"><link rel="stylesheet" href="/assets/name/nope.css"><img src="https://example.com/x.png"><teleport to="head"><meta name="axiom-filename" content="file-x"></teleport>"#),
            res.clone(),
        )
        .await;
    eprintln!("first render {:?}: {:?}", t.elapsed(), out.messages);
    assert_eq!(out.status, "ok", "{:?}", out.messages);
    assert!(out.html.contains("<h1>Hello</h1>"), "{}", out.html);
    assert!(out.html.contains("lang=\"de-DE\""));
    assert_eq!(
        out.meta.get("axiom-filename").map(String::as_str),
        Some("file-x")
    );
    assert!(out.requested.contains("/assets/name/logo.png"));
    assert!(out.requested.contains("/assets/global/base.css"));
    let msg = |m: &str| out.messages.iter().any(|x| x.message == m);
    assert!(msg("Image could not be loaded"), "{:?}", out.messages);
    assert!(msg("Resource not found"), "{:?}", out.messages);
    assert!(msg("External resource blocked"), "{:?}", out.messages);

    // Cached: same job, same resources.
    let again = host.render_html(&job(r#"<h1>{{ report.title }}</h1><img src="/assets/name/logo.png"><img src="/images/name/missing.png"><link rel="stylesheet" href="/assets/name/nope.css"><img src="https://example.com/x.png"><teleport to="head"><meta name="axiom-filename" content="file-x"></teleport>"#), res.clone()).await;
    assert_eq!(again.html, out.html);

    // Compile errors.
    let bad = host
        .render_html(
            &job("<div v-for=\"x in\">{{ report.title </div>"),
            res.clone(),
        )
        .await;
    assert_eq!(bad.status, "failed");
    assert!(
        bad.messages.iter().any(|m| m.is_error()),
        "{:?}",
        bad.messages
    );

    // Extraction after the render.
    let ex = host
        .render_extract(
            &job(r#"<div data-x="1"><markdown text="**a** `{{ 7*7 }}`" /></div>"#),
            res.clone(),
            "Array.from(document.querySelectorAll('[data-x]'), e => e.innerHTML)",
        )
        .await;
    let v = ex.extracted.expect("extracted");
    let inner = v[0].as_str().unwrap();
    assert!(
        inner.contains("<strong>a</strong>") && inner.contains("{{ 7*7 }}"),
        "{inner}"
    );

    // Parallel renders share the pool.
    let jobs: Vec<_> = (0..4)
        .map(|i| job(&format!("<p>{{{{ report.title }}}} {i}</p>")))
        .collect();
    let outs =
        futures_util::future::join_all(jobs.iter().map(|j| host.render_html(j, res.clone()))).await;
    for (i, o) in outs.iter().enumerate() {
        assert!(o.html.contains(&format!("Hello {i}")), "{:?}", o.messages);
    }

    // The browser's own favicon request is answered without a warning (requested here
    // explicitly, as Chromium does on its own after some page loads).
    let quiet = host
        .render_extract(
            &job("<p>{{ report.title }}</p>"),
            res.clone(),
            "(() => { const x = new XMLHttpRequest(); x.open('GET', '/favicon.ico', false); x.send(); return x.status; })()",
        )
        .await;
    assert_eq!(quiet.extracted, Some(json!(404)));
    assert!(quiet.messages.is_empty(), "{:?}", quiet.messages);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn endless_loop_is_killed() {
    let Some(mut cfg) = config(None) else { return };
    cfg.time_limit = Duration::from_secs(3);
    let host = RenderHost::new(cfg);
    let t = Instant::now();
    let out = host
        .render_html(
            &job("<p>{{ (() => { while (true) {} })() }}</p>"),
            no_resources(),
        )
        .await;
    assert!(t.elapsed() < Duration::from_secs(20), "{:?}", t.elapsed());
    assert!(
        out.messages
            .iter()
            .any(|m| m.message == "Rendering timed out"),
        "{:?}",
        out.messages
    );
    // The host recovers with a new browser.
    assert_works(&host).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chromium_fallback_prints() {
    let Some(cfg) = config(None) else { return };
    let host = RenderHost::new(cfg);
    let out = host
        .render_pdf(
            &job("<h1>{{ report.title }}</h1>"),
            no_resources(),
            &PdfOptions::default(),
        )
        .await;
    let pdf = out.pdf.expect("pdf");
    assert!(pdf.starts_with(b"%PDF-"));
    assert!(
        out.messages
            .iter()
            .any(|m| m.message.contains("no PDF service"))
    );
    let locked = host
        .render_pdf(
            &job("<h1>x</h1>"),
            no_resources(),
            &PdfOptions {
                password: Some("pw".into()),
                accessible: false,
            },
        )
        .await;
    assert!(locked.pdf.is_none() && locked.has_errors());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_pdf_service_is_no_riddle_and_no_secret() {
    let address = "http://127.0.0.1:9";
    let Some(cfg) = config(Some(address.into())) else {
        return;
    };
    let host = RenderHost::new(cfg);
    let out = host
        .render_pdf(&job("<p>x</p>"), no_resources(), &PdfOptions::default())
        .await;
    assert!(out.pdf.is_none());
    let details = out.messages[0].details.as_deref().unwrap_or_default();
    assert!(details.contains("could not be reached"), "{details}");
    assert!(details.contains("administrator"), "{details}");
    assert!(!details.contains("127.0.0.1"), "{details}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pdf_service_renders_and_encrypts() {
    let Ok(url) = std::env::var("PDF_SIDECAR_URL") else {
        eprintln!("skipped: PDF_SIDECAR_URL not set");
        return;
    };
    let Some(cfg) = config(Some(url)) else { return };
    let host = RenderHost::new(cfg);
    let out = host
        .render_pdf(
            &job("<h1>{{ report.title }}</h1><markdown text=\"Text with $x^2$ math.\" />"),
            no_resources(),
            &PdfOptions {
                password: Some("secret".into()),
                accessible: true,
            },
        )
        .await;
    assert!(!out.has_errors(), "{:?}", out.messages);
    let pdf = out.pdf.expect("pdf");
    assert!(pdf.starts_with(b"%PDF-"));
    assert!(
        pdf.windows(8).any(|w| w == b"/Encrypt"),
        "the PDF is encrypted"
    );
    assert!(out.timings.contains_key("total"));
}
