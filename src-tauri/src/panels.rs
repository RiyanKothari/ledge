//! The parts of the Control Center that differ from PC to PC.
//!
//! Everything here is asked of Windows, never assumed: each screen's refresh
//! rates, HDR, automatic colour management and colour profiles; the power
//! mode; the mobile hotspot; keyboards, VPNs, camera effects, a rotation
//! sensor; and the control apps the PC's maker put on it. What a PC doesn't
//! have is `None`, `false` or an empty list, and the Control Center leaves it
//! out. Published on the "panels" channel.

use crate::{appbar, hub, shell, wifi};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tauri::AppHandle;
use windows::Networking::Connectivity::NetworkInformation;
use windows::Networking::NetworkOperators::{NetworkOperatorTetheringManager, TetheringCapability, TetheringOperationStatus, TetheringOperationalState};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, HWND, LPARAM, LUID, LocalFree, WPARAM};
use windows::Win32::Globalization::LCIDToLocaleName;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Power::PowerGetActiveScheme;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::ColorSystem::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, GetKeyboardLayoutList};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR, w};

type Res<T> = Result<T, String>;

#[derive(Serialize, Clone, PartialEq, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    /// The file Windows knows it by.
    pub id: String,
    pub name: String,
}

#[derive(Serialize, Clone, PartialEq, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Screen {
    /// "\\.\DISPLAY1"
    pub id: String,
    pub name: String,
    pub built_in: bool,
    pub rate: u32,
    /// Refresh rates at the current resolution, slowest first.
    pub rates: Vec<u32>,
    /// None when this screen can't.
    pub hdr: Option<bool>,
    pub auto_colour: Option<bool>,
    pub profile: Option<String>,
    pub profiles: Vec<Profile>,
}

#[derive(Serialize, Clone, PartialEq, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Panels {
    pub screens: Vec<Screen>,
    /// "efficient" | "balanced" | "performance"; None when the power plan has no modes.
    pub power_mode: Option<String>,
    pub hotspot: Option<bool>,
    pub dark: bool,
    pub captions: Option<bool>,
    /// The keyboard in use ("en-IN"), when there's more than one.
    pub keyboard: Option<String>,
    pub cast: bool,
    pub vpn: bool,
    pub camera_effects: bool,
    pub rotation: bool,
    /// Control apps from the PC's maker (and its graphics and sound), if installed.
    pub apps: Vec<shell::AppEntry>,
}

fn text(buf: &[u16]) -> String {
    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())])
}

// ---------- screens ----------

/// One lit screen, as the display driver knows it.
struct Path_ {
    adapter: LUID,
    source: u32,
    target: u32,
}

fn active_paths() -> Vec<Path_> {
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) != ERROR_SUCCESS {
            return vec![];
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None) != ERROR_SUCCESS {
            return vec![];
        }
        paths.truncate(np as usize);
        paths.iter().map(|p| Path_ { adapter: p.sourceInfo.adapterId, source: p.sourceInfo.id, target: p.targetInfo.id }).collect()
    }
}

fn header<T>(kind: i32, adapter: LUID, id: u32) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(kind), size: size_of::<T>() as u32, adapterId: adapter, id }
}

fn gdi_name(p: &Path_) -> Option<String> {
    let mut n = DISPLAYCONFIG_SOURCE_DEVICE_NAME { header: header::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(1, p.adapter, p.source), ..Default::default() };
    (unsafe { DisplayConfigGetDeviceInfo(&mut n.header) } == 0).then(|| text(&n.viewGdiDeviceName))
}

/// (the screen's own name, whether it's the laptop's)
fn target_name(p: &Path_) -> (String, bool) {
    let mut n = DISPLAYCONFIG_TARGET_DEVICE_NAME { header: header::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(2, p.adapter, p.target), ..Default::default() };
    if unsafe { DisplayConfigGetDeviceInfo(&mut n.header) } != 0 {
        return (String::new(), false);
    }
    // LVDS, embedded DisplayPort, embedded UDI, "internal".
    let built_in = matches!(n.outputTechnology.0, 6 | 11 | 13 | i32::MIN);
    (text(&n.monitorFriendlyDeviceName), built_in)
}

