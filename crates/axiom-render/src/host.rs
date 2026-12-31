//! The render host (spec S05): runs the template runtime bundle (S01, protocol in
//! `web/rendering/PROTOCOL.md`) in headless Chromium and turns its HTML into a PDF through
//! the WeasyPrint service, or Chromium's own print-to-PDF without one.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Semaphore, SemaphorePermit, mpsc};
use tokio::time::timeout;

use crate::browser::Browser;
use crate::cache::HtmlCache;
use crate::cdp::{CdpError, Connection, Event};
use crate::message::{self, Message};
use crate::resources::{Resources, decode_path, hex};
use crate::sidecar;

/// Origin of the render page. Every request is answered by the host.
pub const ORIGIN: &str = "https://render.axiom.local";
const SHELL_HTML: &str = "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><script src=\"/__axiom/bundle.js\"></script></head><body></body></html>";
const BUNDLE_PATH: &str = "/__axiom/bundle.js";
/// Protocol version of the bundle this host speaks.
const PROTOCOL: i64 = 1;
/// The runtime's own limit when the overall limit is longer (S01 default).
const RUNTIME_LIMIT: Duration = Duration::from_secs(60);
/// Extra time the host waits beyond the runtime's limit before it gives up on the page.
const HOST_GRACE: Duration = Duration::from_secs(5);
/// Time for opening the empty render page.
const OPEN_LIMIT: Duration = Duration::from_secs(30);
/// How many reports wait for a free browser, and for how long. It is longer than one report can
/// keep a browser.
const MAX_WAITING: usize = 32;
const WAIT_LIMIT: Duration = Duration::from_secs(120);
/// A browser process is replaced after this many renders.
const MAX_USES: u32 = 100;
/// 1×1 transparent PNG answered for images during the HTML stage (the real bytes go to the
/// PDF service; Chromium need not decode large images).
const PLACEHOLDER_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60, 0x00, 0x02, 0x00,
    0x00, 0x05, 0x00, 0x01, 0x7a, 0x5e, 0xab, 0x3f, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44,
    0xae, 0x42, 0x60, 0x82,
];

/// Settings of the host (static settings, see <https://axiom.securitybuffor.com/docs/setup/configuration/>).
#[derive(Clone, Debug)]
pub struct HostConfig {
    /// `CHROMIUM_EXECUTABLE`.
    pub chromium_executable: PathBuf,
    /// `PDF_RENDER_SCRIPT_PATH`: the template runtime bundle.
    pub script_path: PathBuf,
    /// `PDF_SIDECAR_URL`: the WeasyPrint service; `None` prints with Chromium.
    pub sidecar_url: Option<String>,
    /// `PDF_RENDERING_TIME_LIMIT`: the whole render (HTML and PDF).
    pub time_limit: Duration,
    /// `PDF_RENDER_CONCURRENCY`: parallel renders (and pooled browser processes).
    pub concurrency: usize,
}

/// One render job: what the template runtime receives (PROTOCOL.md, section 2).
#[derive(Clone, Debug)]
pub struct Job {
    pub template: String,
    pub styles: Option<String>,
    pub data: Value,
    pub language: Option<String>,
}

/// Options of the PDF stage.
#[derive(Clone, Debug, Default)]
pub struct PdfOptions {
    /// Encrypt the PDF (AES-256) with this password.
    pub password: Option<String>,
    /// Tagged PDF/UA output (`GENERATE_ACCESSIBLE_PDFS`).
    pub accessible: bool,
}

/// Result of the HTML stage.
#[derive(Clone, Debug, Default)]
pub struct HtmlResult {
    /// `ok`, `failed` or `timeout` (as the runtime reports it; host failures are `failed`).
    pub status: String,
    pub html: String,
    pub messages: Vec<Message>,
    /// `<meta name content>` of the final document.
    pub meta: BTreeMap<String, String>,
    /// Seconds.
    pub timings: BTreeMap<String, f64>,
    /// Resource paths the page loaded.
    pub requested: BTreeSet<String>,
    /// Value of the extraction expression, if one was given.
    pub extracted: Option<Value>,
    /// Chromium's PDF (fallback without the PDF service).
    pub pdf: Option<Vec<u8>>,
    /// A picture or file is missing because the storage did not deliver it.
    pub storage_failed: bool,
}

impl HtmlResult {
    fn failure(message: Message) -> Self {
        HtmlResult {
            status: "failed".into(),
            messages: vec![message],
            ..Default::default()
        }
    }

