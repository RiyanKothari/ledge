//! Ledge's ears: one microphone stream, on this PC only.
//!
//! Asleep, a tiny model listens for "Hey Ledge" whenever there's sound (silence
//! costs next to nothing). It is deliberately eager, so what it hears needs a
//! second opinion before Ledge lights up: the speech model has to read it as
//! "Hey Ledge" too, or it has to match your own voice (voicematch.rs). Without
//! one Ledge stays dark and only acts if a clear command follows.
//! Then it listens until you pause, and writes down what you said.

use crate::speech::{RATE, Spotter, Writer};
use crate::{intent, voicematch};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const SEC: usize = RATE as usize;
const BLOCK: usize = SEC / 25; // 40 ms
const KEEP: usize = 16 * SEC;
/// "Hey Ledge" is over by the time the spotter reports it, and started at most this long ago.
const WAKE_SPAN: usize = SEC * 17 / 10;
const PAUSE: usize = SEC * 7 / 10;

pub enum Event {
    /// Surely "Hey Ledge": light up.
    Awake,
    /// The words so far, while you speak.
    Words(String),
    /// You finished. `texts` are readings of it, best first. `sure` is false when only one model heard the wake word.
    Said { texts: Vec<String>, sure: bool, learn: Option<Vec<f32>> },
    /// Awake, but nobody said anything.
    Nobody { button: bool },
    Broken(String),
}

/// Listening to one request.
struct Turn {
    /// When the wake word ended (or the button was pressed).
    start: usize,
    button: bool,
    sure: bool,
    /// The speech model read "Hey Ledge", your voice match didn't: worth learning from.
    learn: bool,
    first: Option<usize>,
    last: usize,
    spoken: usize,
    live: usize,
}

pub struct Ear {
    spotter: Option<Spotter>,
    writer: Writer,
    voice: voicematch::Matcher,
    audio: Vec<f32>,
    /// Samples heard in total; `audio` ends here.
    at: usize,
    loose: Vec<f32>,
    levels: Vec<f32>,
    floor: f32,
    /// The spotter only runs near sound.
    alert: bool,
    last_sound: usize,
    /// When your own voice last matched.
    matched: Option<usize>,
    turn: Option<Turn>,
    misses: u32,
    doubt_until: usize,
}

/// Wakes that lead nowhere: how long your voice match alone isn't enough
/// evidence. 20 s, doubling up to 10 minutes; any command clears it.
fn doubt_secs(misses: u32) -> usize {
    (20usize << misses.saturating_sub(1).min(5)).min(600)
}

impl Ear {
    pub fn new(wake: bool) -> Result<Self, String> {
        Ok(Ear {
            spotter: if wake { Some(Spotter::new()?) } else { None },
            writer: Writer::new()?,
            voice: voicematch::Matcher::default(),
            audio: Vec::new(),
            at: 0,
            loose: Vec::new(),
            levels: Vec::new(),
            floor: 0.001,
            alert: false,
            last_sound: 0,
            matched: None,
            turn: None,
            misses: 0,
            doubt_until: 0,
        })
    }

    fn clip(&self, from: usize, to: usize) -> &[f32] {
        let base = self.at - self.audio.len();
        let i = |t: usize| t.saturating_sub(base).min(self.audio.len());
        &self.audio[i(from).min(i(to))..i(to)]
    }

    /// The button: listen for a request now.
    pub fn arm(&mut self) {
        self.turn = Some(Turn { start: self.at, button: true, sure: true, learn: false, first: None, last: self.at, spoken: 0, live: self.at });
    }

    pub fn cancel(&mut self) {
        self.turn = None;
        self.settle();
    }

    fn settle(&mut self) {
        self.alert = false;
        self.matched = None;
        if let Some(s) = &mut self.spotter {
            s.restart();
        }
    }

    pub fn busy(&self) -> bool {
        self.turn.is_some()
    }

    /// A request was understood: the wake before it was real.
    pub fn trusted(&mut self) {
        self.misses = 0;
        self.doubt_until = 0;
    }

    pub fn hear(&mut self, x: &[f32], out: &mut impl FnMut(Event)) {
        self.loose.extend_from_slice(x);
        while self.loose.len() >= BLOCK {
            let block: Vec<f32> = self.loose.drain(..BLOCK).collect();
            self.block(&block, out);
        }
    }

