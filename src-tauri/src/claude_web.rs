//! Exact Claude plan usage — the same numbers as claude.ai → Settings → Usage.
//!
//! Claude Code's logs only see Claude Code. Chats in the Claude app and on
//! claude.ai use the same 5-hour and weekly limits, so a log-based estimate can
//! never match. Instead the user signs in to claude.ai once, inside a Ledge
//! window (see `webusage.rs`), and every couple of minutes (every 30 s while
//! Claude Code is busy) Ledge asks the endpoint the Usage page itself uses.

use crate::webusage::{self, MARK, Site};
use crate::{ai, config};
use serde_json::Value;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::AppHandle;

static SITE: Site = Site {
    host: "claude.ai",
    signin: "claude-signin",
    probe: "claude-usage",
    title: "Connect Claude — Ledge",
    login: "https://claude.ai/login",
    page: "https://claude.ai/robots.txt",
    script,
    apply,
    failed: |e| STATE.lock().unwrap_or_else(|e| e.into_inner()).error = Some(e),
    connected: |c| c.claude_web = true,
    waiter: Mutex::new(None),
};

#[derive(Clone, Default, Debug, PartialEq)]
pub struct WebPlan {
    pub five_hour: Option<ai::PlanWindow>,
    pub seven_day: Option<ai::PlanWindow>,
    pub fetched_at: Option<i64>,
    pub error: Option<String>,
}

static STATE: Mutex<WebPlan> = Mutex::new(WebPlan { five_hour: None, seven_day: None, fetched_at: None, error: None });

pub fn state() -> WebPlan {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Runs on claude.ai pages only. `MODE` is "signin" (wait until signed in) or "usage".
fn script(mode: &str) -> String {
    format!(
        r#"(() => {{
  if (location.hostname !== "claude.ai") return;
  const MODE = "{mode}";
  const say = (o) => {{
    if (!document.head) document.documentElement.prepend(document.createElement("head"));
    document.title = "{MARK}" + JSON.stringify(o);
  }};
  const get = (u) => fetch(u, {{ credentials: "include", headers: {{ accept: "application/json" }} }});
  async function usage() {{
    const r = await get("/api/organizations");
    if (!r.ok) {{
      // Signed out answers in JSON; a page in the way (a browser check, an outage) doesn't.
      const json = await r.text().then((t) => {{ try {{ JSON.parse(t); return true; }} catch {{ return false; }} }});
      return {{ signedIn: !(r.status === 401 || (r.status === 403 && json)), status: r.status }};
    }}
    const orgs = await r.json();
    if (!Array.isArray(orgs) || !orgs.length) return {{ signedIn: false, status: 0 }};
    const org = orgs.find((o) => (o.capabilities || []).some((c) => /max|pro|team|enterprise/i.test(c))) || orgs[0];
    const u = await get("/api/organizations/" + org.uuid + "/usage");
    if (!u.ok) return {{ signedIn: true, status: u.status }};
    return {{ signedIn: true, usage: await u.json() }};
  }}
  const run = async () => {{
    try {{ say(await usage()); }} catch (e) {{ say({{ error: String(e) }}); }}
  }};
  const start = () => {{
    if (MODE === "usage") return run();
    const t = setInterval(async () => {{
      try {{
        const r = await get("/api/organizations");
        if (r.ok) {{ clearInterval(t); run(); }}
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

/// Applies one report from the page. Returns whether the user is signed in.
pub fn apply(report: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(report) else { return false };
    let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(u) = v.get("usage") {
        let (five, seven) = ai::parse_plan(u);
        st.five_hour = five;
        st.seven_day = seven;
        st.fetched_at = Some(now_ms());
        st.error = None;
        return true;
    }
    let signed_in = v.get("signedIn").and_then(Value::as_bool).unwrap_or(false);
    st.error = Some(webusage::refusal(SITE.host, signed_in, v["status"].as_i64().unwrap_or(0), v["error"].as_str()));
    signed_in
}

pub fn open_sign_in(app: &AppHandle) -> Result<(), String> {
    webusage::open_sign_in(app, &SITE)
}

pub async fn run(app: AppHandle) {
    let mut last: Option<Instant> = None;
    let mut last_tokens = 0u64;
    loop {
        if config::get().claude_web {
            let tokens = ai::local_tokens();
            let age = last.map(|t| t.elapsed()).unwrap_or(Duration::MAX);
            let busy = tokens != last_tokens;
            if age > Duration::from_secs(120) || (busy && age > Duration::from_secs(30)) {
                last_tokens = tokens;
                last = Some(Instant::now());
                webusage::probe(&app, &SITE).await;
            }
        } else {
            last = None;
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// Read again right away (after sign-in, or from the panel's refresh).
pub fn refresh_now(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { webusage::probe(&app, &SITE).await });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webusage::report_of;

    #[test]
    fn reads_usage_reports() {
        assert!(report_of("Claude").is_none());
        let r = r#"{"signedIn":true,"usage":{"five_hour":{"utilization":37.0,"resets_at":"2026-11-16T15:00:00+00:00"},"seven_day":{"utilization":12.5,"resets_at":null}}}"#;
        assert!(apply(report_of(&format!("LEDGE{r}")).unwrap()));
        let s = state();
        assert_eq!(s.five_hour.as_ref().map(|w| w.used_percent), Some(37.0));
        assert_eq!(s.seven_day.as_ref().map(|w| w.used_percent), Some(12.5));
        assert!(s.error.is_none());
        assert!(!apply(r#"{"signedIn":false,"status":401}"#));
        assert!(state().error.unwrap().contains("Signed out"));
        assert!(apply(r#"{"signedIn":true,"status":403}"#));
        assert!(!state().error.unwrap().contains("Signed out"), "a browser check isn't a sign-out");
    }
}