/// Windows 11 24H2's answer (types 15-17): HDR and automatic colour management apart.
#[repr(C)]
struct ColourInfo2 {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    bits: u32,
    encoding: i32,
    depth: u32,
    mode: i32,
}

/// Older Windows (types 9 and 10): one "advanced colour" switch, which is HDR.
#[repr(C)]
struct ColourInfo1 {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    bits: u32,
    encoding: i32,
    depth: u32,
}

#[repr(C)]
struct SetColour {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    on: u32,
}

/// (HDR, automatic colour management) from the newer bits: None = not supported.
fn colour_bits(b: u32) -> (Option<bool>, Option<bool>) {
    let limited = b & 1 << 3 != 0; // switched off by policy
    let read = |can: u32, on: u32| (b & 1 << can != 0 && !limited).then_some(b & 1 << on != 0);
    (read(4, 5), read(6, 7))
}

fn colour(p: &Path_) -> (Option<bool>, Option<bool>) {
    unsafe {
        let mut v2 = ColourInfo2 { header: header::<ColourInfo2>(15, p.adapter, p.target), bits: 0, encoding: 0, depth: 0, mode: 0 };
        if DisplayConfigGetDeviceInfo(&mut v2.header) == 0 {
            return colour_bits(v2.bits);
        }
        let mut v1 = ColourInfo1 { header: header::<ColourInfo1>(9, p.adapter, p.target), bits: 0, encoding: 0, depth: 0 };
        if DisplayConfigGetDeviceInfo(&mut v1.header) == 0 {
            return ((v1.bits & 1 != 0 && v1.bits & 8 == 0).then_some(v1.bits & 2 != 0), None);
        }
    }
    (None, None)
}

fn set_colour(p: &Path_, hdr: bool, on: bool) -> Res<()> {
    let send = |kind: i32| {
        let s = SetColour { header: header::<SetColour>(kind, p.adapter, p.target), on: on as u32 };
        unsafe { DisplayConfigSetDeviceInfo(&s.header) }
    };
    let mut r = send(if hdr { 16 } else { 17 });
    if r != 0 && hdr {
        r = send(10);
    }
    if r == 0 { Ok(()) } else { Err(format!("The screen refused ({r})")) }
}

fn mode(device: &HSTRING, i: ENUM_DISPLAY_SETTINGS_MODE) -> Option<DEVMODEW> {
    let mut m = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    unsafe { EnumDisplaySettingsW(device, i, &mut m) }.as_bool().then_some(m)
}

/// (current rate, every rate at the current resolution)
fn rates(id: &str) -> (u32, Vec<u32>) {
    let dev = HSTRING::from(id);
    let Some(now) = mode(&dev, ENUM_CURRENT_SETTINGS) else { return (0, vec![]) };
    let mut all = BTreeSet::new();
    let mut i = 0;
    while let Some(m) = mode(&dev, ENUM_DISPLAY_SETTINGS_MODE(i)) {
        i += 1;
        let interlaced = unsafe { m.Anonymous2.dmDisplayFlags } & 2 != 0;
        // 0 and 1 mean "the hardware's default".
        if (m.dmPelsWidth, m.dmPelsHeight, m.dmBitsPerPel) == (now.dmPelsWidth, now.dmPelsHeight, now.dmBitsPerPel) && m.dmDisplayFrequency > 1 && !interlaced {
            all.insert(m.dmDisplayFrequency);
        }
    }
    (now.dmDisplayFrequency, all.into_iter().collect())
}

