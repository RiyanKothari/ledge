//! ChatGPT plan usage: the limits OpenAI counts for Codex and agent work.
//!
//! Two sources, best first:
//! * chatgpt.com, signed in once inside Ledge (see `webusage.rs`): the same
//!   numbers Codex shows, read from the address OpenAI's own open-source client
//!   uses (`/backend-api/wham/usage`).
//! * Codex's logs on this PC (see `ai.rs`): as fresh as the last Codex session.
//!
//! OpenAI publishes no count for ordinary chat messages, so Ledge shows none.
//! The page's short-lived access token is used inside that page for the one
//! request and is never handed to Ledge.

use crate::ai::{CodexUsage, LimitWindow};
use crate::webusage::{self, MARK, Site};
use crate::{config, hub};
use serde::Serialize;
use serde_json::Value;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::AppHandle;

#[derive(Serialize, Clone, PartialEq, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Extra {
    pub name: String,
    pub window: LimitWindow,
}

#[derive(Serialize, Clone, PartialEq, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ChatGpt {
    /// Signed in to chatgpt.com inside Ledge.
    pub connected: bool,
    /// ChatGPT or Codex is on this PC, so the widget is worth offering.
    pub installed: bool,
    /// "chatgpt.com" or "codex"; "" when there's nothing to show.
    pub via: String,
    pub plan: String,
    /// Shortest window first.
    pub windows: Vec<LimitWindow>,
    /// Limits of their own that some models have.
    pub extra: Vec<Extra>,
    pub as_of: Option<i64>,
    pub error: Option<String>,
}

#[derive(Clone, Default)]
struct Web {
    plan: String,
    windows: Vec<LimitWindow>,
    extra: Vec<Extra>,
    fetched_at: Option<i64>,
    error: Option<String>,
}

static WEB: Mutex<Web> = Mutex::new(Web { plan: String::new(), windows: Vec::new(), extra: Vec::new(), fetched_at: None, error: None });

static SITE: Site = Site {
    host: "chatgpt.com",
    signin: "chatgpt-signin",
    probe: "chatgpt-usage",
    title: "Connect ChatGPT — Ledge",
    login: "https://chatgpt.com/auth/login",
    page: "https://chatgpt.com/robots.txt",
    script,
    apply,
    failed: |e| WEB.lock().unwrap_or_else(|e| e.into_inner()).error = Some(e),
    connected: |c| {
        c.chatgpt_web = true;
        c.widgets.chatgpt = true;
    },
    waiter: Mutex::new(None),
};

/// Runs on chatgpt.com pages only, and reports nothing but the plan and its limits.
fn script(mode: &str) -> String {
    format!(
        r#"(() => {{
  if (location.hostname !== "chatgpt.com") return;
  const MODE = "{mode}";
  const say = (o) => {{
    if (!document.head) document.documentElement.prepend(document.createElement("head"));
    document.title = "{MARK}" + JSON.stringify(o);
  }};
  async function token() {{
    const r = await fetch("/api/auth/session", {{ credentials: "include", headers: {{ accept: "application/json" }} }});
    if (!r.ok) return {{ status: r.status }};
    const s = await r.json().catch(() => null);
    return {{ status: 200, key: s && s.accessToken }};
  }}
  async function usage() {{
    const t = await token();
    if (t.status !== 200) return {{ signedIn: true, status: t.status }};
    if (!t.key) return {{ signedIn: false, status: 0 }};
    const u = await fetch("/backend-api/wham/usage", {{ credentials: "include", headers: {{ accept: "application/json", authorization: "Bearer " + t.key }} }});
    if (!u.ok) return {{ signedIn: u.status !== 401, status: u.status }};
    const v = await u.json();
    return {{ signedIn: true, usage: {{ plan_type: v.plan_type, rate_limit: v.rate_limit, additional_rate_limits: v.additional_rate_limits }} }};
  }}
  const run = async () => {{
    try {{ say(await usage()); }} catch (e) {{ say({{ error: String(e) }}); }}
  }};
  const start = () => {{
    if (MODE === "usage") return run();
    const t = setInterval(async () => {{
      try {{
        if ((await token()).key) {{ clearInterval(t); run(); }}
      }} catch (e) {{}}
    }}, 2500);
  }};
  if (document.readyState === "loading") addEventListener("DOMContentLoaded", start); else start();
}})();"#
    )
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn window(v: &Value) -> Option<LimitWindow> {
    Some(LimitWindow {
        used_percent: v.get("used_percent")?.as_f64()?.clamp(0.0, 100.0),
        window_minutes: v.get("limit_window_seconds").and_then(Value::as_u64).unwrap_or(0) / 60,
        resets_at: v.get("reset_at").and_then(Value::as_i64).filter(|s| *s > 0).map(|s| s * 1000),
    })
}

