//! Window previews above the dock: hovering an app shows a picture of each of
//! its windows so you can pick one (click), or close it (×, middle-click).
//!
//! Pictures are taken with PrintWindow(PW_RENDERFULLCONTENT), which works for
//! GPU-drawn apps like Chrome, scaled down and refreshed about once a second
//! while the preview is open. (DWM thumbnails would be live, but they are drawn
//! under the web view that renders the cards, so they never showed.)

use crate::{appbar, glass};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, HALFTONE, HGDIOBJ, ReleaseDC, SRCCOPY,
    SelectObject, SetBrushOrgEx, SetStretchBltMode, StretchBlt,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, HWND_TOPMOST, IsIconic, IsWindow, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetWindowPos, ShowWindow,
};

/// Card layout in DIPs.
const SHOT_H: f64 = 132.0;
const TITLE_H: f64 = 30.0;
const PAD: f64 = 8.0;
const GAP: f64 = 8.0;
const EDGE: f64 = 10.0;

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    pub hwnd: i64,
    pub title: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub minimized: bool,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Shot {
    hwnd: i64,
    img: String,
}

/// Last picture of each window seen in front, so minimized windows still have one.
static CACHE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<i64, (String, std::time::Instant)>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

fn remember(raw: i64, img: &str) {
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    c.insert(raw, (img.to_string(), std::time::Instant::now()));
    if c.len() > 40 {
        c.retain(|k, _| unsafe { IsWindow(Some(h(*k))).as_bool() });
        while c.len() > 40 {
            let Some(oldest) = c.iter().min_by_key(|(_, v)| v.1).map(|(k, _)| *k) else { break };
            c.remove(&oldest);
        }
    }
}

/// Keeps a fresh picture of whatever window is in front: a moment after you
/// switch to it, and every 20 s while it stays there. One small capture at a time.
pub fn spawn_watcher() {
    std::thread::Builder::new()
        .name("ledge-preview-cache".into())
        .spawn(|| {
            let me = std::process::id();
            let mut last: i64 = 0;
            let mut since = std::time::Instant::now();
            let mut taken: Option<std::time::Instant> = None;
            loop {
                std::thread::sleep(Duration::from_millis(1500));
                let fg = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
                if fg.is_invalid() {
                    continue;
                }
                let mut pid = 0u32;
                unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(fg, Some(&mut pid)) };
                if pid == me {
                    continue;
                }
                let raw = fg.0 as isize as i64;
                if raw != last {
                    last = raw;
                    since = std::time::Instant::now();
                    taken = None;
                    continue;
                }
                let due = match taken {
                    None => since.elapsed() > Duration::from_millis(700),
                    Some(t) => t.elapsed() > Duration::from_secs(20),
                };
                if due {
                    let s = appbar::geometry().scale;
                    if let Some(img) = snapshot(fg, (250.0 * s) as i32, (SHOT_H * s) as i32) {
                        remember(raw, &img);
                    }
                    taken = Some(std::time::Instant::now());
                }
            }
        })
        .expect("spawn preview cache");
}

static OPEN: AtomicBool = AtomicBool::new(false);
static HOVER: AtomicBool = AtomicBool::new(false);
static GEN: AtomicU64 = AtomicU64::new(0);

pub fn is_open() -> bool {
    OPEN.load(Ordering::SeqCst)
}

fn h(raw: i64) -> HWND {
    HWND(raw as isize as *mut _)
}

/// The visible frame (without the invisible resize borders) and the full window rect.
fn frames(w: HWND) -> Option<(RECT, RECT)> {
    unsafe {
        let mut full = RECT::default();
        GetWindowRect(w, &mut full).ok()?;
        let mut vis = RECT::default();
        if DwmGetWindowAttribute(w, DWMWA_EXTENDED_FRAME_BOUNDS, &mut vis as *mut _ as *mut _, size_of::<RECT>() as u32).is_err() {
            vis = full;
        }
        (vis.right > vis.left && vis.bottom > vis.top).then_some((vis, full))
    }
}