fn set_rate(id: &str, hz: u32) -> Res<()> {
    let (now, all) = rates(id);
    if now == hz {
        return Ok(());
    }
    if !all.contains(&hz) {
        return Err(format!("This screen can't do {hz} Hz here"));
    }
    let dev = HSTRING::from(id);
    let m = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, dmFields: DM_DISPLAYFREQUENCY, dmDisplayFrequency: hz, ..Default::default() };
    unsafe {
        // Ask first: a refused mode must never reach the screen.
        if ChangeDisplaySettingsExW(&dev, Some(&m), None, CDS_TEST, None) != DISP_CHANGE_SUCCESSFUL {
            return Err(format!("The graphics driver refused {hz} Hz"));
        }
        match ChangeDisplaySettingsExW(&dev, Some(&m), None, CDS_UPDATEREGISTRY, None) {
            DISP_CHANGE_SUCCESSFUL => Ok(()),
            r => Err(format!("Windows couldn't switch to {hz} Hz ({})", r.0)),
        }
    }
}

// ---------- colour profiles ----------

/// The name inside an ICC file (its "desc" tag, old or new style).
pub fn icc_name(b: &[u8]) -> Option<String> {
    let n = |i: usize| b.get(i..i + 4).map(|x| u32::from_be_bytes([x[0], x[1], x[2], x[3]]) as usize);
    let at = (0..n(128)?.min(200)).map(|i| 132 + i * 12).find(|&i| b.get(i..i + 4) == Some(b"desc"))?;
    let tag = b.get(n(at + 4)?..)?;
    let m = |i: usize| tag.get(i..i + 4).map(|x| u32::from_be_bytes([x[0], x[1], x[2], x[3]]) as usize);
    let s = match tag.get(..4)? {
        b"desc" => String::from_utf8_lossy(tag.get(12..12usize.checked_add(m(8)?)?)?).into_owned(),
        b"mluc" => {
            let (len, off) = (m(20)?, m(24)?);
            let raw = tag.get(off..off.checked_add(len)?)?;
            String::from_utf16_lossy(&raw.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>())
        }
        _ => return None,
    };
    let s = s.trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string();
    (!s.is_empty()).then_some(s)
}

static PROFILE_NAMES: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn profile_name(file: &str) -> String {
    if let Some(n) = PROFILE_NAMES.lock().ok().and_then(|m| m.get(file).cloned()) {
        return n;
    }
    let dir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let path = Path::new(&dir).join(r"System32\spool\drivers\color").join(file);
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let name = std::fs::read(path).ok().and_then(|b| icc_name(&b)).unwrap_or_else(|| stem.replace('_', " "));
    if let Ok(mut m) = PROFILE_NAMES.lock() {
        m.insert(file.to_string(), name.clone());
    }
    name
}

/// Factory profiles share a prefix ("TPLCD_8BAD_…"): only what differs is worth reading.
pub fn trim_shared(names: &mut [String]) {
    if names.len() < 2 {
        return;
    }
    let first = names[0].clone();
    let mut cut = 0;
    for (i, c) in first.char_indices() {
        let end = i + c.len_utf8();
        if !names.iter().all(|n| n.starts_with(&first[..end])) {
            break;
        }
        // Only at a word's end, so "sRGB"/"scRGB" don't lose their "s".
        if matches!(c, '_' | ' ' | '-') {
            cut = end;
        }
    }
    if cut > 0 && names.iter().all(|n| n.len() > cut) {
        names.iter_mut().for_each(|n| *n = n[cut..].to_string());
    }
}

fn profiles(p: &Path_, hdr: bool) -> (Option<String>, Vec<Profile>) {
    unsafe {
        let Ok(scope) = ColorProfileGetDisplayUserScope(p.adapter, p.source) else { return (None, vec![]) };
        let (mut list, mut n) = (std::ptr::null_mut::<PWSTR>(), 0u32);
        if ColorProfileGetDisplayList(scope, p.adapter, p.source, &mut list, &mut n).is_err() || list.is_null() {
            return (None, vec![]);
        }
        let mut files: Vec<String> = std::slice::from_raw_parts(list, n as usize).iter().filter_map(|s| s.to_string().ok()).collect();
        let _ = LocalFree(Some(HLOCAL(list as *mut _)));
        files.sort_by_key(|f| f.to_lowercase());
        files.dedup();
        let kind = if hdr { CPST_EXTENDED_DISPLAY_COLOR_MODE } else { CPST_STANDARD_DISPLAY_COLOR_MODE };
        let current = ColorProfileGetDisplayDefault(scope, p.adapter, p.source, CPT_ICC, kind).ok().and_then(|s| {
            let t = s.to_string().ok();
            let _ = LocalFree(Some(HLOCAL(s.0 as *mut _)));
            t
        });
        let mut names: Vec<String> = files.iter().map(|f| profile_name(f)).collect();
        trim_shared(&mut names);
        (current, files.into_iter().zip(names).map(|(id, name)| Profile { id, name }).collect())
    }
}