    fn block(&mut self, x: &[f32], out: &mut impl FnMut(Event)) {
        self.audio.extend_from_slice(x);
        self.at += x.len();
        if self.audio.len() > KEEP + SEC {
            let cut = self.audio.len() - KEEP;
            self.audio.drain(..cut);
        }
        let mean = x.iter().sum::<f32>() / x.len() as f32;
        let level = (x.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / x.len() as f32).sqrt();
        // The room's own noise, from the last 3 s; held still while you talk to Ledge.
        if self.turn.is_none() {
            self.levels.push(level);
            if self.levels.len() > 75 {
                self.levels.remove(0);
            }
            let mut v = self.levels.clone();
            v.sort_by(f32::total_cmp);
            self.floor = v[v.len() / 5];
        }
        if level > (self.floor * 1.6).max(0.0015) {
            self.last_sound = self.at;
        }
        let loud = level > (self.floor * 2.2).max(0.003);
        self.spot(x, out);
        self.follow(loud, out);
    }

    /// Looks for "Hey Ledge".
    fn spot(&mut self, x: &[f32], out: &mut impl FnMut(Event)) {
        if self.spotter.is_none() || self.turn.as_ref().is_some_and(|t| t.sure) {
            return;
        }
        let voice = self.voice.hear(x);
        if voice.is_some() {
            self.matched = Some(self.at);
        }
        let near = self.at - self.last_sound < SEC * 4 / 5;
        let mut heard = false;
        if near {
            let lead = if self.alert { Vec::new() } else { self.clip(self.at.saturating_sub(SEC / 2), self.at - x.len()).to_vec() };
            if let Some(s) = &mut self.spotter {
                if !self.alert {
                    s.restart();
                    heard = s.hear(&lead);
                }
                heard |= s.hear(x);
            }
        }
        self.alert = near;
        let strong = matches!(voice, Some((true, _)));
        // The two can report the same "Hey Ledge" a moment apart.
        if let Some(t) = &mut self.turn {
            if self.at - t.start < SEC * 3 / 2 && (voice.is_some() || heard) && self.matched.is_some() && self.at >= self.doubt_until && (heard || t.learn) {
                (t.sure, t.learn) = (true, false);
                crate::voice::log_line("both heard \"Hey Ledge\": awake");
                out(Event::Awake);
                return;
            }
        }
        if !heard && !strong {
            return;
        }
        let read = self.writer.write(self.clip(self.at.saturating_sub(WAKE_SPAN), self.at));
        let words = intent::after_wake(&read).is_some();
        let mine = self.matched.is_some_and(|m| self.at - m < SEC * 3 / 2) && self.at >= self.doubt_until;
        let sure = words || (heard && mine);
        crate::voice::log_line(&format!(
            "maybe \"Hey Ledge\": spotter {}, your voice {}, read as \"{read}\" -> {}",
            if heard { "yes" } else { "no" },
            voice.map(|(_, s)| format!("{s:.2}")).unwrap_or_else(|| if mine { "yes".into() } else { "no".into() }),
            if sure { "awake" } else { "waiting for a command" }
        ));
        self.turn = Some(Turn { start: self.at, button: false, sure, learn: if sure { words && !mine } else { heard }, first: None, last: self.at, spoken: 0, live: self.at });
        if sure {
            out(Event::Awake);
        }
    }

    /// Follows a request until you pause.
    fn follow(&mut self, loud: bool, out: &mut impl FnMut(Event)) {
        let now = self.at;
        let Some(t) = &mut self.turn else { return };
        // The tail of "Ledge" isn't the start of the request.
        if loud && (t.button || now - t.start > SEC / 8) {
            t.first.get_or_insert(now - BLOCK);
            t.last = now;
            t.spoken += BLOCK;
        }
        let waited = now - t.start;
        let said_something = t.spoken >= BLOCK * 4;
        if !said_something {
            // A click or a cough: forget it once it's quiet again.
            if t.first.is_some() && now - t.last > PAUSE {
                (t.first, t.spoken) = (None, 0);
            }
            let limit = if t.button { 8 * SEC } else if t.sure { 6 * SEC } else { SEC * 8 / 5 };
            if waited > limit {
                let (sure, button) = (t.sure, t.button);
                self.turn = None;
                self.settle();
                if sure {
                    if !button {
                        self.misses += 1;
                        self.doubt_until = now + doubt_secs(self.misses) * SEC;
                    }
                    out(Event::Nobody { button });
                }
            }
            return;
        }
        let first = t.first.unwrap_or(t.start);
        let done = now - t.last > PAUSE || now - first > 12 * SEC;
        if !done {
            if t.sure && now - t.live > SEC / 2 {
                t.live = now;
                let start = t.start;
                let text = self.writer.write(self.clip(first.saturating_sub(SEC / 4).max(start.saturating_sub(SEC / 10)), now));
                if !text.is_empty() {
                    out(Event::Words(text));
                }
            }
            return;
        }
        let t = self.turn.take().unwrap();
        let end = t.last + SEC / 4;
        let (mut texts, mut spare) = (Vec::new(), Vec::new());
        // In one breath with the wake word: read it whole, then cut the wake word off.
        if !t.button && first - t.start < SEC * 4 / 5 {
            let all = self.writer.write(self.clip(t.start.saturating_sub(WAKE_SPAN), end));
            match intent::after_wake(&all) {
                Some(rest) => texts.push(rest),
                // It misread the wake word ("Hey, let's pause the music"): try without the first words.
                None => {
                    let words: Vec<&str> = all.split_whitespace().collect();
                    spare.extend((1..=3).filter(|n| *n < words.len()).map(|n| words[n..].join(" ")));
                }
            }
        }
        texts.push(self.writer.write(self.clip(first.saturating_sub(SEC / 4).max(t.start.saturating_sub(SEC / 10)), end)));
        texts.append(&mut spare);
        texts.retain(|s| !s.trim().is_empty());
        let learn = (t.sure && t.learn).then(|| self.clip(t.start.saturating_sub(WAKE_SPAN), t.start).to_vec());
        self.settle();
        out(Event::Said { texts, sure: t.sure, learn });
    }
}

