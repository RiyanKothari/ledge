//! The battery panel's own numbers and settings: power in or out, time left,
//! health, how far to charge, and what Windows does on battery.
//!
//! The charge limit lives in the laptop, not in Windows, and every maker does
//! it differently. Ledge sets it only where that is known and answers back:
//! Lenovo's IdeaPad, Yoga and Legion laptops, through Lenovo's own power
//! driver, which needs no admin rights (the same modes as Lenovo Vantage;
//! codes as documented in Linux's ideapad-laptop driver). Everywhere else
//! `charge` is None and the panel points to the maker's app.
//! Published on the "battery" channel, on PCs that have a battery.

use crate::{appbar, controls, hub};
use serde::Serialize;
use std::time::Duration;
use tauri::AppHandle;
use windows::Devices::Power::Battery;
use windows::System::Power::BatteryStatus;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_READ_DATA, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_DATA, OPEN_EXISTING};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Power::{PowerGetActiveScheme, PowerReadDCValueIndex, PowerSetActiveScheme, PowerWriteDCValueIndex};
use windows::Win32::System::Registry::*;
use windows::core::{GUID, HSTRING, w};

type Res<T> = Result<T, String>;

#[derive(Serialize, Clone, PartialEq, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Power {
    /// "charging" | "discharging" | "idle" (plugged in, not charging)
    pub status: String,
    /// Watts going in or out.
    pub watts: Option<f64>,
    /// Minutes until full, or until empty.
    pub minutes: Option<u32>,
    /// What a full charge holds now, as a share of when it was new.
    pub health: Option<u32>,
    /// "full" | "limit" | "rapid"; None when Ledge can't set it on this laptop.
    pub charge: Option<String>,
    pub can_rapid: bool,
    /// Energy saver turns on by itself at this level; 0 = never.
    pub saver_at: Option<u32>,
    /// On battery, in minutes; 0 = never.
    pub screen_off: Option<u32>,
    pub sleep: Option<u32>,
}

/// Minutes until full or empty. None when the rate is too small to say.
fn minutes(rate_mw: i32, left_mwh: i32, full_mwh: i32) -> Option<u32> {
    if rate_mw.abs() < 500 {
        return None;
    }
    let to_go = if rate_mw > 0 { full_mwh - left_mwh } else { left_mwh };
    let m = to_go.max(0) as i64 * 60 / rate_mw.unsigned_abs() as i64;
    (m > 0 && m < 48 * 60).then_some(m as u32)
}

fn report() -> Option<Power> {
    let r = Battery::AggregateBattery().ok()?.GetReport().ok()?;
    let status = match r.Status().ok()? {
        BatteryStatus::NotPresent => return None,
        BatteryStatus::Discharging => "discharging",
        BatteryStatus::Charging => "charging",
        _ => "idle",
    };
    let get = |v: windows::core::Result<windows::Foundation::IReference<i32>>| v.and_then(|v| v.Value()).ok();
    let rate = get(r.ChargeRateInMilliwatts());
    let left = get(r.RemainingCapacityInMilliwattHours());
    let full = get(r.FullChargeCapacityInMilliwattHours());
    let design = get(r.DesignCapacityInMilliwattHours());
    Some(Power {
        status: status.into(),
        watts: rate.filter(|r| *r != 0).map(|r| (r.abs() as f64 / 100.0).round() / 10.0),
        minutes: rate.zip(left).zip(full).and_then(|((r, l), f)| minutes(r, l, f)),
        health: full.zip(design).filter(|(f, d)| *f > 0 && *d > 0).map(|(f, d)| ((f as f64 / d as f64 * 100.0).round() as u32).min(100)),
        ..Default::default()
    })
}

// ---------- charge limit: Lenovo ----------

const CHARGE_MODE: u32 = 0x831020F8;
const ASK: u32 = 0xFF;
const RAPID_ON: u32 = 1 << 2;
const LIMIT_ON: u32 = 1 << 5;
const RAPID_SUPPORTED: u32 = 1 << 17;

struct Lenovo(HANDLE);

impl Drop for Lenovo {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

impl Lenovo {
    fn open() -> Option<Self> {
        let access = (FILE_READ_DATA | FILE_WRITE_DATA).0;
        unsafe { CreateFileW(w!(r"\\.\EnergyDrv"), access, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None) }.ok().map(Self)
    }

    /// The driver's answer. Orders are taken without one, so only a question may insist on it.
    fn ask(&self) -> Option<u32> {
        self.send(ASK).filter(|(n, _)| *n == 4).map(|(_, bits)| bits)
    }

