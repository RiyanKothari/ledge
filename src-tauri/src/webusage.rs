//! Reads plan usage from a website the user signed in to, inside Ledge.
//!
//! The user signs in once in a Ledge window. Ledge never sees the password, and
//! the session stays in Ledge's own web view profile. After that a hidden,
//! short-lived web view opens a tiny page on the same site, asks the address the
//! site's own usage page uses, and closes again. The answer comes back through
//! the page's title, so the website gets no access to Ledge's commands.

use crate::config::{self, Config};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

pub const MARK: &str = "LEDGE";

pub struct Site {
    /// "claude.ai", for messages.
    pub host: &'static str,
    pub signin: &'static str,
    pub probe: &'static str,
    pub title: &'static str,
    pub login: &'static str,
    /// A small static page: the script needs the site's origin, not its app.
    pub page: &'static str,
    /// The script for "signin" (waits until signed in) or "usage".
    pub script: fn(&str) -> String,
    /// Takes in one report; true when the user is signed in.
    pub apply: fn(&str) -> bool,
    pub failed: fn(String),
    pub connected: fn(&mut Config),
    pub waiter: Mutex<Option<tokio::sync::oneshot::Sender<String>>>,
}

pub fn report_of(title: &str) -> Option<&str> {
    title.strip_prefix(MARK).filter(|r| r.starts_with('{'))
}

/// Why a site didn't give the numbers, in words.
pub fn refusal(host: &str, signed_in: bool, status: i64, error: Option<&str>) -> String {
    match (error, signed_in, status) {
        (Some(e), ..) => format!("{host} didn't answer ({e})"),
        (_, false, _) => format!("Signed out of {host}"),
        (_, _, 403) => format!("{host} wants to check the browser first"),
        (_, _, 429) => format!("{host} is asking Ledge to slow down"),
        (_, _, s) => format!("{host} answered with error {s}"),
    }
}

/// Opens the sign-in window. Once the site says the user is in, Ledge switches
/// to its numbers and closes the window.
pub fn open_sign_in(app: &AppHandle, site: &'static Site) -> Result<(), String> {
    if let Some(w) = app.get_webview_window(site.signin) {
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    let url = site.login.parse().map_err(|e| format!("{e}"))?;
    WebviewWindowBuilder::new(app, site.signin, WebviewUrl::External(url))
        .title(site.title)
        .inner_size(480.0, 760.0)
        .center()
        .theme(Some(tauri::Theme::Dark))
        .initialization_script((site.script)("signin"))
        .on_document_title_changed(move |w, title| {
            let Some(report) = report_of(&title) else { return };
            if (site.apply)(report) {
                if let Ok(cfg) = config::update(site.connected) {
                    let _ = w.app_handle().emit("config", &cfg);
                }
                let w = w.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    let _ = w.close();
                });
            }
        })
        .build()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// One reading: a hidden web view, alive for a few seconds.
pub async fn probe(app: &AppHandle, site: &'static Site) {
    if let Some(old) = app.get_webview_window(site.probe) {
        let _ = old.destroy();
    }
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    *site.waiter.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    let Ok(url) = site.page.parse() else { return };
    let built = WebviewWindowBuilder::new(app, site.probe, WebviewUrl::External(url))
        .title("Ledge")
        .visible(false)
        .focused(false)
        .skip_taskbar(true)
        .inner_size(320.0, 240.0)
        .initialization_script((site.script)("usage"))
        .on_document_title_changed(move |_, title| {
            if let Some(report) = report_of(&title) {
                if let Some(tx) = site.waiter.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    let _ = tx.send(report.to_string());
                }
            }
        })
        .build();
    let Ok(w) = built else {
        (site.failed)(format!("Couldn't open {}", site.host));
        return;
    };
    match tokio::time::timeout(Duration::from_secs(40), rx).await {
        Ok(Ok(report)) => {
            (site.apply)(&report);
        }
        _ => (site.failed)(format!("{} didn't answer", site.host)),
    }
    let _ = w.destroy();
}
