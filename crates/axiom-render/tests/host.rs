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
    let t = Instant::now();
    let again = host.render_html(&job(r#"<h1>{{ report.title }}</h1><img src="/assets/name/logo.png"><img src="/images/name/missing.png"><link rel="stylesheet" href="/assets/name/nope.css"><img src="https://example.com/x.png"><teleport to="head"><meta name="axiom-filename" content="file-x"></teleport>"#), res.clone()).await;
    assert!(t.elapsed() < Duration::from_millis(50));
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
            Arc::new(Resources::new()),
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
    let ok = host
        .render_html(&job("<p>after</p>"), Arc::new(Resources::new()))
        .await;
    assert!(ok.is_ok(), "{:?}", ok.messages);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chromium_fallback_prints() {
    let Some(cfg) = config(None) else { return };
    let host = RenderHost::new(cfg);
    let out = host
        .render_pdf(
            &job("<h1>{{ report.title }}</h1>"),
            Arc::new(Resources::new()),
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
            Arc::new(Resources::new()),
            &PdfOptions {
                password: Some("pw".into()),
                accessible: false,
            },
        )
        .await;
    assert!(locked.pdf.is_none() && locked.has_errors());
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
            Arc::new(Resources::new()),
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