    pub fn is_ok(&self) -> bool {
        self.status == "ok"
    }

    /// The next render of the same report would say the same: it is done, or the template has a
    /// mistake. A render that ran out of time or missed a file may go better the next time.
    pub(crate) fn is_final(&self) -> bool {
        !self.storage_failed && (self.is_ok() || self.status == "failed" && !self.html.is_empty())
    }

    /// Rough size in memory.
    pub(crate) fn bytes(&self) -> usize {
        let messages = self.messages.iter();
        self.html.len()
            + messages
                .map(|m| m.message.len() + m.details.as_ref().map_or(0, String::len))
                .sum::<usize>()
    }
}

/// Result of a full render.
#[derive(Clone, Debug, Default)]
pub struct PdfResult {
    pub pdf: Option<Vec<u8>>,
    pub messages: Vec<Message>,
    /// Seconds, with `total`.
    pub timings: BTreeMap<String, f64>,
    /// Download name from `<meta name="axiom-filename">` (or `<prefix>-filename`), without
    /// the `.pdf` extension handling (see [`pdf_file_name`]).
    pub filename: Option<String>,
    pub meta: BTreeMap<String, String>,
}

impl PdfResult {
    /// The JSON answer of preview endpoints: `{pdf (base64|null), messages, timings}`.
    pub fn preview_json(&self) -> Value {
        json!({
            "pdf": self.pdf.as_ref().map(|p| base64::engine::general_purpose::STANDARD.encode(p)),
            "messages": self.messages,
            "timings": self.timings,
        })
    }

    pub fn has_errors(&self) -> bool {
        message::has_errors(&self.messages)
    }
}

/// What a page run does besides rendering.
#[derive(Clone, Debug, Default)]
struct PageMode {
    /// Answer image requests with their real bytes (Chromium prints the PDF itself).
    real_images: bool,
    /// JavaScript expression evaluated after the render (by value).
    extract: Option<String>,
    /// Print to PDF afterwards (tagged when true).
    print: Option<bool>,
}

struct BundleCache {
    modified: Option<SystemTime>,
    base64: Arc<String>,
}

/// The render host: a small pool of browser processes and the PDF service client.
pub struct RenderHost {
    config: HostConfig,
    slots: Semaphore,
    /// Places in the queue for a slot.
    waiting: Semaphore,
    idle: Mutex<Vec<Browser>>,
    no_sandbox: AtomicBool,
    cache: HtmlCache,
    bundle: Mutex<Option<BundleCache>>,
    http: reqwest::Client,
}

impl RenderHost {
    pub fn new(config: HostConfig) -> Self {
        let concurrency = config.concurrency.max(1);
        crate::browser::remove_stale_profiles();
        // Containers often run Chromium as root, where its sandbox cannot start.
        // SAFETY: geteuid has no preconditions.
        let root = unsafe { libc::geteuid() } == 0;
        RenderHost {
            slots: Semaphore::new(concurrency),
            waiting: Semaphore::new(MAX_WAITING),
            idle: Mutex::new(Vec::new()),
            no_sandbox: AtomicBool::new(root),
            cache: HtmlCache::default(),
            bundle: Mutex::new(None),
            http: reqwest::Client::builder()
                .no_proxy()
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            config,
        }
    }

    /// Why rendering cannot work here (bundle or Chromium missing), if so.
    pub fn unavailable_reason(&self) -> Option<String> {
        if !self.config.script_path.is_file() {
            return Some(format!(
                "The report render bundle was not found at {} (setting PDF_RENDER_SCRIPT_PATH; build it with `npm run build -w rendering` in web/).",
                self.config.script_path.display()
            ));
        }
        if !self.config.chromium_executable.is_file() {
            return Some(format!(
                "Chromium was not found at {} (setting CHROMIUM_EXECUTABLE).",
                self.config.chromium_executable.display()
            ));
        }
        None
    }

    fn bundle_base64(&self) -> Result<Arc<String>, String> {
        let path = &self.config.script_path;
        let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        let mut guard = self.bundle.lock().expect("bundle lock");
        if let Some(b) = guard.as_ref()
            && b.modified == modified
            && modified.is_some()
        {
            return Ok(b.base64.clone());
        }
        let bytes = std::fs::read(path).map_err(|e| {
            format!(
                "The report render bundle could not be read from {} (PDF_RENDER_SCRIPT_PATH): {e}",
                path.display()
            )
        })?;
        let b64 = Arc::new(base64::engine::general_purpose::STANDARD.encode(bytes));
        *guard = Some(BundleCache {
            modified,
            base64: b64.clone(),
        });
        Ok(b64)
    }

