//! Quiet while you talk to Ledge: music and videos pause, anything else making
//! sound is muted, and other apps' microphones hear silence, so only you end up
//! in the request. When Ledge is done, everything it touched goes back.
//!
//! Windows remembers an app's mute, even after a restart. What Ledge muted is
//! therefore written down first, and put right at the next start if Ledge was
//! closed halfway.

use crate::{config, media, voice};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, DEVICE_STATE_ACTIVE, EDataFlow, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, eCapture,
    eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
use windows::core::Interface;

/// Never longer than this, whatever happens.
const LONGEST: Duration = Duration::from_secs(90);

static HOLDING: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

/// One app's sound (or microphone) on one device.
struct Sound {
    id: String,
    pid: u32,
    active: bool,
    system: bool,
    volume: ISimpleAudioVolume,
}

fn sounds(flow: EDataFlow) -> windows::core::Result<Vec<Sound>> {
    let mut all = Vec::new();
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = en.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        for d in 0..devices.GetCount()? {
            // A device that just went away shouldn't stop the others.
            let Ok(list) = devices.Item(d).and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)).and_then(|m| m.GetSessionEnumerator()) else { continue };
            for i in 0..list.GetCount().unwrap_or(0) {
                let one = || -> windows::core::Result<Sound> {
                    let c: IAudioSessionControl2 = list.GetSession(i)?.cast()?;
                    let p = c.GetSessionIdentifier()?;
                    let id = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    Ok(Sound {
                        id,
                        pid: c.GetProcessId().unwrap_or(0),
                        active: c.GetState()? == AudioSessionStateActive,
                        system: c.IsSystemSoundsSession().0 == 0,
                        volume: c.cast()?,
                    })
                };
                all.extend(one());
            }
        }
    }
    Ok(all)
}

fn everything() -> Vec<Sound> {
    let mut all = sounds(eRender).unwrap_or_default();
    all.extend(sounds(eCapture).unwrap_or_default());
    all
}

fn muted(s: &Sound) -> bool {
    unsafe { s.volume.GetMute().is_ok_and(|m| m.as_bool()) }
}

fn mute(s: &Sound, on: bool) -> bool {
    unsafe { s.volume.SetMute(on, std::ptr::null()).is_ok() }
}

/// What Ledge muted and hasn't put back.
fn note() -> PathBuf {
    if cfg!(test) { std::env::temp_dir().join("ledge-quiet-test.json") } else { config::dir().join("quiet.json") }
}

