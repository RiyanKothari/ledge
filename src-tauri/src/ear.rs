//! Ledge's ears: one microphone stream, on this PC only.
//!
//! Asleep, a tiny model listens for "Hey Ledge" whenever there's sound (silence
//! costs next to nothing). It is deliberately eager, so what it hears needs a
//! second opinion. Once Ledge knows your voice, that is whether it was you
//! (voicematch.rs): anyone else, or a video, is ignored. Before that, the speech
//! model has to read it as "Hey Ledge" too, or a clear command has to follow.
//! Then it listens until you pause, and writes down what you said with the big
//! speech model, which is only in memory while it's being used.

use crate::speech::{RATE, Spotter, Writer};
use crate::{intent, models, voicematch};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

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
    /// You paused: working out the words.
    Thinking,
    /// How loud you are, 0 to 1, while Ledge listens.
    Level(f32),
    /// Learning your voice: how many takes it has, and what was wrong with the last one.
    Taught { takes: usize, note: &'static str },
    /// Learning your voice, but nobody said anything (or the samples couldn't be saved).
    TaughtNot(String),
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

/// Learning your voice: "Hey Ledge", three times.
#[derive(Default)]
struct Lesson {
    takes: Vec<Vec<f32>>,
    /// Tries at this take that weren't good enough.
    tries: u32,
    start: usize,
    first: Option<usize>,
    last: usize,
    spoken: usize,
}

pub const TAKES: usize = 3;

/// The big speech model: loaded when Ledge wakes, dropped when it's been idle.
#[derive(Default)]
struct Big {
    writer: Option<Writer>,
    loading: Option<JoinHandle<Result<Writer, String>>>,
    used: Option<Instant>,
    broken: bool,
}

const IDLE: Duration = Duration::from_secs(600);

impl Big {
    fn warm(&mut self) {
        self.used = Some(Instant::now());
        if self.writer.is_none() && self.loading.is_none() && !self.broken && models::ready() {
            self.loading = Some(std::thread::spawn(Writer::big));
        }
    }

    /// The model if it's in memory; `wait` for it if it's on its way.
    fn get(&mut self, wait: bool) -> Option<&Writer> {
        if let Some(l) = self.loading.take_if(|l| wait || l.is_finished()) {
            match l.join().unwrap_or_else(|_| Err("it crashed".into())) {
                Ok(w) => self.writer = Some(w),
                Err(e) => {
                    self.broken = true;
                    crate::voice::log_line(&format!("big speech model: {e}"));
                }
            }
        }
        self.writer.as_ref()
    }

    fn rest(&mut self) {
        if self.loading.is_none() && self.used.is_some_and(|t| t.elapsed() > IDLE) {
            self.writer = None;
        }
    }
}

#[derive(Debug, PartialEq)]
enum Verdict {
    Awake,
    /// Maybe: stay dark, act only on a clear command.
    Wait,
    Ignore,
}

/// Was that you saying "Hey Ledge"? `heard`: the wake word model; `strong` and
/// `mine`: it sounds like your samples; `who`: how much the voice is yours (None
/// until you've taught Ledge); `words`: the speech model read "Hey Ledge".
fn judge(heard: bool, strong: bool, mine: bool, who: Option<f32>, words: bool) -> Verdict {
    match who {
        None if words || (heard && mine) => Verdict::Awake,
        None => Verdict::Wait,
        Some(w) if w >= voicematch::YOU && (heard || strong || words) => Verdict::Awake,
        Some(w) if w >= voicematch::SURELY_YOU && mine => Verdict::Awake,
        Some(w) if w >= voicematch::MAYBE_YOU && (words || (heard && mine)) => Verdict::Awake,
        Some(_) => Verdict::Ignore,
    }
}

pub struct Ear {
    spotter: Option<Spotter>,
    writer: Writer,
    big: Big,
    me: Option<voicematch::Identity>,
    lesson: Option<Lesson>,
    voice: voicematch::Matcher,
    audio: Vec<f32>,
    /// Samples heard in total; `audio` ends here.
    at: usize,
    loose: Vec<f32>,
    levels: Vec<f32>,
    /// The last few, while you talk to Ledge.
    hushed: Vec<f32>,
    floor: f32,
    /// The spotter only runs near sound.
    alert: bool,
    last_sound: usize,
    /// When your own voice last matched.
    matched: Option<usize>,
    turn: Option<Turn>,
    /// A hit that wasn't quite convincing, to be looked at again now that the
    /// whole phrase is in.
    again: Option<usize>,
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
        let me = if models::ready() { voicematch::Identity::new().inspect_err(|e| crate::voice::log_line(e)).ok() } else { None };
        Ok(Ear {
            spotter: if wake { Some(Spotter::new()?) } else { None },
            writer: Writer::new()?,
            big: Big::default(),
            me,
            lesson: None,
            voice: voicematch::Matcher::default(),
            audio: Vec::new(),
            at: 0,
            loose: Vec::new(),
            levels: Vec::new(),
            hushed: Vec::new(),
            floor: 0.001,
            alert: false,
            last_sound: 0,
            matched: None,
            turn: None,
            again: None,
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
        self.big.warm();
        self.turn = Some(Turn { start: self.at, button: true, sure: true, learn: false, first: None, last: self.at, spoken: 0, live: self.at });
    }

    /// Learn your voice.
    pub fn teach(&mut self) -> Result<(), String> {
        if self.spotter.is_none() {
            self.spotter = Some(Spotter::new()?);
        }
        self.turn = None;
        self.lesson = Some(Lesson { start: self.at, ..Default::default() });
        Ok(())
    }

    pub fn cancel(&mut self) {
        self.turn = None;
        self.lesson = None;
        self.settle();
    }

    fn settle(&mut self) {
        self.alert = false;
        self.matched = None;
        self.again = None;
        if let Some(s) = &mut self.spotter {
            s.restart();
        }
    }

    pub fn busy(&self) -> bool {
        self.turn.is_some() || self.lesson.is_some()
    }

    /// Best reading of a clip: the big model, once it's here.
    fn read(&mut self, from: usize, to: usize, wait: bool) -> String {
        let clip = self.clip(from, to).to_vec();
        self.big.get(wait).unwrap_or(&self.writer).write(&clip)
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
            self.hushed.clear();
        } else {
            // Music stops when Ledge wakes (quiet.rs): the room is as quiet as
            // its quietest fifth of a second, or a soft voice would be missed.
            self.hushed.push(level);
            if self.hushed.len() > 5 {
                self.hushed.remove(0);
            }
            if self.hushed.len() == 5 {
                self.floor = self.floor.min(self.hushed.iter().copied().fold(0.0, f32::max));
            }
        }
        if level > (self.floor * 1.6).max(0.0015) {
            self.last_sound = self.at;
        }
        let loud = level > (self.floor * 2.2).max(0.003);
        if self.lesson.is_some() || self.turn.as_ref().is_some_and(|t| t.sure) {
            // -52 dB to -16 dB.
            out(Event::Level(((20.0 * level.max(1e-6).log10() + 52.0) / 36.0).clamp(0.0, 1.0)));
        }
        if self.lesson.is_some() {
            return self.learn(loud, out);
        }
        self.spot(x, out);
        self.follow(loud, out);
    }

    /// Collects one "Hey Ledge" at a time, and says what's wrong with a bad one.
    fn learn(&mut self, loud: bool, out: &mut impl FnMut(Event)) {
        let now = self.at;
        let Some(l) = &mut self.lesson else { return };
        if loud {
            l.first.get_or_insert(now - BLOCK);
            l.last = now;
            l.spoken += BLOCK;
        }
        let Some(first) = l.first else {
            if now - l.start > 15 * SEC {
                self.lesson = None;
                out(Event::TaughtNot("I didn't hear anything".into()));
            }
            return;
        };
        if now - l.last < SEC / 2 && now - first < 4 * SEC {
            return;
        }
        let (last, spoken) = (l.last, l.spoken);
        (l.first, l.spoken, l.start) = (None, 0, now);
        if spoken < BLOCK * 6 {
            return; // a click or a cough
        }
        let (from, to) = (first.saturating_sub(SEC / 4), last + SEC / 4);
        let clip = self.clip(from, to).to_vec();
        let note = self.fault(&clip, last - first);
        let Some(l) = &mut self.lesson else { return };
        if !note.is_empty() {
            l.tries += 1;
            crate::voice::log_line(&format!("voice setup: take {} again: {note}", l.takes.len() + 1));
            return out(Event::Taught { takes: l.takes.len(), note });
        }
        l.takes.push(clip);
        l.tries = 0;
        let takes = l.takes.len();
        if takes == TAKES {
            let l = self.lesson.take().unwrap();
            if let Err(e) = voicematch::enrol(&l.takes) {
                return out(Event::TaughtNot(format!("Couldn't save your voice: {e}")));
            }
            if let Some(me) = &mut self.me {
                me.refresh();
            }
            self.trusted();
            self.settle();
        }
        out(Event::Taught { takes, note: "" });
    }

    /// What's wrong with a take ("" if nothing). `long`: how long you spoke.
    fn fault(&mut self, clip: &[f32], long: usize) -> &'static str {
        let Some(l) = &self.lesson else { return "" };
        if long > 2 * SEC {
            return "Just say “Hey Ledge”";
        }
        let edge = clip.len() / 5;
        let mid = &clip[edge..clip.len() - edge];
        let level = (mid.iter().map(|v| v * v).sum::<f32>() / mid.len().max(1) as f32).sqrt();
        if level < 0.006 {
            return "A bit louder";
        }
        if level < self.floor * 4.0 {
            return "It's noisy here, try closer to the mic";
        }
        // Third go at the same one: that's how you say it.
        if l.tries >= 2 {
            return "";
        }
        if let (Some(me), false) = (&self.me, l.takes.is_empty()) {
            if me.alike(&l.takes, clip).is_some_and(|s| s < voicematch::MAYBE_YOU) {
                return "That sounded different, once more";
            }
        }
        let mut x = vec![0.0; SEC / 3];
        x.extend_from_slice(clip);
        x.extend(vec![0.0; SEC / 2]);
        let heard = self.spotter.as_mut().is_some_and(|s| {
            s.restart();
            s.hear(&x)
        });
        if heard || intent::after_wake(&self.writer.write(clip)).is_some() { "" } else { "Didn't catch “Hey Ledge”, once more" }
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
            if self.at - t.start < SEC * 3 / 2 && (voice.is_some() || heard) && self.matched.is_some() && self.at >= self.doubt_until {
                (t.sure, t.learn) = (true, false);
                self.big.warm();
                crate::voice::log_line("both heard \"Hey Ledge\": awake");
                out(Event::Awake);
                return;
            }
        }
        let again = self.again.take_if(|t| self.at >= *t).is_some();
        let heard = heard || again;
        // A vague likeness is only worth a look once Ledge can tell who's talking.
        if !heard && !strong && (voice.is_none() || !self.me.as_ref().is_some_and(|m| m.known())) {
            return;
        }
        let clip = self.clip(self.at.saturating_sub(WAKE_SPAN), self.at).to_vec();
        let read = self.writer.write(&clip);
        let words = intent::after_wake(&read).is_some();
        let mine = self.matched.is_some_and(|m| self.at - m < SEC * 3 / 2) && self.at >= self.doubt_until;
        let who = self.me.as_mut().and_then(|m| {
            m.refresh();
            m.score(&clip)
        });
        let verdict = judge(heard, strong, mine, who, words);
        crate::voice::log_line(&format!(
            "maybe \"Hey Ledge\": spotter {}, sounds like yours {}, you {}, read as \"{read}\" -> {}",
            if heard { "yes" } else { "no" },
            voice.map(|(_, s)| format!("{s:.2}")).unwrap_or_else(|| if mine { "yes".into() } else { "no".into() }),
            who.map(|w| format!("{w:.2}")).unwrap_or_else(|| "not taught".into()),
            match verdict {
                Verdict::Awake => "awake",
                Verdict::Wait => "waiting for a command",
                Verdict::Ignore => "ignored",
            }
        ));
        if verdict == Verdict::Ignore {
            if !again && who.is_some_and(|w| w > 0.2) {
                self.again = Some(self.at + SEC / 4);
            }
            return;
        }
        let sure = verdict == Verdict::Awake;
        if sure {
            self.big.warm();
        }
        self.turn = Some(Turn { start: self.at, button: false, sure, learn: sure && !mine && who.is_some_and(|w| w >= voicematch::YOU), first: None, last: self.at, spoken: 0, live: self.at });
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
                let text = self.read(first.saturating_sub(SEC / 4).max(start.saturating_sub(SEC / 10)), now, false);
                if !text.is_empty() {
                    out(Event::Words(text));
                }
            }
            return;
        }
        let t = self.turn.take().unwrap();
        let end = t.last + SEC / 4;
        if t.sure {
            self.big.warm();
            out(Event::Thinking);
        }
        let (mut texts, mut spare) = (Vec::new(), Vec::new());
        // In one breath with the wake word: read it whole, then cut the wake word off.
        if !t.button && first - t.start < SEC * 4 / 5 {
            let all = self.read(t.start.saturating_sub(WAKE_SPAN), end, t.sure);
            match intent::after_wake(&all) {
                Some(rest) => texts.push(rest),
                // It misread the wake word ("Hey, let's pause the music"): try without the first words.
                None => {
                    let words: Vec<&str> = all.split_whitespace().collect();
                    spare.extend((1..=3).filter(|n| *n < words.len()).map(|n| words[n..].join(" ")));
                }
            }
        }
        texts.push(self.read(first.saturating_sub(SEC / 4).max(t.start.saturating_sub(SEC / 10)), end, t.sure));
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
static TEACH: AtomicBool = AtomicBool::new(false);
static RELOAD: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);