    fn job_json(&self, job: &Job) -> String {
        serde_json::to_string(&json!({
            "template": job.template,
            "styles": job.styles,
            "data": job.data,
            "language": job.language,
            "timeoutMs": self.runtime_limit().as_millis() as u64,
        }))
        .expect("serialisable job")
    }

    /// HTML stage only (images answered with placeholders). Results are cached briefly by
    /// job and resources, and identical concurrent calls share one render.
    pub async fn render_html(&self, job: &Job, resources: Arc<Resources>) -> Arc<HtmlResult> {
        let job_json = self.job_json(job);
        let key = {
            let mut h = Sha256::new();
            h.update(job_json.as_bytes());
            h.update([0]);
            h.update(resources.fingerprint().as_bytes());
            hex(&h.finalize())
        };
        let cell = self.cache.cell(&key);
        let result = cell
            .get_or_init(|| async {
                Arc::new(self.run(&job_json, resources, PageMode::default()).await)
            })
            .await
            .clone();
        self.cache.settle(&key, &cell);
        result
    }

    /// Renders and evaluates `expression` in the finished page (by value), for example to
    /// collect parts of the document.
    pub async fn render_extract(
        &self,
        job: &Job,
        resources: Arc<Resources>,
        expression: &str,
    ) -> HtmlResult {
        self.run(
            &self.job_json(job),
            resources,
            PageMode {
                extract: Some(expression.to_string()),
                ..Default::default()
            },
        )
        .await
    }

    /// The full pipeline: HTML, then PDF (PDF service, or Chromium without one).
    pub async fn render_pdf(
        &self,
        job: &Job,
        resources: Arc<Resources>,
        options: &PdfOptions,
    ) -> PdfResult {
        let started = Instant::now();
        let mut out = PdfResult::default();
        let html = match &self.config.sidecar_url {
            Some(_) => self.render_html(job, resources.clone()).await,
            None => {
                if options.password.is_some() {
                    out.messages.push(Message::error(
                        "Password protection needs the PDF service",
                        Some(
                            "PDF_SIDECAR_URL is not set, so the PDF cannot be encrypted."
                                .to_string(),
                        ),
                    ));
                    return out;
                }
                Arc::new(
                    self.run(
                        &self.job_json(job),
                        resources.clone(),
                        PageMode {
                            real_images: true,
                            print: Some(options.accessible),
                            ..Default::default()
                        },
                    )
                    .await,
                )
            }
        };
        out.messages.extend(html.messages.iter().cloned());
        out.timings.extend(html.timings.clone());
        out.meta = html.meta.clone();
        out.filename = filename_from_meta(&html.meta);
        if !html.is_ok() {
            out.timings
                .insert("total".into(), started.elapsed().as_secs_f64());
            out.messages = message::tidy(std::mem::take(&mut out.messages));
            return out;
        }
        match &self.config.sidecar_url {
            Some(url) => {
                let t = Instant::now();
                let (res, failures) = resources
                    .for_pdf_service(&html.html, html.requested.iter().cloned())
                    .await;
                for f in failures {
                    out.messages
                        .push(Message::warning("Resource could not be loaded", Some(f)));
                }
                out.timings
                    .insert("resources".into(), t.elapsed().as_secs_f64());
                // The same report gets the same time, no matter how long it waited for a browser
                // or whether its HTML was there already.
                let html_time = html.timings.get("chromium").copied().unwrap_or_default();
                let remaining = self
                    .config
                    .time_limit
                    .saturating_sub(Duration::from_secs_f64(html_time));
                let request = sidecar::Request {
                    html: &html.html,
                    resources: res,
                    html_meta: &html.meta,
                    accessible_pdf: options.accessible,
                    password: options.password.as_deref(),
                };
                let t = Instant::now();
                match sidecar::render(&self.http, url, &request, remaining).await {
                    Ok(r) => {
                        if r.pdf.is_none() && !message::has_errors(&r.messages) {
                            out.messages.push(Message::error(
                                "PDF rendering failed",
                                Some("The PDF service returned no document.".to_string()),
                            ));
                        }
                        out.messages.extend(r.messages);
                        for (k, v) in r.timings {
                            out.timings.insert(k, v);
                        }
                        out.pdf = r.pdf;
                    }
                    Err(e) => out
                        .messages
                        .push(Message::error("PDF rendering failed", Some(e))),
                }
                out.timings.insert("pdf".into(), t.elapsed().as_secs_f64());
            }
            None => {
                out.messages.push(Message::warning(
                    "PDF printed by Chromium (no PDF service)",
                    Some("PDF_SIDECAR_URL is not set: paged-media features such as running headers and footers, page counters, footnotes and cross-reference numbers are missing or differ.".to_string()),
                ));
                out.pdf = html.pdf.clone();
            }
        }
        out.timings
            .insert("total".into(), started.elapsed().as_secs_f64());
        out.messages = message::tidy(std::mem::take(&mut out.messages));
        out
    }