fn noted() -> HashSet<String> {
    std::fs::read(note()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn write_down(ids: &HashSet<String>) -> bool {
    if ids.is_empty() {
        let _ = std::fs::remove_file(note());
        return true;
    }
    serde_json::to_vec(ids).is_ok_and(|b| std::fs::write(note(), b).is_ok())
}

/// Should Ledge mute this one? Not itself, not Windows' own sounds, nothing
/// that's silent, and nothing you muted yourself.
fn in_the_way(pid: u32, me: u32, active: bool, system: bool, muted: bool) -> bool {
    pid != me && active && !system && !muted
}

struct Quiet {
    held: Vec<Sound>,
    /// Everything on the note, including apps that aren't open right now.
    ids: HashSet<String>,
}

impl Quiet {
    fn new() -> Self {
        Quiet { held: Vec::new(), ids: noted() }
    }

    /// Mutes whatever is making sound or using a microphone (now, or since the last look).
    fn sweep(&mut self, only: Option<u32>) {
        let me = std::process::id();
        // Sound first: that's what gets into your request.
        for s in [eRender, eCapture].into_iter().flat_map(|f| sounds(f).unwrap_or_default()) {
            if only.is_some_and(|p| p != s.pid) || !in_the_way(s.pid, me, s.active, s.system, muted(&s)) {
                continue;
            }
            // Written down before it's muted: no note, no mute.
            let new = self.ids.insert(s.id.clone());
            if new && !write_down(&self.ids) {
                self.ids.remove(&s.id);
                continue;
            }
            if mute(&s, true) {
                self.held.push(s);
            }
        }
    }

    fn release(&mut self) {
        for s in self.held.drain(..) {
            if mute(&s, false) {
                self.ids.remove(&s.id);
            }
        }
        write_down(&self.ids);
    }
}

/// Unmutes what an earlier Ledge left muted. Apps that aren't open stay on the note.
pub fn recover() {
    let mut ids = noted();
    if ids.is_empty() {
        return;
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let back: Vec<String> = everything().into_iter().filter(|s| ids.contains(&s.id) && mute(s, false)).map(|s| s.id).collect();
    for id in &back {
        ids.remove(id);
    }
    write_down(&ids);
    voice::log_line(&format!("unmuted {} left over from last time", back.len()));
}

/// Quiet from now until Ledge is done listening and answering (voice.rs knows).
pub fn start() {
    if HOLDING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        loop {
            let on_time = hold();
            HOLDING.store(false, Ordering::SeqCst);
            // Called again just as this was ending?
            if !on_time || STOP.load(Ordering::SeqCst) || !voice::attentive() || HOLDING.swap(true, Ordering::SeqCst) {
                return;
            }
        }
    });
}

/// False when it had to give up waiting for Ledge to finish.
fn hold() -> bool {
    let began = Instant::now();
    if !noted().is_empty() {
        recover(); // an app that wasn't open at the start may be now
    }
    let mut q = Quiet::new();
    // Muting takes milliseconds, pausing can take a moment: mute first.
    q.sweep(None);
    let took = began.elapsed().as_millis();
    let paused = media::hold();
    let mut looked = Instant::now();
    while voice::attentive() && !STOP.load(Ordering::SeqCst) && began.elapsed() < LONGEST {
        std::thread::sleep(Duration::from_millis(40));
        if looked.elapsed() > Duration::from_millis(400) {
            q.sweep(None);
            looked = Instant::now();
        }
    }
    let n = q.held.len();
    media::resume();
    q.release();
    if n + paused > 0 {
        voice::log_line(&format!("quiet for {:.1} s: {n} muted in {took} ms, {paused} paused", began.elapsed().as_secs_f32()));
    }
    began.elapsed() < LONGEST
}

/// Ledge is closing: put everything back now.
pub fn stop() {
    STOP.store(true, Ordering::SeqCst);
    let t = Instant::now();
    while HOLDING.load(Ordering::SeqCst) && t.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    #[test]
    fn mutes_only_what_gets_in_the_way() {
        assert!(in_the_way(7, 1, true, false, false));
        assert!(!in_the_way(1, 1, true, false, false), "Ledge itself");
        assert!(!in_the_way(7, 1, false, false, false), "silent");
        assert!(!in_the_way(0, 1, true, true, false), "Windows' sounds");
        assert!(!in_the_way(7, 1, true, false, true), "muted by you: must not be unmuted later");
    }

    /// Another app, for the test below: plays an inaudible tone and records,
    /// printing the loudest sample it got every 200 ms.
    #[test]
    #[ignore]
    fn other_app() {
        use windows::Win32::Media::Audio::*;
        if std::env::var("LEDGE_OTHER_APP").is_err() {
            return;
        }
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
            let fmt = WAVEFORMATEX { wFormatTag: 1, nChannels: 1, nSamplesPerSec: 16000, nAvgBytesPerSec: 32000, nBlockAlign: 2, wBitsPerSample: 16, cbSize: 0 };
            let open = |flow| {
                let c: IAudioClient = en.GetDefaultAudioEndpoint(flow, eConsole).unwrap().Activate(CLSCTX_ALL, None).unwrap();
                c.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, 10_000_000, 0, &fmt, None).unwrap();
                c
            };
            let (out, mic) = (open(eRender), open(eCapture));
            let (play, cap): (IAudioRenderClient, IAudioCaptureClient) = (out.GetService().unwrap(), mic.GetService().unwrap());
            out.Start().unwrap();
            mic.Start().unwrap();
            let end = Instant::now() + Duration::from_secs(6);
            while Instant::now() < end {
                let room = out.GetBufferSize().unwrap() - out.GetCurrentPadding().unwrap();
                let p = play.GetBuffer(room).unwrap() as *mut i16;
                for i in 0..room as usize {
                    *p.add(i) = if i % 40 < 20 { 4 } else { -4 }; // about -78 dB
                }
                play.ReleaseBuffer(room, 0).unwrap();
                let mut top = 0;
                while cap.GetNextPacketSize().unwrap() > 0 {
                    let (mut d, mut n, mut f) = (std::ptr::null_mut(), 0u32, 0u32);
                    cap.GetBuffer(&mut d, &mut n, &mut f, None, None).unwrap();
                    if f & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 == 0 {
                        top = std::slice::from_raw_parts(d as *const i16, n as usize).iter().map(|v| v.unsigned_abs()).max().unwrap_or(0).max(top);
                    }
                    cap.ReleaseBuffer(n).unwrap();
                }
                eprintln!("mic {top}");
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }

    /// Mutes another app's sound and microphone, and puts both back.
    /// Touches only that app. `cargo test --lib quiet::tests::live_quiet -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_quiet() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mut app = Command::new(std::env::current_exe().unwrap())
            .args(["quiet::tests::other_app", "--exact", "--ignored", "--nocapture"])
            .env("LEDGE_OTHER_APP", "1")
            .stderr(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let pid = app.id();
        let began = Instant::now();
        let lines = BufReader::new(app.stderr.take().unwrap()).lines();
        let reader = std::thread::spawn(move || lines.map_while(Result::ok).filter_map(|l| Some((began.elapsed().as_secs_f32(), l.strip_prefix("mic ")?.parse::<u16>().ok()?))).collect::<Vec<_>>());
        std::thread::sleep(Duration::from_millis(2000));
        let mut q = Quiet { held: Vec::new(), ids: HashSet::new() };
        let t = Instant::now();
        q.sweep(Some(pid));
        let took = t.elapsed();
        let from = began.elapsed().as_secs_f32();
        assert_eq!(q.held.len(), 2, "its sound and its microphone");
        assert!(q.held.iter().all(muted));
        assert_eq!(noted().len(), 2);
        q.sweep(Some(pid));
        assert_eq!(q.held.len(), 2, "not twice");
        std::thread::sleep(Duration::from_millis(1500));
        let to = began.elapsed().as_secs_f32();
        q.release();
        assert!(noted().is_empty());
        assert!(everything().iter().filter(|s| s.pid == pid).all(|s| !muted(s)));

        // Closed halfway: the next start unmutes it.
        q.sweep(Some(pid));
        assert_eq!(q.held.len(), 2);
        drop(q);
        recover();
        assert!(noted().is_empty());
        assert!(everything().iter().filter(|s| s.pid == pid).all(|s| !muted(s)));

        app.wait().unwrap();
        let mic = reader.join().unwrap();
        println!("muted in {took:?}, quiet {from:.1}-{to:.1} s\n{mic:?}");
        let top = |a: f32, b: f32| mic.iter().filter(|(t, _)| *t > a && *t < b).map(|m| m.1).max().unwrap();
        assert!(top(from + 0.45, to) <= 2, "the other app still hears the microphone");
        assert!(top(to + 0.7, 99.0) > 0, "its microphone didn't come back");
    }
}
