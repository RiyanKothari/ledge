//! The Windows key, for Ledge.
//!
//! * Win + 1…9 opens (or switches to) that app on Ledge's dock, left to right,
//!   like the Windows taskbar. With Shift: a new window.
//! * While Start or Search is open, the dock stays up beside it.
//!
//! Explorer owns Win + 1…9, so Ledge can't register them as ordinary hotkeys;
//! it needs a low-level keyboard hook. The hook looks at one thing — is this a
//! number key while the Windows key is held? — and passes every other key
//! straight on. Nothing you type is stored, logged or sent.

use crate::{config, hub, shell, winwatch};
use serde::Deserialize;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, MSG, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN,
};

/// One app on the dock, in the order it's shown (sent by the dock page).
#[derive(Deserialize, Clone, Default, Debug)]
pub struct DockApp {
    pub hwnds: Vec<i64>,
    pub launch: String,
}

static APPS: Mutex<Vec<DockApp>> = Mutex::new(Vec::new());

pub fn set_apps(list: Vec<DockApp>) {
    *APPS.lock().unwrap_or_else(|e| e.into_inner()) = list;
}

struct Press {
    /// 1–9.
    n: usize,
    new_window: bool,
}

static TX: Mutex<Option<Sender<Press>>> = Mutex::new(None);
/// Number keys whose press Ledge took, so their release is taken too.
static TAKEN: AtomicU16 = AtomicU16::new(0);

#[derive(PartialEq, Debug)]
enum Verdict {
    Pass,
    Take,
    Open(usize),
}

/// What to do with a key. `win`: only the Windows key (and maybe Shift) is held.
fn judge(vk: u32, down: bool, win: bool, taken: u16) -> (Verdict, u16) {
    if !(0x31..=0x39).contains(&vk) {
        return (Verdict::Pass, taken);
    }
    let n = (vk - 0x30) as usize;
    let bit = 1u16 << n;
    match (down, taken & bit != 0) {
        (true, true) => (Verdict::Take, taken), // auto-repeat of a press we took
        (true, false) if win => (Verdict::Open(n), taken | bit),
        (false, true) => (Verdict::Take, taken & !bit),
        _ => (Verdict::Pass, taken),
    }
}

fn held(k: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(k.0 as i32) < 0 }
}

unsafe extern "system" fn hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            let vk = (*(lp.0 as *const KBDLLHOOKSTRUCT)).vkCode;
            // Everything but the number row leaves here, untouched.
            if (0x31..=0x39).contains(&vk) {
                let down = matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
                let win = (held(VK_LWIN) || held(VK_RWIN)) && !held(VK_CONTROL) && !held(VK_MENU);
                let (v, taken) = judge(vk, down, win, TAKEN.load(Ordering::SeqCst));
                TAKEN.store(taken, Ordering::SeqCst);
                if let Verdict::Open(n) = v {
                    if let Some(tx) = TX.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                        let _ = tx.send(Press { n, new_window: held(VK_SHIFT) });
                    }
                }
                if v != Verdict::Pass {
                    return LRESULT(1);
                }
            }
        }
        CallNextHookEx(None, code, wp, lp)
    }
}

fn open(p: Press) {
    // Windows never saw the number key, so releasing the Windows key alone would
    // open Start. An unassigned key in between tells it this was a shortcut.
    shell::tap(VIRTUAL_KEY(0xE8));
    let Some(app) = APPS.lock().unwrap_or_else(|e| e.into_inner()).get(p.n - 1).cloned() else { return };
    if app.hwnds.is_empty() || p.new_window {
        let path = app.launch;
        shell::run(move || match path.strip_prefix("shell:AppsFolder\\") {
            Some(aumid) => shell::launch_app_id(aumid),
            None => shell::launch(&path),
        });
    } else {
        winwatch::click_group(&app.hwnds);
    }
}

static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);