    fn runtime_limit(&self) -> Duration {
        self.config.time_limit.min(RUNTIME_LIMIT)
    }

    /// Waits for a free browser, unless too many reports wait already.
    async fn slot(&self) -> Option<SemaphorePermit<'_>> {
        let _place = self.waiting.try_acquire().ok()?;
        timeout(WAIT_LIMIT, self.slots.acquire()).await.ok()?.ok()
    }

    /// Runs one page in a pooled browser.
    async fn run(&self, job_json: &str, resources: Arc<Resources>, mode: PageMode) -> HtmlResult {
        let started = Instant::now();
        if let Some(reason) = self.unavailable_reason() {
            return HtmlResult::failure(Message::for_administrators(
                "Report rendering failed",
                "Reports cannot be made on this server.",
                &reason,
            ));
        }
        let bundle = match self.bundle_base64() {
            Ok(b) => b,
            Err(e) => {
                return HtmlResult::failure(Message::for_administrators(
                    "Report rendering failed",
                    "Reports cannot be made on this server.",
                    &e,
                ));
            }
        };
        let Some(_permit) = self.slot().await else {
            return HtmlResult::failure(Message::error(
                message::BUSY,
                Some("It is making other reports. Try again in a moment.".to_string()),
            ));
        };
        let waited = started.elapsed();
        let mut browser = match self.take_browser().await {
            Ok(b) => b,
            Err(e) => {
                return HtmlResult::failure(Message::for_administrators(
                    "Report rendering failed",
                    "The program that lays out reports does not start.",
                    &e,
                ));
            }
        };
        browser.uses += 1;
        let ctx = PageContext {
            resources,
            bundle,
            mode,
        };
        let outcome = run_page(&browser, job_json, ctx, self.runtime_limit() + HOST_GRACE).await;
        let (mut result, healthy) = match outcome {
            Ok(r) => r,
            Err(PageError { message, healthy }) => (HtmlResult::failure(*message), healthy),
        };
        result.timings.insert("queue".into(), waited.as_secs_f64());
        result.timings.insert(
            "chromium".into(),
            (started.elapsed() - waited).as_secs_f64(),
        );
        if healthy && browser.is_alive() && browser.uses < MAX_USES {
            self.idle.lock().expect("idle lock").push(browser);
        } else {
            browser.kill();
        }
        result
    }

    async fn take_browser(&self) -> Result<Browser, String> {
        loop {
            let candidate = self.idle.lock().expect("idle lock").pop();
            match candidate {
                Some(mut b) => {
                    if b.is_alive() {
                        return Ok(b);
                    }
                    b.kill();
                }
                None => break,
            }
        }
        let exe = &self.config.chromium_executable;
        let no_sandbox = self.no_sandbox.load(Ordering::SeqCst);
        match Browser::launch(exe, no_sandbox).await {
            Ok(b) => Ok(b),
            Err(first) if !no_sandbox => {
                // Without user namespaces (many containers) the sandbox cannot start.
                match Browser::launch(exe, true).await {
                    Ok(b) => {
                        tracing::warn!(
                            "Chromium could not start with its sandbox, running it with --no-sandbox ({})",
                            first.0.lines().next().unwrap_or_default()
                        );
                        self.no_sandbox.store(true, Ordering::SeqCst);
                        Ok(b)
                    }
                    Err(e) => Err(e.0),
                }
            }
            Err(e) => Err(e.0),
        }
    }
}

/// The download name from the document's meta tags: `axiom-filename`, else the first
/// `<prefix>-filename` by name.
pub fn filename_from_meta(meta: &BTreeMap<String, String>) -> Option<String> {
    meta.get("axiom-filename")
        .or_else(|| {
            meta.iter()
                .find(|(k, v)| k.ends_with("-filename") && !v.trim().is_empty())
                .map(|(_, v)| v)
        })
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// A safe download file name ending in `.pdf`: the meta name, else `fallback`.
pub fn pdf_file_name(meta_name: Option<&str>, fallback: &str) -> String {
    let base = meta_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback);
    let mut name: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .trim_matches('.')
        .to_string();
    if name.is_empty() {
        name = "report".into();
    }
    if name.chars().count() > 200 {
        name = name.chars().take(200).collect();
    }
    if !name.to_lowercase().ends_with(".pdf") {
        name.push_str(".pdf");
    }
    name
}