fn windows_of(limit: &Value) -> Vec<LimitWindow> {
    let mut v: Vec<_> = ["primary_window", "secondary_window"].iter().filter_map(|k| window(&limit[*k])).collect();
    v.sort_by_key(|w| w.window_minutes);
    v
}

fn apply(report: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(report) else { return false };
    let mut st = WEB.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(u) = v.get("usage") {
        st.plan = u["plan_type"].as_str().unwrap_or_default().to_string();
        st.windows = windows_of(&u["rate_limit"]);
        st.extra = u["additional_rate_limits"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|l| {
                let name = l["limit_name"].as_str().or(l["metered_feature"].as_str())?.to_string();
                // The fuller of its windows is the one that will stop you.
                let window = windows_of(&l["rate_limit"]).into_iter().max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))?;
                Some(Extra { name, window })
            })
            .collect();
        st.fetched_at = Some(now_ms());
        st.error = None;
        return true;
    }
    let signed_in = v["signedIn"].as_bool().unwrap_or(false);
    st.error = Some(webusage::refusal(SITE.host, signed_in, v["status"].as_i64().unwrap_or(0), v["error"].as_str()));
    signed_in
}

/// What to show: a live reading, else what Codex last logged.
fn merge(connected: bool, installed: bool, web: Web, codex: Option<CodexUsage>, now: i64) -> ChatGpt {
    let mut out = ChatGpt { connected, installed, error: if connected { web.error } else { None }, ..Default::default() };
    let fresh = connected && web.fetched_at.is_some_and(|t| now - t < 45 * 60_000);
    // An old log says nothing about now: its windows are long gone.
    let codex = codex.filter(|c| c.available && c.primary.is_some() && now - c.as_of < 7 * 86_400_000);
    if fresh {
        out.via = "chatgpt.com".into();
        out.plan = web.plan;
        out.windows = web.windows;
        out.extra = web.extra;
        out.as_of = web.fetched_at;
    } else if let Some(c) = codex {
        out.via = "codex".into();
        out.plan = c.plan_type.unwrap_or_default();
        out.windows = [c.primary, c.secondary].into_iter().flatten().collect();
        out.windows.sort_by_key(|w| w.window_minutes);
        out.as_of = Some(c.as_of);
    }
    // A window that has reset since the reading starts again at zero.
    for w in out.windows.iter_mut().chain(out.extra.iter_mut().map(|e| &mut e.window)) {
        if w.resets_at.is_some_and(|r| r <= now) {
            w.used_percent = 0.0;
            w.resets_at = None;
        }
    }
    out
}

fn installed() -> bool {
    dirs::home_dir().is_some_and(|h| h.join(".codex").is_dir()) || crate::shell::apps_cached().iter().any(|a| a.name.eq_ignore_ascii_case("ChatGPT"))
}

pub fn connect(app: &AppHandle) -> Result<(), String> {
    webusage::open_sign_in(app, &SITE)
}

pub fn refresh_now(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        webusage::probe(&app, &SITE).await;
        hub::wake();
    });
}