// ---------- the microphone ----------

static WAKE: AtomicBool = AtomicBool::new(false);
static ARM: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);
static TRUST: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);

pub fn set_wake(on: bool) {
    WAKE.store(on, Ordering::SeqCst);
}

/// Listen for a request now, without the wake word.
pub fn arm() {
    CANCEL.store(false, Ordering::SeqCst);
    ARM.store(true, Ordering::SeqCst);
}

pub fn cancel() {
    ARM.store(false, Ordering::SeqCst);
    CANCEL.store(true, Ordering::SeqCst);
}

pub fn trusted() {
    TRUST.store(true, Ordering::SeqCst);
}

fn wanted() -> bool {
    WAKE.load(Ordering::SeqCst) || ARM.load(Ordering::SeqCst)
}

/// Starts the listening thread unless it's running. It ends (and frees the
/// models) once "Hey Ledge" is off and no request is being heard.
pub fn ensure(on: impl Fn(Event) + Send + 'static) {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        loop {
            while wanted() {
                let asked = ARM.load(Ordering::SeqCst);
                if let Err(e) = session(&on) {
                    crate::voice::log_line(&format!("listening stopped: {e}"));
                    // Once for the button; the wake word just keeps trying.
                    if asked || ARM.swap(false, Ordering::SeqCst) {
                        ARM.store(false, Ordering::SeqCst);
                        on(Event::Broken(e));
                    }
                    for _ in 0..50 {
                        if WAKE.load(Ordering::SeqCst) && !ARM.load(Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    }
                }
            }
            RUNNING.store(false, Ordering::SeqCst);
            // Asked for again just as it was ending?
            if !wanted() || RUNNING.swap(true, Ordering::SeqCst) {
                return;
            }
        }
    });
}