struct PageContext {
    resources: Arc<Resources>,
    bundle: Arc<String>,
    mode: PageMode,
}

struct PageError {
    message: Box<Message>,
    /// The browser can be reused.
    healthy: bool,
}

fn failed(message: &str, details: impl std::fmt::Display, healthy: bool) -> PageError {
    PageError {
        message: Box::new(Message::error(message, Some(details.to_string()))),
        healthy,
    }
}

/// Requests seen by the page.
#[derive(Default)]
struct RequestLog {
    loaded: BTreeSet<String>,
    warnings: Vec<Message>,
    storage_failed: bool,
}

impl RequestLog {
    fn warn(&mut self, message: &str, details: &str) {
        // A page can ask for anything as often as it likes.
        if self.warnings.len() <= message::MAX_MESSAGES {
            self.warnings
                .push(Message::warning(message, message::shorten(details)));
        }
    }
}

fn broken(e: CdpError) -> PageError {
    failed("Report rendering failed", e, false)
}

/// Ends what takes too long. The page may be stuck then, so its browser is not used again.
async fn within<T>(
    limit: Duration,
    what: &str,
    work: impl Future<Output = Result<T, PageError>>,
) -> Result<T, PageError> {
    timeout(limit, work).await.unwrap_or_else(|_| {
        let details = format!("{what} within {} seconds.", limit.as_secs());
        Err(failed("Rendering timed out", details, false))
    })
}

struct Page {
    context: String,
    target: String,
    session: String,
}

/// Opens an empty page in a browser context of its own.
async fn open_page(conn: &Connection) -> Result<Page, CdpError> {
    let id = |v: Value, key: &str| v[key].as_str().unwrap_or_default().to_string();
    let context = conn
        .call(
            None,
            "Target.createBrowserContext",
            json!({"disposeOnDetach": true}),
        )
        .await?;
    let context = id(context, "browserContextId");
    let target = conn
        .call(
            None,
            "Target.createTarget",
            json!({"url": "about:blank", "browserContextId": context}),
        )
        .await?;
    let target = id(target, "targetId");
    let session = conn
        .call(
            None,
            "Target.attachToTarget",
            json!({"targetId": target, "flatten": true}),
        )
        .await?;
    Ok(Page {
        context,
        target,
        session: id(session, "sessionId"),
    })
}

/// Renders one job in a fresh browser context of `browser`.
async fn run_page(
    browser: &Browser,
    job_json: &str,
    ctx: PageContext,
    host_limit: Duration,
) -> Result<(HtmlResult, bool), PageError> {
    let conn = browser.conn.clone();
    let page = within(OPEN_LIMIT, "The browser did not open a page", async {
        open_page(&conn).await.map_err(broken)
    })
    .await?;
    let mode = ctx.mode.clone();
    let events = conn.subscribe(&page.session);
    let log = Arc::new(Mutex::new(RequestLog::default()));
    let (signal_tx, signal_rx) = mpsc::unbounded_channel::<Signal>();
    let pump = tokio::spawn(pump_events(
        conn.clone(),
        page.session.clone(),
        events,
        Arc::new(ctx),
        log.clone(),
        signal_tx,
    ));

    let result = drive_page(&conn, &page.session, job_json, &mode, host_limit, signal_rx).await;

    pump.abort();
    conn.unsubscribe(&page.session);
    // Closing may hang on a stuck renderer; the caller kills the browser then.
    let closed = timeout(Duration::from_secs(5), async {
        conn.call(None, "Target.closeTarget", json!({"targetId": page.target}))
            .await
            .ok();
        conn.call(
            None,
            "Target.disposeBrowserContext",
            json!({"browserContextId": page.context}),
        )
        .await
        .is_ok()
    })
    .await
    .unwrap_or(false);

    let mut out = result?;
    if !closed {
        tracing::debug!("render page did not close cleanly; the browser is replaced");
    }
    let log = std::mem::take(&mut *log.lock().expect("log lock"));
    out.requested = log.loaded;
    out.storage_failed = log.storage_failed;
    out.messages.extend(log.warnings);
    out.messages = message::tidy(std::mem::take(&mut out.messages));
    // A page that did not close cleanly still delivered its result; recycle the browser.
    Ok((out, closed))
}

