//! Volume and screen brightness, fast.
//!
//! The volume control of the current speakers is opened once and kept, and
//! Windows tells us when the volume or the speakers change, so nothing here
//! polls. Brightness goes straight to the panel driver (well under 1 ms a
//! step) while you drag; WMI, which takes 100 ms or more, is only used once at
//! the end so Windows remembers the level, or where the driver has no such
//! control. A drag's backlog collapses to its latest value.

use crate::{controls, hub};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, PROPERTYKEY};
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl,
    MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::IO::DeviceIoControl;
use windows::core::{PCWSTR, w};

pub use crate::system::Volume;

enum Msg {
    Volume(f32),
    ToggleMute,
    Brightness(u8),
    /// The default speakers changed: open the new ones.
    Speakers,
}

static TX: Mutex<Option<Sender<Msg>>> = Mutex::new(None);
static NOW: Mutex<Option<Volume>> = Mutex::new(None);

fn send(m: Msg) {
    if let Some(tx) = TX.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = tx.send(m);
    }
}

pub fn set_volume(level: f32) {
    send(Msg::Volume(level.clamp(0.0, 1.0)));
}

pub fn toggle_mute() {
    send(Msg::ToggleMute);
}

pub fn set_brightness(pct: u8) {
    send(Msg::Brightness(pct.min(100)));
}

/// The current volume, kept up to date by Windows' own notifications.
pub fn volume() -> Option<Volume> {
    NOW.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn publish_volume(v: Volume) {
    *NOW.lock().unwrap_or_else(|e| e.into_inner()) = Some(v.clone());
    if let Some(app) = crate::APP.get() {
        hub::publish(app, "volume", &v);
    }
}

pub fn publish_brightness(pct: u8) {
    if let Some(app) = crate::APP.get() {
        hub::publish(app, "brightness", &pct);
    }
}

#[windows_core::implement(IAudioEndpointVolumeCallback)]
struct OnVolume;

impl IAudioEndpointVolumeCallback_Impl for OnVolume_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        if let Some(d) = unsafe { data.as_ref() } {
            publish_volume(Volume { level: d.fMasterVolume, muted: d.bMuted.as_bool() });
        }
        Ok(())
    }
}

#[windows_core::implement(IMMNotificationClient)]
struct OnSpeakers;