/// A scaled-down picture of the window as a PNG data URL.
fn snapshot(w: HWND, max_w: i32, max_h: i32) -> Option<String> {
    unsafe {
        if IsIconic(w).as_bool() {
            return None;
        }
        let (vis, full) = frames(w)?;
        let (fw, fh) = (full.right - full.left, full.bottom - full.top);
        let (vw, vh) = (vis.right - vis.left, vis.bottom - vis.top);
        if fw <= 0 || fh <= 0 || fw > 8000 || fh > 8000 {
            return None;
        }
        let scale = (max_w as f64 / vw as f64).min(max_h as f64 / vh as f64).min(1.0);
        let (tw, th) = (((vw as f64 * scale).round() as i32).max(1), ((vh as f64 * scale).round() as i32).max(1));
        let screen = GetDC(None);
        let big_dc = CreateCompatibleDC(Some(screen));
        let big = CreateCompatibleBitmap(screen, fw, fh);
        let old_big = SelectObject(big_dc, HGDIOBJ(big.0));
        let ok = PrintWindow(w, big_dc, PRINT_WINDOW_FLAGS(2)).as_bool(); // PW_RENDERFULLCONTENT
        let small_dc = CreateCompatibleDC(Some(screen));
        let small = CreateCompatibleBitmap(screen, tw, th);
        let old_small = SelectObject(small_dc, HGDIOBJ(small.0));
        if ok {
            SetStretchBltMode(small_dc, HALFTONE);
            let _ = SetBrushOrgEx(small_dc, 0, 0, None);
            let _ = StretchBlt(small_dc, 0, 0, tw, th, Some(big_dc), vis.left - full.left, vis.top - full.top, vw, vh, SRCCOPY);
        }
        SelectObject(big_dc, old_big);
        SelectObject(small_dc, old_small);
        let _ = DeleteObject(HGDIOBJ(big.0));
        let _ = DeleteDC(big_dc);
        let _ = DeleteDC(small_dc);
        ReleaseDC(None, screen);
        let url = if ok { crate::shell::bitmap_data_url(small) } else { None };
        let _ = DeleteObject(HGDIOBJ(small.0));
        url
    }
}

fn win(app: &AppHandle) -> Option<(tauri::WebviewWindow, HWND)> {
    let w = app.get_webview_window("preview")?;
    let hw = HWND(w.hwnd().ok()?.0);
    Some((w, hw))
}

/// Shows cards for `windows` (hwnd, title) centred over `anchor_x` (DIPs from the dock's left edge).
pub fn show(app: &AppHandle, windows: Vec<(i64, String)>, anchor_x: f64, icon: Option<String>) {
    let Some((w, dest)) = win(app) else { return };
    let seq = GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let g = appbar::geometry();
    let s = g.scale;
    let max_cards = (((g.monitor_width - 2.0 * EDGE) / (170.0 + GAP)).floor() as usize).clamp(1, 8);
    let mut cards = Vec::new();
    let mut x = EDGE;
    for (raw, title) in windows.into_iter().take(max_cards) {
        if unsafe { !IsWindow(Some(h(raw))).as_bool() } {
            continue;
        }
        let minimized = unsafe { IsIconic(h(raw)).as_bool() };
        let aspect = frames(h(raw))
            .filter(|_| !minimized)
            .map(|(v, _)| (v.right - v.left) as f64 / (v.bottom - v.top) as f64)
            .unwrap_or(16.0 / 10.0);
        let sw = (SHOT_H * aspect).clamp(150.0, 250.0);
        let cw = sw + 2.0 * PAD;
        cards.push(Card { hwnd: raw, title, x, y: EDGE, w: cw, h: TITLE_H + SHOT_H + PAD, minimized });
        x += cw + GAP;
    }
    if cards.is_empty() {
        hide(app);
        return;
    }
    let width = x - GAP + EDGE;
    let height = 2.0 * EDGE + TITLE_H + SHOT_H + PAD;
    let (pw, ph) = ((width * s).round() as i32, (height * s).round() as i32);
    let margin = (12.0 * s) as i32;
    let cx = g.dock_left + (anchor_x * s) as i32;
    let px = (cx - pw / 2).clamp(g.mon_left + margin, g.mon_right - margin - pw);
    let py = g.dock_top - (10.0 * s) as i32 - ph;
    put(dest, px, py, pw, ph, s);
    let _ = w.emit("preview", serde_json::json!({ "cards": cards, "icon": icon }));
    // Last known pictures first (minimized windows keep theirs), then fresh ones.
    {
        let c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        for card in &cards {
            if let Some((img, _)) = c.get(&card.hwnd) {
                let _ = app.emit_to("preview", "preview-shot", Shot { hwnd: card.hwnd, img: img.clone() });
            }
        }
    }

    // Pictures, off the UI thread, refreshed while this preview stays open.
    let app = app.clone();
    let list: Vec<i64> = cards.iter().map(|c| c.hwnd).collect();
    let (max_w, max_h) = ((250.0 * s) as i32, (SHOT_H * s) as i32);
    std::thread::spawn(move || {
        let mut first = true;
        while OPEN.load(Ordering::SeqCst) && GEN.load(Ordering::SeqCst) == seq {
            for &raw in &list {
                if GEN.load(Ordering::SeqCst) != seq {
                    return;
                }
                if let Some(img) = snapshot(h(raw), max_w, max_h) {
                    remember(raw, &img);
                    let _ = app.emit_to("preview", "preview-shot", Shot { hwnd: raw, img });
                }
            }
            std::thread::sleep(Duration::from_millis(if first { 400 } else { 1200 }));
            first = false;
        }
    });
}