/// Navigation, render, extraction and printing in an attached page.
async fn drive_page(
    conn: &Connection,
    session: &str,
    job_json: &str,
    mode: &PageMode,
    host_limit: Duration,
    mut signals: mpsc::UnboundedReceiver<Signal>,
) -> Result<HtmlResult, PageError> {
    within(
        OPEN_LIMIT,
        "The render page did not load",
        load_shell(conn, session, &mut signals),
    )
    .await?;
    let render = within(
        host_limit,
        "An expression or a script in the report may never end: the page did not finish",
        render_in_page(conn, session, job_json, mode.extract.as_deref()),
    );
    let mut out = tokio::select! {
        r = render => r?,
        why = wait_crash(&mut signals) => {
            return Err(failed("Report rendering failed", why, false));
        }
    };
    if let Some(tagged) = mode.print
        && out.is_ok()
    {
        let t = Instant::now();
        let print = async { print_page(conn, session, tagged).await.map_err(broken) };
        match within(host_limit, "The page was not printed", print).await {
            Ok(pdf) => out.pdf = Some(pdf),
            Err(e) if e.healthy => out.messages.push(*e.message),
            Err(e) => return Err(e),
        }
        out.timings
            .insert("print".into(), t.elapsed().as_secs_f64());
    }
    Ok(out)
}

/// Loads the empty document with the render bundle.
async fn load_shell(
    conn: &Connection,
    session: &str,
    signals: &mut mpsc::UnboundedReceiver<Signal>,
) -> Result<(), PageError> {
    let s = Some(session);
    for (method, params) in [
        ("Inspector.enable", json!({})),
        ("Page.enable", json!({})),
        (
            "Fetch.enable",
            json!({"patterns": [{"urlPattern": "*", "requestStage": "Request"}]}),
        ),
        (
            "Emulation.setDeviceMetricsOverride",
            json!({"width": 794, "height": 1123, "deviceScaleFactor": 1, "mobile": false}),
        ),
    ] {
        conn.call(s, method, params).await.map_err(broken)?;
    }
    let nav = conn
        .call(s, "Page.navigate", json!({"url": format!("{ORIGIN}/")}))
        .await
        .map_err(broken)?;
    if let Some(e) = nav.get("errorText").and_then(Value::as_str) {
        return Err(failed(
            "Report rendering failed",
            format!("navigation failed: {e}"),
            true,
        ));
    }
    match signals.recv().await {
        Some(Signal::Loaded) => {}
        Some(Signal::Crashed(why)) => {
            return Err(failed("Report rendering failed", why, false));
        }
        None => {
            return Err(failed(
                "Report rendering failed",
                "the page went away",
                false,
            ));
        }
    }
    let probe = conn
        .call(
            s,
            "Runtime.evaluate",
            json!({"expression": "window.AxiomRender ? window.AxiomRender.protocol : null", "returnByValue": true}),
        )
        .await
        .map_err(broken)?;
    match probe.pointer("/result/value").and_then(Value::as_i64) {
        Some(PROTOCOL) => Ok(()),
        Some(v) => Err(failed(
            "Render bundle could not be loaded",
            format!(
                "the bundle speaks protocol {v}, this server expects {PROTOCOL}; rebuild web/rendering"
            ),
            true,
        )),
        None => Err(failed(
            "Render bundle could not be loaded",
            "window.AxiomRender is missing (wrong PDF_RENDER_SCRIPT_PATH or a script error in the bundle)",
            true,
        )),
    }
}

/// Evaluates an expression in the page and returns its value.
async fn evaluate(conn: &Connection, session: &str, expression: &str) -> Result<Value, PageError> {
    let mut answer = conn
        .call(
            Some(session),
            "Runtime.evaluate",
            json!({"expression": expression, "awaitPromise": true, "returnByValue": true}),
        )
        .await
        .map_err(broken)?;
    if let Some(ex) = answer.get("exceptionDetails") {
        return Err(failed("Report rendering failed", exception_text(ex), true));
    }
    Ok(answer
        .pointer_mut("/result/value")
        .map(Value::take)
        .unwrap_or_default())
}

async fn render_in_page(
    conn: &Connection,
    session: &str,
    job_json: &str,
    extract: Option<&str>,
) -> Result<HtmlResult, PageError> {
    let expression = format!("window.AxiomRender.render({job_json})");
    let mut out = parse_result(evaluate(conn, session, &expression).await?);
    if let Some(expression) = extract
        && out.status != "failed"
    {
        out.extracted = Some(evaluate(conn, session, expression).await?);
    }
    Ok(out)
}