fn set_profile(p: &Path_, file: &str) -> Res<()> {
    if colour(p).0 == Some(true) {
        return Err("Turn HDR off to choose a colour profile".into());
    }
    if !profiles(p, false).1.iter().any(|x| x.id == file) {
        return Err("That profile isn't set up for this screen".into());
    }
    unsafe {
        let scope = ColorProfileGetDisplayUserScope(p.adapter, p.source).map_err(|e| e.message())?;
        ColorProfileSetDisplayDefaultAssociation(scope, &HSTRING::from(file), CPT_ICC, CPST_STANDARD_DISPLAY_COLOR_MODE, p.adapter, p.source).map_err(|e| e.message())
    }
}

fn screens() -> Vec<Screen> {
    let mut out: Vec<Screen> = Vec::new();
    for p in active_paths() {
        let Some(id) = gdi_name(&p) else { continue };
        if out.iter().any(|s| s.id == id) {
            continue; // two screens showing the same picture share its settings
        }
        let (name, built_in) = target_name(&p);
        let (rate, rates) = rates(&id);
        let (hdr, auto_colour) = colour(&p);
        let (profile, profiles) = profiles(&p, hdr == Some(true));
        let name = if built_in { "Built-in display".into() } else if name.is_empty() { "Display".into() } else { name };
        out.push(Screen { id, name, built_in, rate, rates, hdr, auto_colour, profile, profiles });
    }
    out.sort_by_key(|s| !s.built_in);
    out
}

/// `what`: "rate" (Hz), "hdr" or "auto-colour" ("on"/"off"), "profile" (its file).
pub fn set_screen(id: &str, what: &str, value: &str) -> Res<()> {
    let p = active_paths().into_iter().find(|p| gdi_name(p).as_deref() == Some(id)).ok_or("That screen isn't connected any more")?;
    match what {
        "rate" => set_rate(id, value.parse().map_err(|_| "Not a refresh rate")?),
        "hdr" => set_colour(&p, true, value == "on"),
        "auto-colour" => set_colour(&p, false, value == "on"),
        "profile" => set_profile(&p, value),
        _ => Err("Unknown display setting".into()),
    }
}

// ---------- power mode ----------

const BALANCED_PLAN: GUID = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
const MODES: [(&str, GUID); 3] = [
    ("efficient", GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a)),
    ("balanced", GUID::from_u128(0)),
    ("performance", GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238)),
];

pub fn mode_name(g: &GUID) -> &'static str {
    MODES.iter().find(|m| m.1 == *g).map_or("balanced", |m| m.0)
}

fn power_mode() -> Option<String> {
    windows_core::link!("powrprof.dll" "system" fn PowerGetActualOverlayScheme(mode: *mut GUID) -> u32);
    unsafe {
        let mut plan: *mut GUID = std::ptr::null_mut();
        if PowerGetActiveScheme(None, &mut plan).is_err() || plan.is_null() {
            return None;
        }
        // Only the Balanced plan has modes; Windows hides the choice for the others too.
        let balanced = *plan == BALANCED_PLAN;
        let _ = LocalFree(Some(HLOCAL(plan as *mut _)));
        let mut g = GUID::zeroed();
        (balanced && PowerGetActualOverlayScheme(&mut g) == 0).then(|| mode_name(&g).to_string())
    }
}