pub fn set_wake(on: bool) {
    WAKE.store(on, Ordering::SeqCst);
}

/// Listen for a request now, without the wake word.
pub fn arm() {
    CANCEL.store(false, Ordering::SeqCst);
    ARM.store(true, Ordering::SeqCst);
}

/// Learn your voice: "Hey Ledge", three times.
pub fn teach() {
    CANCEL.store(false, Ordering::SeqCst);
    TEACH.store(true, Ordering::SeqCst);
}

/// New models are here: start over with them.
pub fn reload() {
    RELOAD.store(true, Ordering::SeqCst);
}

pub fn cancel() {
    ARM.store(false, Ordering::SeqCst);
    TEACH.store(false, Ordering::SeqCst);
    CANCEL.store(true, Ordering::SeqCst);
}

pub fn trusted() {
    TRUST.store(true, Ordering::SeqCst);
}

fn wanted() -> bool {
    WAKE.load(Ordering::SeqCst) || ARM.load(Ordering::SeqCst) || TEACH.load(Ordering::SeqCst)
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
                let asked = ARM.load(Ordering::SeqCst) || TEACH.load(Ordering::SeqCst);
                if let Err(e) = session(&on) {
                    crate::voice::log_line(&format!("listening stopped: {e}"));
                    // Once for the button; the wake word just keeps trying.
                    if asked || ARM.swap(false, Ordering::SeqCst) {
                        ARM.store(false, Ordering::SeqCst);
                        TEACH.store(false, Ordering::SeqCst);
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
        RELOAD.store(false, Ordering::SeqCst);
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
            if !ear.busy() && (WAKE.load(Ordering::SeqCst) != wake || RELOAD.swap(false, Ordering::SeqCst)) {
                return Ok(());
            }
            if TEACH.swap(false, Ordering::SeqCst) {
                ear.teach()?;
            }
            if ARM.swap(false, Ordering::SeqCst) {
                ear.arm();
            }
            if !wake && !ear.busy() {
                return Ok(());
            }
            // Follow a newly chosen default microphone.
            ticks += 1;
            if ticks % 1000 == 0 && !ear.busy() {
                ear.big.rest();
            }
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
    fn only_wakes_for_you_once_it_knows_your_voice() {
        use Verdict::*;
        // Not taught yet: the words decide.
        assert_eq!(judge(true, false, false, None, true), Awake);
        assert_eq!(judge(true, false, false, None, false), Wait);
        // Taught: a video saying it word for word is ignored, you mumbling it isn't.
        assert_eq!(judge(true, false, false, Some(0.12), true), Ignore);
        assert_eq!(judge(true, false, false, Some(0.55), false), Awake);
        assert_eq!(judge(false, true, true, Some(0.55), false), Awake);
        // Perhaps you: the words or the way you say it have to agree.
        assert_eq!(judge(true, false, false, Some(0.41), false), Ignore);
        assert_eq!(judge(true, false, false, Some(0.41), true), Awake);
        assert_eq!(judge(false, false, true, Some(0.46), false), Ignore);
        assert_eq!(judge(false, false, true, Some(0.7), false), Awake);
    }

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
                            let u = crate::voice::make_out(&book, &texts, sure).map(|(_, u)| u);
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