async fn print_page(conn: &Connection, session: &str, tagged: bool) -> Result<Vec<u8>, CdpError> {
    let printed = conn
        .call(
            Some(session),
            "Page.printToPDF",
            json!({
                "printBackground": true,
                "preferCSSPageSize": true,
                "generateTaggedPDF": tagged,
                "generateDocumentOutline": true,
                "marginTop": 0, "marginBottom": 0, "marginLeft": 0, "marginRight": 0,
            }),
        )
        .await?;
    let data = printed["data"].as_str().unwrap_or_default();
    base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|e| CdpError::Protocol {
            method: "Page.printToPDF".into(),
            message: e.to_string(),
        })
}

fn exception_text(ex: &Value) -> String {
    ex.pointer("/exception/description")
        .and_then(Value::as_str)
        .or_else(|| ex.get("text").and_then(Value::as_str))
        .unwrap_or("unknown error")
        .to_string()
}

/// Reads the runtime's result object (PROTOCOL.md, section 3).
fn parse_result(mut v: Value) -> HtmlResult {
    // The HTML can be large, so it is moved and not copied.
    let mut text = |key: &str| match v.get_mut(key).map(Value::take) {
        Some(Value::String(s)) => Some(s),
        _ => None,
    };
    let mut out = HtmlResult {
        status: text("status").unwrap_or_else(|| "failed".into()),
        html: text("html").unwrap_or_default(),
        ..Default::default()
    };
    if let Some(list) = v.get("messages").and_then(Value::as_array) {
        out.messages = list.iter().map(Message::from_value).collect();
    }
    if !v.is_object() {
        out.messages.push(Message::error(
            "Report rendering failed",
            Some("the template runtime returned no result".to_string()),
        ));
    }
    if let Some(Value::Object(meta)) = v.get("meta") {
        for (k, val) in meta {
            if let Some(s) = val.as_str() {
                out.meta.insert(k.clone(), s.to_string());
            }
        }
    }
    if let Some(Value::Object(t)) = v.get("timings") {
        for (k, val) in t {
            if let Some(ms) = val.as_f64() {
                out.timings.insert(format!("runtime_{k}"), ms / 1000.0);
            }
        }
    }
    out
}

enum Signal {
    Loaded,
    Crashed(String),
}

async fn wait_crash(signals: &mut mpsc::UnboundedReceiver<Signal>) -> String {
    while let Some(sig) = signals.recv().await {
        if let Signal::Crashed(why) = sig {
            return why;
        }
    }
    // The connection closed; the pending evaluate fails on its own.
    std::future::pending::<String>().await
}

/// Answers the page's requests and forwards load and crash events.
async fn pump_events(
    conn: Arc<Connection>,
    session: String,
    mut events: mpsc::UnboundedReceiver<Event>,
    ctx: Arc<PageContext>,
    log: Arc<Mutex<RequestLog>>,
    signals: mpsc::UnboundedSender<Signal>,
) {
    while let Some(ev) = events.recv().await {
        match ev.method.as_str() {
            "Fetch.requestPaused" => {
                let (conn, session, ctx, log) =
                    (conn.clone(), session.clone(), ctx.clone(), log.clone());
                tokio::spawn(async move {
                    answer_request(&conn, &session, &ctx, &log, &ev.params).await;
                });
            }
            // The page stands still until somebody answers.
            "Page.javascriptDialogOpening" => {
                let text = ev.params["message"].as_str().unwrap_or_default();
                log.lock().expect("log lock").warn(
                    "A script in the report opened a dialog",
                    &format!("Its text is \"{text}\". To show HTML or a script as text, put it in backticks."),
                );
                conn.notify(
                    Some(&session),
                    "Page.handleJavaScriptDialog",
                    json!({"accept": false}),
                );
            }
            "Page.loadEventFired" => {
                let _ = signals.send(Signal::Loaded);
            }
            "Inspector.targetCrashed" => {
                let _ = signals.send(Signal::Crashed("the render page crashed".into()));
            }
            "Target.detachedFromTarget" => {
                let _ = signals.send(Signal::Crashed("the render page was closed".into()));
            }
            _ => {}
        }
    }
}