fn set_power_mode(name: &str) -> Res<()> {
    windows_core::link!("powrprof.dll" "system" fn PowerSetActiveOverlayScheme(mode: GUID) -> u32);
    let g = MODES.iter().find(|m| m.0 == name).ok_or("Unknown power mode")?.1;
    match unsafe { PowerSetActiveOverlayScheme(g) } {
        0 => Ok(()),
        r => Err(format!("Windows refused that power mode ({r})")),
    }
}

// ---------- mobile hotspot ----------

fn tethering() -> windows::core::Result<Option<NetworkOperatorTetheringManager>> {
    let Ok(net) = NetworkInformation::GetInternetConnectionProfile() else { return Ok(None) };
    if NetworkOperatorTetheringManager::GetTetheringCapabilityFromConnectionProfile(&net)? != TetheringCapability::Enabled {
        return Ok(None);
    }
    NetworkOperatorTetheringManager::CreateFromConnectionProfile(&net).map(Some)
}

fn hotspot() -> Option<bool> {
    let m = tethering().ok()??;
    Some(m.TetheringOperationalState().ok()? == TetheringOperationalState::On)
}

fn set_hotspot(on: bool) -> Res<()> {
    let m = tethering().map_err(|e| e.message())?.ok_or("The hotspot needs an internet connection to share")?;
    let r = if on { m.StartTetheringAsync() } else { m.StopTetheringAsync() }.and_then(|op| op.join()).map_err(|e| e.message())?;
    match r.Status().map_err(|e| e.message())? {
        TetheringOperationStatus::Success => Ok(()),
        TetheringOperationStatus::WiFiDeviceOff => Err("Turn Wi-Fi on first".into()),
        _ => Err("Windows couldn't switch the hotspot".into()),
    }
}

// ---------- the smaller ones ----------

const PERSONALIZE: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");

fn dark() -> bool {
    let (mut v, mut n) = (1u32, 4u32);
    unsafe {
        let _ = RegGetValueW(HKEY_CURRENT_USER, PERSONALIZE, w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut v as *mut _ as *mut _), Some(&mut n));
    }
    v == 0
}

fn set_dark(on: bool) -> Res<()> {
    let v = !on as u32;
    unsafe {
        for name in [w!("AppsUseLightTheme"), w!("SystemUsesLightTheme")] {
            RegSetKeyValueW(HKEY_CURRENT_USER, PERSONALIZE, name, REG_DWORD.0, Some(&v as *const _ as *const _), 4).ok().map_err(|e| e.message())?;
        }
        // Open apps repaint when they hear this.
        let what = w!("ImmersiveColorSet");
        let _ = SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(what.0 as isize), SMTO_ABORTIFHUNG, 200, None);
    }
    Ok(())
}

fn system32(file: &str) -> std::path::PathBuf {
    Path::new(&std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join("System32").join(file)
}

fn captions_window() -> Option<HWND> {
    unsafe { FindWindowW(w!("LiveCaptionsDesktopWindow"), PCWSTR::null()) }.ok().filter(|h| !h.is_invalid())
}

fn set_captions(on: bool) -> Res<()> {
    match (on, captions_window()) {
        (true, None) => {
            let exe = system32("LiveCaptions.exe").to_string_lossy().into_owned();
            if shell::run(move || shell::launch(&exe)).unwrap_or(false) { Ok(()) } else { Err("Live captions didn't start".into()) }
        }
        (false, Some(h)) => unsafe { PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)) }.map_err(|e| e.message()),
        _ => Ok(()),
    }
}

fn keyboard() -> Option<String> {
    unsafe {
        if GetKeyboardLayoutList(None) < 2 {
            return None;
        }
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let lang = GetKeyboardLayout(thread).0 as usize as u32 & 0xffff;
        let mut buf = [0u16; 85];
        let n = LCIDToLocaleName(lang, Some(&mut buf), 0);
        (n > 1).then(|| text(&buf))
    }
}