pub async fn run(app: AppHandle) {
    let here = tauri::async_runtime::spawn_blocking(installed).await.unwrap_or(false);
    let mut last: Option<Instant> = None;
    loop {
        let on = config::get().chatgpt_web;
        if !on {
            last = None;
        } else if last.is_none_or(|t| t.elapsed() > Duration::from_secs(300)) {
            last = Some(Instant::now());
            // Signed in a moment ago: that window already brought the numbers.
            let age = WEB.lock().unwrap_or_else(|e| e.into_inner()).fetched_at.map_or(i64::MAX, |t| now_ms() - t);
            if age > 60_000 {
                webusage::probe(&app, &SITE).await;
            }
        }
        let codex = hub::last("ai").and_then(|v| serde_json::from_value::<CodexUsage>(v["codex"].clone()).ok());
        let web = WEB.lock().unwrap_or_else(|e| e.into_inner()).clone();
        hub::publish(&app, "chatgpt", &merge(on, here, web, codex, now_ms()));
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_plan_and_its_windows() {
        let r = r#"{"signedIn":true,"usage":{"plan_type":"plus","rate_limit":{"allowed":true,"limit_reached":false,
            "primary_window":{"used_percent":42,"limit_window_seconds":18000,"reset_after_seconds":60,"reset_at":1798000000},
            "secondary_window":{"used_percent":7,"limit_window_seconds":604800,"reset_after_seconds":60,"reset_at":1798500000}},
            "additional_rate_limits":[{"limit_name":"Fast model","rate_limit":{"primary_window":{"used_percent":90,"limit_window_seconds":18000,"reset_at":1798000000},"secondary_window":null}}]}}"#;
        assert!(apply(r));
        let web = WEB.lock().unwrap().clone();
        assert_eq!(web.windows[0].resets_at, Some(1_798_000_000_000));
        let now = web.fetched_at.unwrap();
        let s = merge(true, true, Web { windows: web.windows.iter().cloned().map(|w| LimitWindow { resets_at: Some(now + 1000), ..w }).collect(), ..web.clone() }, None, now);
        assert_eq!((s.via.as_str(), s.plan.as_str()), ("chatgpt.com", "plus"));
        assert_eq!(s.windows.iter().map(|w| (w.window_minutes, w.used_percent)).collect::<Vec<_>>(), [(300, 42.0), (10080, 7.0)]);
        assert_eq!(s.extra[0].name, "Fast model");

        assert!(!apply(r#"{"signedIn":false,"status":0}"#));
        assert_eq!(WEB.lock().unwrap().error.as_deref(), Some("Signed out of chatgpt.com"));
        assert!(apply(r#"{"signedIn":true,"status":403}"#), "a browser check isn't a sign-out");
    }

    #[test]
    fn falls_back_to_codex_and_forgets_reset_windows() {
        let w = |m, p, r| LimitWindow { used_percent: p, window_minutes: m, resets_at: Some(r) };
        let codex = CodexUsage { available: true, primary: Some(w(300, 80.0, 50)), secondary: Some(w(10080, 30.0, 500)), plan_type: Some("plus".into()), as_of: 10 };
        let s = merge(false, true, Web::default(), Some(codex.clone()), 100);
        assert_eq!(s.via, "codex");
        assert_eq!(s.windows.iter().map(|w| w.used_percent).collect::<Vec<_>>(), [0.0, 30.0], "the first window has reset");
        // A stale website reading gives way to the log; its error still shows.
        let old = Web { fetched_at: Some(0), windows: vec![w(300, 1.0, i64::MAX)], error: Some("Signed out of chatgpt.com".into()), ..Default::default() };
        let s = merge(true, true, old, Some(codex), 46 * 60_000);
        assert_eq!((s.via.as_str(), s.error.is_some()), ("codex", true));
        assert_eq!(merge(false, false, Web::default(), None, 0), ChatGpt::default());
    }
}