impl IMMNotificationClient_Impl for OnSpeakers_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> windows::core::Result<()> {
        if flow == eRender && role == eConsole {
            send(Msg::Speakers);
            hub::wake(); // the output list shows the new one
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

fn open_speakers(e: &IMMDeviceEnumerator, cb: &IAudioEndpointVolumeCallback) -> Option<IAudioEndpointVolume> {
    unsafe {
        let v: IAudioEndpointVolume = e.GetDefaultAudioEndpoint(eRender, eConsole).ok()?.Activate(CLSCTX_ALL, None).ok()?;
        let _ = v.RegisterControlChangeNotify(cb);
        publish_volume(Volume { level: v.GetMasterVolumeLevelScalar().ok()?, muted: v.GetMute().ok()?.as_bool() });
        Some(v)
    }
}

fn apply_volume(v: &IAudioEndpointVolume, level: f32) -> windows::core::Result<()> {
    unsafe {
        v.SetMasterVolumeLevelScalar(level, std::ptr::null())?;
        if level > 0.0 && v.GetMute()?.as_bool() {
            v.SetMute(false, std::ptr::null())?;
        }
        Ok(())
    }
}

// ---------- brightness through the panel driver ----------

const QUERY_BRIGHTNESS: u32 = 0x230498; // IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS
const SET_BRIGHTNESS: u32 = 0x23049C; // IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS

/// The built-in panel (absent on desktops and with some drivers).
struct Panel(HANDLE);

impl Panel {
    fn open() -> Option<Self> {
        unsafe {
            CreateFileW(
                w!(r"\\.\LCD"),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
            .ok()
            .map(Panel)
        }
    }

    fn get(&self) -> Option<u8> {
        // DISPLAY_BRIGHTNESS: which power source is active (1 = mains, 2 = battery), then each one's level.
        let mut b = [0u8; 3];
        let mut n = 0u32;
        unsafe { DeviceIoControl(self.0, QUERY_BRIGHTNESS, None, 0, Some(b.as_mut_ptr() as *mut _), 3, Some(&mut n), None).ok()? };
        (n == 3).then(|| active_level(b))
    }

    fn set(&self, pct: u8) -> bool {
        let b = [3u8, pct, pct]; // both power sources
        let mut n = 0u32;
        unsafe { DeviceIoControl(self.0, SET_BRIGHTNESS, Some(b.as_ptr() as *const _), 3, None, 0, Some(&mut n), None).is_ok() }
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn active_level(b: [u8; 3]) -> u8 {
    (if b[0] == 2 { b[2] } else { b[1] }).min(100)
}

/// The panel's brightness, read from its driver (None: ask WMI instead).
pub fn panel_brightness() -> Option<u8> {
    Panel::open()?.get()
}

/// The newest brightness asked for, so a slower WMI write never lands after a newer one.
static BRIGHT_SEQ: AtomicU64 = AtomicU64::new(0);

/// Tells Windows the level through WMI, off this thread.
fn remember_brightness(pct: u8) {
    let seq = BRIGHT_SEQ.load(Ordering::SeqCst);
    std::thread::spawn(move || {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        if BRIGHT_SEQ.load(Ordering::SeqCst) == seq {
            let _ = controls::set_brightness(pct);
        }
    });
}

// ---------- the worker ----------

/// What a backlog of messages comes down to: the last level of each, and whether mute flips.
#[derive(Default, PartialEq, Debug)]
struct Batch {
    volume: Option<f32>,
    flip: bool,
    bright: Option<u8>,
    speakers: bool,
}

impl Batch {
    fn add(&mut self, m: Msg) {
        match m {
            Msg::Volume(v) => self.volume = Some(v),
            Msg::ToggleMute => self.flip = !self.flip,
            Msg::Brightness(b) => self.bright = Some(b),
            Msg::Speakers => self.speakers = true,
        }
    }
}

pub fn spawn() {
    let (tx, rx) = channel();
    *TX.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    std::thread::Builder::new().name("ledge-levels".into()).spawn(move || run(rx)).expect("spawn levels");
}

fn run(rx: Receiver<Msg>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let on_volume: IAudioEndpointVolumeCallback = OnVolume.into();
    let on_speakers: IMMNotificationClient = OnSpeakers.into();
    let devices: Option<IMMDeviceEnumerator> = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok() };
    if let Some(e) = &devices {
        unsafe {
            let _ = e.RegisterEndpointNotificationCallback(&on_speakers);
        }
    }
    let reopen = || devices.as_ref().and_then(|e| open_speakers(e, &on_volume));
    let mut speakers = reopen();
    let mut panel: Option<Panel> = None;
    // A brightness level the panel shows but Windows hasn't been told about yet.
    let mut unsaved: Option<u8> = None;
    loop {
        let first = if unsaved.is_some() {
            match rx.recv_timeout(Duration::from_millis(350)) {
                Ok(m) => m,
                Err(RecvTimeoutError::Timeout) => {
                    if let Some(p) = unsaved.take() {
                        remember_brightness(p);
                    }
                    panel = None; // don't keep the driver open between drags
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            let Ok(m) = rx.recv() else { return };
            m
        };
        let mut b = Batch::default();
        b.add(first);
        while let Ok(m) = rx.try_recv() {
            b.add(m);
        }
        if b.speakers {
            if let Some(old) = speakers.take() {
                unsafe {
                    let _ = old.UnregisterControlChangeNotify(&on_volume);
                }
            }
            speakers = reopen();
        }
        if let Some(level) = b.volume {
            let ok = speakers.as_ref().is_some_and(|v| apply_volume(v, level).is_ok());
            if !ok {
                speakers = reopen();
                if let Some(v) = &speakers {
                    let _ = apply_volume(v, level);
                }
            }
        }
        if b.flip {
            if let Some(v) = &speakers {
                unsafe {
                    if let Ok(m) = v.GetMute() {
                        let _ = v.SetMute(!m.as_bool(), std::ptr::null());
                    }
                }
            }
        }
        if let Some(pct) = b.bright {
            BRIGHT_SEQ.fetch_add(1, Ordering::SeqCst);
            if panel.is_none() {
                panel = Panel::open();
            }
            if panel.as_ref().is_some_and(|p| p.set(pct)) {
                unsaved = Some(pct);
            } else {
                panel = None;
                remember_brightness(pct); // WMI is the only way on this PC
            }
            publish_brightness(pct);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_collapses_to_its_last_value() {
        let mut b = Batch::default();
        for v in [0.1, 0.2, 0.35] {
            b.add(Msg::Volume(v));
        }
        for p in [10, 90, 42] {
            b.add(Msg::Brightness(p));
        }
        assert_eq!(b, Batch { volume: Some(0.35), bright: Some(42), ..Default::default() });
        b.add(Msg::ToggleMute);
        assert!(b.flip);
        b.add(Msg::ToggleMute);
        assert!(!b.flip, "two presses cancel out");
    }

    #[test]
    fn reads_the_level_of_the_power_source_in_use() {
        assert_eq!(active_level([1, 70, 30]), 70);
        assert_eq!(active_level([2, 70, 30]), 30);
        assert_eq!(active_level([2, 70, 255]), 100);
    }

    /// Times real steps, then puts brightness back. `cargo test --lib live_panel -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_panel_speed() {
        let p = Panel::open().expect("panel");
        let was = p.get().expect("read");
        let near = if was > 5 { was - 1 } else { was + 1 };
        let t = std::time::Instant::now();
        for i in 0..20 {
            assert!(p.set(if i % 2 == 0 { near } else { was }));
        }
        let took = t.elapsed();
        // After a burst the panel takes up to ~30 ms to report where it settled.
        std::thread::sleep(Duration::from_millis(200));
        println!("20 steps in {took:?}; level {was} -> {:?}", p.get());
        assert_eq!(p.get(), Some(was));
    }
}