/// Any VPN set up in Windows (its phone book has one [section] per connection).
fn has_vpn() -> bool {
    let book = r"Microsoft\Network\Connections\Pbk\rasphone.pbk";
    [dirs::data_dir(), std::env::var_os("ProgramData").map(Into::into)]
        .into_iter()
        .flatten()
        .any(|d| std::fs::read(d.join(book)).is_ok_and(|b| b.starts_with(b"[") || b.windows(2).any(|w| w == b"\n[")))
}

/// Windows Studio Effects comes as a driver component on PCs with an NPU.
fn has_camera_effects() -> bool {
    const CLASS: &str = r"SYSTEM\CurrentControlSet\Control\Class\{5c4c3332-344d-483c-8739-259e934c9cc8}";
    (0..400).any(|i| {
        let mut buf = [0u16; 128];
        let mut n = size_of_val(&buf) as u32;
        let key = HSTRING::from(format!(r"{CLASS}\{i:04}"));
        unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, &key, w!("DriverDesc"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut n)) }.is_ok()
            && text(&buf).contains("Studio Effects")
    })
}

/// Tablets and 2-in-1s only: everything else reports "no sensor" or "not supported".
fn has_rotation() -> bool {
    let mut s = AR_STATE(0);
    unsafe { GetAutoRotationState(&mut s) }.as_bool() && s.0 & (0x10 | 0x20) == 0
}

/// Control apps worth a button, by how their Start-menu name begins.
const MAKER_APPS: [&str; 36] = [
    "lenovo vantage", "lenovo legion", "legion zone", "legion space", "thinkpad", "myasus", "armoury crate", "screenxpert", "proart creator hub", "myhp", "hp command center",
    "omen gaming hub", "hp audio", "mydell", "my dell", "dell power manager", "dell optimizer", "dell display", "alienware command", "acersense", "predatorsense", "nitrosense", "msi center",
    "samsung settings", "galaxy book", "surface", "lg control", "dolby access", "dolby atmos", "dts ", "realtek audio", "nvidia app", "amd software", "intel® graphics", "intel® arc", "x-rite",
];

pub fn maker_apps(all: Vec<shell::AppEntry>) -> Vec<shell::AppEntry> {
    let rank = |a: &shell::AppEntry| {
        let n = a.name.to_lowercase();
        MAKER_APPS.iter().position(|m| n.starts_with(m))
    };
    let mut v: Vec<_> = all.into_iter().filter_map(|a| rank(&a).map(|r| (r, a))).collect();
    v.sort_by_key(|(r, _)| *r);
    v.into_iter().map(|(_, a)| a).take(5).collect()
}

/// The tiles that aren't about one screen. `value` is "on"/"off" or a mode's name.
pub fn set(what: &str, value: &str) -> Res<()> {
    let on = value == "on";
    match what {
        "power" => set_power_mode(value),
        "hotspot" => set_hotspot(on),
        "dark" => set_dark(on),
        "captions" => set_captions(on),
        // Windows' own pickers: it keeps no public way to do these silently.
        "project" | "cast" | "keyboard" => shell::shell_action(what).then_some(()).ok_or("That didn't open".into()),
        _ => Err("Unknown setting".into()),
    }
}

/// Everything as it is now, on top of what never changes (`fixed`).
fn read(fixed: &Panels) -> Panels {
    Panels {
        screens: screens(),
        power_mode: power_mode(),
        hotspot: hotspot(),
        cast: wifi::now().present,
        vpn: has_vpn(),
        rotation: has_rotation(),
        dark: dark(),
        captions: system32("LiveCaptions.exe").exists().then(|| captions_window().is_some()),
        keyboard: keyboard(),
        ..fixed.clone()
    }
}