/// Listens until it's no longer wanted, or the microphone changes or fails.
fn session(on: &impl Fn(Event)) -> Result<(), String> {
    use windows::Win32::Media::Audio::{
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient,
        IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eCapture, eConsole,
    };
    use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
    let why = |e: windows::core::Error| format!("the microphone isn't available ({})", e.message());
    let id = |d: &IMMDevice| unsafe {
        d.GetId().ok().map(|p| {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        })
    };
    struct Stop(IAudioClient);
    impl Drop for Stop {
        fn drop(&mut self) {
            unsafe {
                let _ = self.0.Stop();
            }
        }
    }
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(why)?;
        let dev = en.GetDefaultAudioEndpoint(eCapture, eConsole).map_err(why)?;
        let mine = id(&dev);
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None).map_err(why)?;
        let fmt = WAVEFORMATEX { wFormatTag: 1, nChannels: 1, nSamplesPerSec: RATE as u32, nAvgBytesPerSec: RATE as u32 * 2, nBlockAlign: 2, wBitsPerSample: 16, cbSize: 0 };
        // Three seconds of buffer: nothing is lost while a model loads or reads.
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, 30_000_000, 0, &fmt, None).map_err(why)?;
        let cap: IAudioCaptureClient = client.GetService().map_err(why)?;
        client.Start().map_err(why)?;
        let _stop = Stop(client.clone());

        let wake = WAKE.load(Ordering::SeqCst);
        let mut ear = Ear::new(wake)?;
        if wake {
            voicematch::ensure_loaded();
        }
        crate::voice::log_line(if wake { "listening for \"Hey Ledge\"" } else { "listening for one request" });
        let mut ticks = 0u32;
        let mut fresh: Vec<f32> = Vec::new();
        loop {
            std::thread::sleep(Duration::from_millis(30));
            if CANCEL.swap(false, Ordering::SeqCst) {
                ear.cancel();
            }
            if TRUST.swap(false, Ordering::SeqCst) {
                ear.trusted();
            }
            // Turned on or off in Settings: start over with the right models.
            if WAKE.load(Ordering::SeqCst) != wake && !ear.busy() {
                return Ok(());
            }
            if ARM.swap(false, Ordering::SeqCst) {
                ear.arm();
            }
            if !wake && !ear.busy() {
                return Ok(());
            }
            // Follow a newly chosen default microphone.
            ticks += 1;
            if ticks % 200 == 0 && !ear.busy() && en.GetDefaultAudioEndpoint(eCapture, eConsole).is_ok_and(|d| id(&d) != mine) {
                return Ok(());
            }
            fresh.clear();
            while cap.GetNextPacketSize().map_err(why)? > 0 {
                let mut data = std::ptr::null_mut();
                let (mut frames, mut flags) = (0u32, 0u32);
                cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None).map_err(why)?;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    fresh.extend(std::iter::repeat_n(0.0, frames as usize));
                } else {
                    fresh.extend(std::slice::from_raw_parts(data as *const i16, frames as usize).iter().map(|&v| v as f32 / 32768.0));
                }
                cap.ReleaseBuffer(frames).map_err(why)?;
            }
            // Not to its own voice.
            if crate::voice::speaking() {
                if !ear.busy() {
                    ear.settle();
                }
                continue;
            }
            ear.hear(&fresh, &mut |e| on(e));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voicematch::read_wav;

    #[test]
    fn wakes_that_lead_nowhere_grow_rarer() {
        assert_eq!([1, 2, 3, 6, 60].map(doubt_secs), [20, 40, 80, 600, 600]);
    }

    /// Plays recordings to the real listener, a second of room noise around each.
    /// LEDGE_EAR_DIR: folders of WAVs, `;` between; LEDGE_EAR_PART: "1/4".
    /// `cargo test --lib ear::tests::live_recordings -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_recordings() {
        let dirs = std::env::var("LEDGE_EAR_DIR").unwrap_or_else(|_| voicematch::dir().to_string_lossy().into());
        let part = std::env::var("LEDGE_EAR_PART").unwrap_or_else(|_| "0/1".into());
        let (k, n) = part.split_once('/').map(|(a, b)| (a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap())).unwrap();
        voicematch::ensure_loaded();
        let book = intent::Phrasebook::new(&crate::shell::apps_cached());
        let mut ear = Ear::new(true).expect("models");
        for dir in dirs.split(';') {
            let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "wav")).collect();
            files.sort();
            let (mut woke, mut ran, mut total) = (0, 0, 0);
            for f in files.iter().skip(k).step_by(n) {
                let Some(clip) = read_wav(f) else { continue };
                total += 1;
                let mut seed = 7u32;
                let mut noise = |n: usize| -> Vec<f32> {
                    (0..n)
                        .map(|_| {
                            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                            (seed as f32 / u32::MAX as f32 - 0.5) * 0.001
                        })
                        .collect()
                };
                let mut x = noise(SEC * 3 / 2);
                x.extend(clip.iter().zip(noise(clip.len())).map(|(v, n)| *v as f32 / 32768.0 + n));
                x.extend(noise(SEC * 2));
                ear.cancel();
                ear.trusted();
                let mut line = String::new();
                let (mut awake, mut did) = (false, false);
                for c in x.chunks(480) {
                    ear.hear(c, &mut |e| match e {
                        Event::Awake => {
                            awake = true;
                            line += " AWAKE";
                        }
                        Event::Said { texts, sure, .. } => {
                            let u = texts.iter().find_map(|t| book.understand(t)).filter(|u| sure || (u.exact && !u.actions.iter().any(intent::risky)));
                            did = u.is_some();
                            line += &format!(" {texts:?} -> {:?}", u.map(|u| u.actions));
                        }
                        _ => {}
                    });
                }
                woke += usize::from(awake);
                ran += usize::from(did);
                println!("{}{line}", f.file_name().unwrap().to_string_lossy());
            }
            println!("TOTAL {part} {dir}: {total} clips, awake {woke}, ran {ran}");
        }
    }
}