    /// (bytes answered, the answer); None when the driver refuses.
    fn send(&self, code: u32) -> Option<(u32, u32)> {
        let (mut out, mut n) = (0u32, 0u32);
        unsafe { DeviceIoControl(self.0, CHARGE_MODE, Some(&code as *const _ as *const _), 4, Some(&mut out as *mut _ as *mut _), 4, Some(&mut n), None) }.ok()?;
        Some((n, out))
    }
}

/// (mode, whether rapid charge exists). An all-zero answer means "not on this laptop".
fn charge_mode(bits: u32) -> Option<(&'static str, bool)> {
    let mode = if bits & LIMIT_ON != 0 { "limit" } else if bits & RAPID_ON != 0 { "rapid" } else { "full" };
    (bits != 0).then_some((mode, bits & RAPID_SUPPORTED != 0))
}

/// The codes that take the laptop from `bits` to `want`: one mode off before the other goes on.
fn charge_codes(bits: u32, want: &str) -> Vec<u32> {
    let mut v = Vec::new();
    if want != "limit" && bits & LIMIT_ON != 0 {
        v.push(5);
    }
    if want != "rapid" && bits & RAPID_ON != 0 {
        v.push(8);
    }
    match want {
        "limit" if bits & LIMIT_ON == 0 => v.push(3),
        "rapid" if bits & RAPID_ON == 0 => v.push(7),
        _ => {}
    }
    v
}

fn set_charge(want: &str) -> Res<()> {
    let drv = Lenovo::open().ok_or("This laptop doesn't let Ledge set a charge limit")?;
    let bits = drv.ask().ok_or("The laptop didn't answer")?;
    let (_, can_rapid) = charge_mode(bits).ok_or("This laptop has no charge limit")?;
    if !matches!(want, "full" | "limit" | "rapid") || (want == "rapid" && !can_rapid) {
        return Err("This laptop doesn't have that charging mode".into());
    }
    for code in charge_codes(bits, want) {
        drv.send(code).ok_or("The laptop refused")?;
    }
    // It takes a moment; only call it done when the laptop says so itself.
    for _ in 0..20 {
        if drv.ask().and_then(charge_mode).is_some_and(|(m, _)| m == want) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err("The laptop kept its old charging mode".into())
}

/// Lenovo Vantage remembers the mode here and would put its own back at the
/// next sign-in. Written only where Vantage already keeps it.
fn tell_vantage(mode: &str) {
    let key = w!(r"Software\Lenovo\VantageService\AddinData\IdeaNotebookAddin");
    let name = w!("BatteryChargeMode");
    let value = HSTRING::from(match mode {
        "limit" => "Storage",
        "rapid" => "Quick",
        _ => "Normal",
    });
    unsafe {
        if RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND, None, None, None).is_ok() {
            let bytes = (value.len() as u32 + 1) * 2;
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, key, name, REG_EXPAND_SZ.0, Some(value.as_ptr() as *const _), bytes);
        }
    }
}

// ---------- Windows' own "on battery" settings ----------

const VIDEO: GUID = GUID::from_u128(0x7516b95f_f776_4464_8c53_06167f40cc99);
const SCREEN_OFF: GUID = GUID::from_u128(0x3c0bc021_c8a8_4e07_a973_6b14cbcb2b7e);
const SLEEP: GUID = GUID::from_u128(0x238c9fa8_0aad_41ed_83f4_97be242c8f20);
const SLEEP_AFTER: GUID = GUID::from_u128(0x29f6c1db_86da_48c5_9fdb_f2b67b1f44da);

fn with_plan<T>(f: impl FnOnce(*const GUID) -> Option<T>) -> Option<T> {
    unsafe {
        let mut plan: *mut GUID = std::ptr::null_mut();
        if PowerGetActiveScheme(None, &mut plan).is_err() || plan.is_null() {
            return None;
        }
        let out = f(plan);
        let _ = LocalFree(Some(HLOCAL(plan as *mut _)));
        out
    }
}

/// Minutes; Windows keeps seconds.
fn after(group: &GUID, setting: &GUID) -> Option<u32> {
    with_plan(|p| {
        let mut v = 0u32;
        (unsafe { PowerReadDCValueIndex(None, Some(p), Some(group), Some(setting), &mut v) } == 0).then_some(v.div_ceil(60))
    })
}