/// Turns Win + 1…9 on or off. Off means the hook is gone, not just idle.
pub fn set_enabled(on: bool) {
    let running = HOOK_THREAD.load(Ordering::SeqCst);
    if !on {
        if running != 0 {
            unsafe {
                let _ = PostThreadMessageW(running, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        return;
    }
    if running != 0 {
        return;
    }
    std::thread::Builder::new()
        .name("ledge-keys".into())
        .spawn(|| unsafe {
            if HOOK_THREAD.compare_exchange(0, GetCurrentThreadId(), Ordering::SeqCst, Ordering::SeqCst).is_err() {
                return;
            }
            let inst = GetModuleHandleW(None).ok().map(|m| m.into());
            if let Ok(h) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), inst, 0) {
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {}
                let _ = UnhookWindowsHookEx(h);
            }
            TAKEN.store(0, Ordering::SeqCst);
            HOOK_THREAD.store(0, Ordering::SeqCst);
        })
        .expect("spawn keys");
}

pub fn spawn() {
    let (tx, rx) = channel::<Press>();
    *TX.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    // Apps open on their own thread: a hook must answer at once.
    std::thread::Builder::new()
        .name("ledge-keys-open".into())
        .spawn(move || {
            for p in rx {
                open(p);
            }
        })
        .expect("spawn key actions");
    set_enabled(config::get().win_number_keys);
}

// ---------- Start ----------

static START_OPEN: AtomicBool = AtomicBool::new(false);
static START_CLOSED: Mutex<Option<Instant>> = Mutex::new(None);

/// Start and Search (which is what hosts Start on recent Windows 11 builds).
fn is_start(class: &str, exe: &str) -> bool {
    let exe = exe.rsplit('\\').next().unwrap_or(exe).to_ascii_lowercase();
    class == "Windows.UI.Core.CoreWindow" && matches!(exe.as_str(), "startmenuexperiencehost.exe" | "searchhost.exe" | "searchapp.exe")
}

/// The window in front changed (called by winwatch).
pub fn on_foreground(class: &str, exe: impl FnOnce() -> String) {
    let now = class == "Windows.UI.Core.CoreWindow" && is_start(class, &exe());
    if START_OPEN.swap(now, Ordering::SeqCst) == now {
        return;
    }
    if now {
        hub::wake();
    } else {
        *START_CLOSED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    }
}

pub fn start_open() -> bool {
    if !START_OPEN.load(Ordering::SeqCst) {
        return false;
    }
    // winwatch doesn't hear about Ledge's own windows: a click on the dock closes Start too.
    let front = unsafe { GetForegroundWindow() };
    if !front.is_invalid() && winwatch::pid_of(front) == winwatch::own_pid() {
        on_foreground("", String::new);
        return false;
    }
    true
}

/// Opens the Windows Start menu, or leaves it closed when this very click
/// just closed it (clicking the dock takes the focus Start needs to stay open).
pub fn toggle_start() {
    start_open(); // notices a close that this click caused
    let just_closed = START_CLOSED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|t| t.elapsed() < Duration::from_millis(450));
    if !just_closed {
        shell::shell_action("start");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: u32 = 0x31;

    #[test]
    fn win_and_a_number_opens_that_app_once() {
        let (v, t) = judge(ONE, true, true, 0);
        assert_eq!(v, Verdict::Open(1));
        let (v, t) = judge(ONE, true, true, t);
        assert_eq!(v, Verdict::Take, "holding the key down doesn't reopen it");
        // The Windows key may be let go first: the number's release is still ours.
        let (v, t) = judge(ONE, false, false, t);
        assert_eq!((v, t), (Verdict::Take, 0));
        assert_eq!(judge(0x39, true, true, 0).0, Verdict::Open(9));
    }

    #[test]
    fn ordinary_typing_passes_through() {
        for vk in 0..256u32 {
            assert_eq!(judge(vk, true, false, 0), (Verdict::Pass, 0));
            assert_eq!(judge(vk, false, false, 0), (Verdict::Pass, 0));
        }
        // Win + anything that isn't 1–9 belongs to Windows (Win + 0, E, D, L…).
        for vk in (0..256u32).filter(|v| !(0x31..=0x39).contains(v)) {
            assert_eq!(judge(vk, true, true, 0), (Verdict::Pass, 0));
        }
    }

    #[test]
    fn knows_the_start_menu() {
        let core = "Windows.UI.Core.CoreWindow";
        assert!(is_start(core, r"C:\Windows\SystemApps\MicrosoftWindows.Client.CBS_cw5n1h2txyewy\SearchHost.exe"));
        assert!(is_start(core, r"C:\Windows\SystemApps\X\StartMenuExperienceHost.exe"));
        assert!(!is_start(core, r"C:\Windows\SystemApps\X\ShellExperienceHost.exe"));
        assert!(!is_start("Chrome_WidgetWin_1", r"C:\X\SearchHost.exe"));
    }
}