pub fn spawn(app: AppHandle) {
    std::thread::Builder::new()
        .name("ledge-panels".into())
        .spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            // These don't change while Ledge runs (an app installed later shows after a restart).
            let mut fixed = Panels { camera_effects: has_camera_effects(), ..Default::default() };
            hub::publish(&app, "panels", &read(&fixed));
            fixed.apps = maker_apps(shell::apps_cached());
            loop {
                hub::publish(&app, "panels", &read(&fixed));
                hub::rest(Duration::from_secs(if appbar::on_screen() { 20 } else { 120 }));
            }
        })
        .expect("spawn panels");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_hdr_and_colour_management_bits() {
        // Captured from a Lenovo OLED: both supported, both off.
        assert_eq!(colour_bits(0x51), (Some(false), Some(false)));
        assert_eq!(colour_bits(0x71), (Some(true), Some(false)));
        assert_eq!(colour_bits(0xd1), (Some(false), Some(true)));
        assert_eq!(colour_bits(0x01), (None, None), "an ordinary screen has neither switch");
        assert_eq!(colour_bits(0x59), (None, None), "blocked by policy");
    }

    #[test]
    fn names_colour_profiles() {
        let mut v2 = vec![0u8; 128];
        v2.extend(1u32.to_be_bytes());
        v2.extend(b"desc");
        v2.extend(144u32.to_be_bytes());
        v2.extend(30u32.to_be_bytes());
        v2.extend(b"desc\0\0\0\0");
        v2.extend(5u32.to_be_bytes());
        v2.extend(b"sRGB\0");
        assert_eq!(icc_name(&v2).as_deref(), Some("sRGB"));
        let mut v4 = v2[..144].to_vec();
        v4.extend(b"mluc\0\0\0\0");
        for n in [1u32, 12, 0x656e5553, 4, 28] {
            v4.extend(n.to_be_bytes());
        }
        v4.extend([0, b'P', 0, b'3']);
        assert_eq!(icc_name(&v4).as_deref(), Some("P3"));
        // Broken files are named after themselves, never a crash.
        for n in 0..v4.len() {
            let _ = icc_name(&v4[..n]);
        }
        assert_eq!(icc_name(&v2[..150]), None);

        let mut n: Vec<String> = ["TPLCD_8BAD_AdobeRGB", "TPLCD_8BAD_sRGB"].map(String::from).to_vec();
        trim_shared(&mut n);
        assert_eq!(n, ["AdobeRGB", "sRGB"]);
        let mut n: Vec<String> = ["sRGB", "scRGB"].map(String::from).to_vec();
        trim_shared(&mut n);
        assert_eq!(n, ["sRGB", "scRGB"]);
    }

    #[test]
    fn finds_the_makers_apps() {
        let app = |n: &str| shell::AppEntry { name: n.into(), id: n.into() };
        let found = maker_apps(["AMD Software", "Chrome", "Lenovo Vantage", "Dolby Access", "Lenovo Now", "NVIDIA App"].map(app).to_vec());
        assert_eq!(found.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Lenovo Vantage", "Dolby Access", "NVIDIA App", "AMD Software"]);
        assert!(maker_apps(vec![app("Chrome")]).is_empty());
    }

    #[test]
    fn unknown_power_overlays_read_as_balanced() {
        assert_eq!(mode_name(&MODES[2].1), "performance");
        assert_eq!(mode_name(&GUID::from_u128(7)), "balanced");
    }

    /// Read-only: `cargo test --lib live_panels -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_panels() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let fixed = Panels { camera_effects: has_camera_effects(), apps: maker_apps(shell::apps_cached()), ..Default::default() };
        println!("{:#?}", read(&fixed));
    }

    /// Asks for exactly what's already set, so nothing on screen changes.
    #[test]
    #[ignore]
    fn live_panels_accept_their_own_values() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        for p in active_paths() {
            let (hdr, wcg) = colour(&p);
            if let Some(on) = hdr {
                println!("hdr {on}: {:?}", set_colour(&p, true, on));
            }
            if let Some(on) = wcg {
                println!("auto colour {on}: {:?}", set_colour(&p, false, on));
            }
            if let (Some(cur), _) = profiles(&p, false) {
                println!("profile {cur}: {:?}", set_profile(&p, &cur));
            }
        }
        if let Some(m) = power_mode() {
            println!("power {m}: {:?}", set_power_mode(&m));
        }
    }
}
