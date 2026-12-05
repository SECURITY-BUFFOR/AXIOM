//! One headless Chromium process driven over a DevTools pipe.
//!
//! The process runs in its own process group so a hung browser can be killed with all its
//! helper processes. It also exits by itself when the pipe closes (our process ended).
//! Network access is cut twice: the page's requests are intercepted (see `host.rs`) and the
//! process gets an unusable proxy and host resolver, which also covers WebSockets and WebRTC.

use std::collections::VecDeque;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::unix::pipe;
use tokio::process::{Child, Command};

use crate::cdp::Connection;

/// Last lines Chromium wrote to stderr (for launch errors).
type StderrTail = Arc<Mutex<VecDeque<String>>>;

pub struct Browser {
    child: Child,
    pgid: Option<i32>,
    pub conn: Arc<Connection>,
    user_data_dir: PathBuf,
    /// Renders done with this process.
    pub uses: u32,
}

/// Why a launch failed.
#[derive(Debug)]
pub struct LaunchError(pub String);

fn chromium_args(user_data_dir: &Path, no_sandbox: bool) -> Vec<String> {
    let mut args: Vec<String> = [
        "--headless",
        "--remote-debugging-pipe",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-gpu",
        "--disable-dev-shm-usage",
        "--disable-extensions",
        "--disable-component-extensions-with-background-pages",
        "--disable-background-networking",
        "--disable-background-timer-throttling",
        "--disable-backgrounding-occluded-windows",
        "--disable-renderer-backgrounding",
        "--disable-breakpad",
        "--disable-crash-reporter",
        "--disable-sync",
        "--disable-default-apps",
        "--disable-domain-reliability",
        "--disable-client-side-phishing-detection",
        "--disable-component-update",
        "--disable-features=Translate,MediaRouter,OptimizationHints,InterestFeedContentSuggestions,AutofillServerCommunication,CertificateTransparencyComponentUpdater",
        "--metrics-recording-only",
        "--no-pings",
        "--mute-audio",
        "--hide-scrollbars",
        "--force-color-profile=srgb",
        "--font-render-hinting=none",
        "--force-device-scale-factor=1",
        "--window-size=794,1123",
        // No network: an unusable proxy and no name resolution (the page's own requests are
        // intercepted before they get here; this covers WebSockets and WebRTC too).
        "--proxy-server=http://127.0.0.1:9",
        "--proxy-bypass-list=<-loopback>",
        "--host-resolver-rules=MAP * ~NOTFOUND",
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
        "--webrtc-ip-handling-policy=disable_non_proxied_udp",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    args.push(format!("--user-data-dir={}", user_data_dir.display()));
    if no_sandbox {
        args.push("--no-sandbox".into());
    }
    args.push("about:blank".into());
    args
}

/// Removes profile directories left behind by processes that ended abruptly (older than a
/// day, so running instances are not affected).
pub fn remove_stale_profiles() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name();
        if !name.to_string_lossy().starts_with("axiom-chromium-") {
            continue;
        }
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > Duration::from_secs(24 * 3600));
        if old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

fn temp_profile_dir() -> std::io::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("axiom-chromium-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

impl Browser {
    /// Starts Chromium and waits until it answers on the pipe.
    pub async fn launch(executable: &Path, no_sandbox: bool) -> Result<Browser, LaunchError> {
        let err = |what: &str, e: &dyn std::fmt::Display| LaunchError(format!("{what}: {e}"));
        let user_data_dir = temp_profile_dir().map_err(|e| err("profile directory", &e))?;
        // Pipe 1: we write, the browser reads on fd 3. Pipe 2: the browser writes on fd 4.
        let (to_browser_r, to_browser_w) = std::io::pipe().map_err(|e| err("pipe", &e))?;
        let (from_browser_r, from_browser_w) = std::io::pipe().map_err(|e| err("pipe", &e))?;
        let child_in: OwnedFd = to_browser_r.into();
        let child_out: OwnedFd = from_browser_w.into();
        let (in_fd, out_fd) = (child_in.as_raw_fd(), child_out.as_raw_fd());

        let mut cmd = Command::new(executable);
        cmd.args(chromium_args(&user_data_dir, no_sandbox))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .process_group(0);
        // SAFETY: only async-signal-safe calls (fcntl, dup2) between fork and exec. The pipe
        // ends are first moved above fd 10 so that placing them on 3 and 4 cannot overwrite
        // one with the other; dup2 clears close-on-exec on the targets.
        unsafe {
            cmd.pre_exec(move || {
                let a = libc::fcntl(in_fd, libc::F_DUPFD_CLOEXEC, 10);
                let b = libc::fcntl(out_fd, libc::F_DUPFD_CLOEXEC, 10);
                if a < 0 || b < 0 || libc::dup2(a, 3) < 0 || libc::dup2(b, 4) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&user_data_dir);
                return Err(err(&format!("starting {}", executable.display()), &e));
            }
        };
        drop(child_in);
        drop(child_out);
        let pgid = child.id().map(|p| p as i32);

        let tail: StderrTail = Arc::default();
        if let Some(stderr) = child.stderr.take() {
            let tail = tail.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::trace!(target: "axiom_render::chromium", "{line}");
                    let mut t = tail.lock().expect("stderr lock");
                    if t.len() == 20 {
                        t.pop_front();
                    }
                    t.push_back(line);
                }
            });
        }

        let reader =
            pipe::Receiver::from_owned_fd(from_browser_r.into()).map_err(|e| err("pipe", &e))?;
        let writer =
            pipe::Sender::from_owned_fd(to_browser_w.into()).map_err(|e| err("pipe", &e))?;
        let conn = Connection::start(reader, writer);
        let mut browser = Browser {
            child,
            pgid,
            conn,
            user_data_dir,
            uses: 0,
        };
        let version = tokio::time::timeout(
            Duration::from_secs(30),
            browser.conn.call(None, "Browser.getVersion", json!({})),
        )
        .await;
        match version {
            Ok(Ok(v)) => {
                tracing::debug!(
                    "chromium started: {}",
                    v.get("product").and_then(|p| p.as_str()).unwrap_or("?")
                );
                Ok(browser)
            }
            other => {
                browser.kill();
                // Give the stderr reader a moment to collect the reason.
                tokio::time::sleep(Duration::from_millis(100)).await;
                let reason = match other {
                    Ok(Err(e)) => e.to_string(),
                    Err(_) => "no answer within 30 seconds".to_string(),
                    Ok(Ok(_)) => unreachable!(),
                };
                let tail = tail
                    .lock()
                    .expect("stderr lock")
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n");
                Err(LaunchError(format!(
                    "Chromium ({}) did not start: {reason}\n{tail}",
                    executable.display()
                )))
            }
        }
    }

    /// True while the process runs and the pipe is open.
    pub fn is_alive(&mut self) -> bool {
        !self.conn.is_closed() && matches!(self.child.try_wait(), Ok(None))
    }

    /// Kills the browser and all its helper processes at once.
    pub fn kill(&mut self) {
        if let Some(pgid) = self.pgid.take() {
            // SAFETY: plain kill(2) on our own child's process group.
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
        let _ = self.child.start_kill();
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.kill();
        let dir = self.user_data_dir.clone();
        if std::fs::remove_dir_all(&dir).is_err() && dir.exists() {
            // The killed processes may still be letting go of the profile directory.
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(500));
                let _ = std::fs::remove_dir_all(&dir);
            });
        }
    }
}