fn set_after(group: &GUID, setting: &GUID, minutes: u32) -> Res<()> {
    with_plan(|p| unsafe {
        let r = PowerWriteDCValueIndex(None, p, Some(group), Some(setting), minutes.min(600) * 60);
        (r == 0 && PowerSetActiveScheme(None, Some(p)).is_ok()).then_some(())
    })
    .ok_or("Windows didn't accept that".into())
}

/// `what`: "charge" (a mode), "saver-at" (percent), "screen-off" or "sleep" (minutes, 0 = never).
pub fn set(what: &str, value: &str) -> Res<()> {
    let n = || value.parse::<u32>().map_err(|_| "Not a number".to_string());
    match what {
        "charge" => set_charge(value).inspect(|_| tell_vantage(value)),
        "saver-at" => controls::set_saver_at(n()?),
        "screen-off" => set_after(&VIDEO, &SCREEN_OFF, n()?),
        "sleep" => set_after(&SLEEP, &SLEEP_AFTER, n()?),
        _ => Err("Unknown battery setting".into()),
    }
}

fn read() -> Option<Power> {
    let mode = Lenovo::open().and_then(|d| d.ask()).and_then(charge_mode);
    Some(Power {
        charge: mode.map(|m| m.0.to_string()),
        can_rapid: mode.is_some_and(|m| m.1),
        saver_at: controls::saver_at(),
        screen_off: after(&VIDEO, &SCREEN_OFF),
        sleep: after(&SLEEP, &SLEEP_AFTER),
        ..report()?
    })
}

pub fn spawn(app: AppHandle) {
    std::thread::Builder::new()
        .name("ledge-battery".into())
        .spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            loop {
                if let Some(p) = read() {
                    hub::publish(&app, "battery", &p);
                }
                hub::rest(Duration::from_secs(if appbar::on_screen() { 10 } else { 120 }));
            }
        })
        .expect("spawn battery");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_lenovo_charge_modes() {
        // Captured from an IdeaPad Pro 5 with rapid charge on.
        assert_eq!(charge_mode(0x10860204), Some(("rapid", true)));
        assert_eq!(charge_mode(0x10860220), Some(("limit", true)));
        assert_eq!(charge_mode(0x10860200), Some(("full", true)));
        assert_eq!(charge_mode(0x10840200), Some(("full", false)));
        assert_eq!(charge_mode(0), None);
    }

    #[test]
    fn leaves_one_mode_before_entering_another() {
        assert_eq!(charge_codes(RAPID_ON, "limit"), [8, 3]);
        assert_eq!(charge_codes(LIMIT_ON, "rapid"), [5, 7]);
        assert_eq!(charge_codes(LIMIT_ON, "full"), [5]);
        assert_eq!(charge_codes(RAPID_ON, "full"), [8]);
        assert_eq!(charge_codes(0, "limit"), [3]);
        assert!(charge_codes(LIMIT_ON, "limit").is_empty() && charge_codes(0, "full").is_empty());
    }

    #[test]
    fn works_out_the_time_left() {
        assert_eq!(minutes(-10_000, 50_000, 80_000), Some(300));
        assert_eq!(minutes(60_000, 50_000, 80_000), Some(30));
        assert_eq!(minutes(0, 50_000, 80_000), None);
        assert_eq!(minutes(-600, 80_000, 80_000), None, "days: Windows is only guessing");
    }

    /// Read-only: `cargo test --lib live_battery_reading -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_battery_reading() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        println!("{:#?}", read());
    }

    /// Goes through every charging mode and back to the one it found, then
    /// writes Windows' settings back unchanged.
    #[test]
    #[ignore]
    fn live_battery_modes_round_trip() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let was = read().unwrap();
        if let Some(mode) = &was.charge {
            let tried: Vec<_> = ["limit", "rapid", "full", "limit"].iter().map(|m| (*m, set_charge(m))).collect();
            let back = set_charge(mode);
            println!("{tried:?}; back to {mode}: {back:?}");
            assert!(back.is_ok() && tried.iter().all(|t| t.1.is_ok()));
        }
        set("screen-off", &was.screen_off.unwrap().to_string()).unwrap();
        set("sleep", &was.sleep.unwrap().to_string()).unwrap();
        set("saver-at", &was.saver_at.unwrap().to_string()).unwrap();
        let now = read().unwrap();
        assert_eq!((now.charge, now.saver_at, now.screen_off, now.sleep), (was.charge, was.saver_at, was.screen_off, was.sleep));
    }
}