/// Puts the window on screen with its glass.
fn put(dest: HWND, x: i32, y: i32, w: i32, h: i32, scale: f64) {
    if !OPEN.swap(true, Ordering::SeqCst) {
        glass::prepare(glass::PREVIEW, x, y, w, h, scale);
    }
    unsafe {
        let _ = SetWindowPos(dest, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
        glass::place(glass::PREVIEW, x, y, w, h, scale);
        let _ = ShowWindow(dest, SW_SHOWNOACTIVATE);
    }
}

// ---------- tips (Wi-Fi, Bluetooth, volume) ----------

/// Which tip is wanted, and where: (sequence, DIPs from the dock's left edge).
static TIP: std::sync::Mutex<Option<(u64, f64)>> = std::sync::Mutex::new(None);

/// Asks the page to draw a tip. It isn't shown until the page has measured it.
pub fn tip(app: &AppHandle, kind: &str, anchor_x: f64) {
    let Some((w, _)) = win(app) else { return };
    let seq = GEN.fetch_add(1, Ordering::SeqCst) + 1;
    *TIP.lock().unwrap_or_else(|e| e.into_inner()) = Some((seq, anchor_x));
    crate::hub::wake(); // the freshest answer
    let _ = w.emit("tip", kind);
}

/// The page drew the tip (or its text changed): show it at this size, in DIPs.
pub fn place_tip(app: &AppHandle, width: f64, height: f64) {
    let Some((_, dest)) = win(app) else { return };
    let Some((seq, anchor_x)) = *TIP.lock().unwrap_or_else(|e| e.into_inner()) else { return };
    if GEN.load(Ordering::SeqCst) != seq {
        return; // the pointer has moved on
    }
    let g = appbar::geometry();
    let s = g.scale;
    let (pw, ph) = ((width * s).ceil() as i32, (height * s).ceil() as i32);
    let margin = (12.0 * s) as i32;
    let cx = g.dock_left + (anchor_x * s) as i32;
    let x = (cx - pw / 2).clamp(g.mon_left + margin, (g.mon_right - margin - pw).max(g.mon_left + margin));
    put(dest, x, g.dock_top - (10.0 * s) as i32 - ph, pw, ph, s);
}

pub fn hide(app: &AppHandle) {
    GEN.fetch_add(1, Ordering::SeqCst);
    if !OPEN.swap(false, Ordering::SeqCst) {
        return;
    }
    HOVER.store(false, Ordering::SeqCst);
    if let Some((w, hw)) = win(app) {
        unsafe {
            let _ = ShowWindow(hw, SW_HIDE);
        }
        glass::hide(glass::PREVIEW);
        let _ = w.emit("preview-hidden", ());
    }
}

/// The pointer left the app button or the preview: hide shortly, unless it
/// moves onto the preview (or another app) in the meantime.
pub fn hide_soon(app: &AppHandle) {
    let seq = GEN.load(Ordering::SeqCst);
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(350));
        if GEN.load(Ordering::SeqCst) == seq && !HOVER.load(Ordering::SeqCst) {
            hide(&app);
        }
    });
}

pub fn set_hover(on: bool) {
    HOVER.store(on, Ordering::SeqCst);
}