async fn answer_request(
    conn: &Connection,
    session: &str,
    ctx: &PageContext,
    log: &Mutex<RequestLog>,
    params: &Value,
) {
    let s = Some(session);
    let id = params
        .get("requestId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let url = params
        .pointer("/request/url")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let is_image = params.get("resourceType").and_then(Value::as_str) == Some("Image");
    let fulfill = |status: u16, content_type: &str, body: &str| {
        conn.notify(
            s,
            "Fetch.fulfillRequest",
            json!({
                "requestId": id,
                "responseCode": status,
                "responseHeaders": [
                    {"name": "Content-Type", "value": content_type},
                    {"name": "Cache-Control", "value": "no-store"},
                ],
                "body": body,
            }),
        );
    };
    let Some(rest) = url
        .strip_prefix(ORIGIN)
        .filter(|r| r.is_empty() || r.starts_with('/'))
    else {
        conn.notify(
            s,
            "Fetch.failRequest",
            json!({"requestId": id, "errorReason": "BlockedByClient"}),
        );
        if !url.starts_with("data:") && !url.starts_with("blob:") {
            // Same wording as the PDF service, so the two reports of one URL merge.
            log.lock().expect("log lock").warn(
                "External resource blocked",
                &format!(
                    "\"{url}\" was not loaded because reports are rendered without network access. Upload the file to AXIOM as a design asset or project image and reference it by its path."
                ),
            );
        }
        return;
    };
    let raw_path = rest.split(['?', '#']).next().unwrap_or("");
    let path = decode_path(if raw_path.is_empty() { "/" } else { raw_path });
    let b64 = |data: &[u8]| base64::engine::general_purpose::STANDARD.encode(data);
    match path.as_str() {
        "/" => fulfill(200, "text/html; charset=utf-8", &b64(SHELL_HTML.as_bytes())),
        BUNDLE_PATH => fulfill(200, "text/javascript; charset=utf-8", &ctx.bundle),
        _ => match ctx.resources.get(&path).await {
            Some(Ok(data)) => {
                let ct = ctx
                    .resources
                    .content_type(&path)
                    .unwrap_or("application/octet-stream")
                    .to_string();
                log.lock().expect("log lock").loaded.insert(path.clone());
                if is_image && !ctx.mode.real_images && ct.starts_with("image/") {
                    fulfill(200, "image/png", &b64(PLACEHOLDER_PNG));
                } else {
                    fulfill(200, &ct, &b64(&data));
                }
            }
            Some(Err(e)) => {
                fulfill(404, "text/plain", &b64(b"not found"));
                let mut log = log.lock().expect("log lock");
                log.storage_failed = true;
                log.warn("Resource could not be loaded", &format!("{path}: {e}"));
            }
            None => {
                fulfill(404, "text/plain", &b64(b"not found"));
                // Failed <img> loads are reported by the runtime itself; the browser asks for
                // a favicon on its own, which no report needs.
                if !is_image && path != "/favicon.ico" {
                    log.lock().expect("log lock").warn(
                        "Resource not found",
                        &format!(
                            "No resource exists at \"{path}\". Check the path, or upload the file as a design asset or project image."
                        ),
                    );
                }
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names() {
        let mut meta = BTreeMap::new();
        assert_eq!(filename_from_meta(&meta), None);
        meta.insert("other-filename".to_string(), "Other".to_string());
        assert_eq!(filename_from_meta(&meta).as_deref(), Some("Other"));
        meta.insert("axiom-filename".to_string(), "custom-name".to_string());
        assert_eq!(filename_from_meta(&meta).as_deref(), Some("custom-name"));
        assert_eq!(pdf_file_name(Some("custom-name"), "x"), "custom-name.pdf");
        assert_eq!(pdf_file_name(Some("a/b: c.PDF"), "x"), "a_b_ c.PDF");
        assert_eq!(pdf_file_name(None, "Project X"), "Project X.pdf");
        assert_eq!(pdf_file_name(Some("  "), ""), "report.pdf");
    }

    #[test]
    fn result_parsing() {
        let r = parse_result(json!({
            "status": "ok",
            "html": "<!DOCTYPE html>\n<html></html>",
            "messages": [{"level": "warning", "message": "w", "details": null, "location": null}],
            "meta": {"axiom-filename": "x"},
            "timings": {"total": 1500},
        }));
        assert!(r.is_ok());
        assert_eq!(r.messages.len(), 1);
        assert_eq!(r.meta["axiom-filename"], "x");
        assert_eq!(r.timings["runtime_total"], 1.5);
        let bad = parse_result(Value::Null);
        assert_eq!(bad.status, "failed");
        assert!(message::has_errors(&bad.messages));
    }
}
