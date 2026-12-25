//! What did you mean? For requests the phrasebook (intent.rs) doesn't know word
//! for word: a small sentence model (MiniLM, 23 M parameters) turns your words
//! into a vector, and Ledge's own classifier, trained on examples.txt, says which
//! request that is. "It's way too loud" means "turn the volume down". Everyday
//! chatter has examples too, so it is recognised as just that.
//!
//! It runs on the ONNX Runtime that comes with the speech engine, through its C
//! API, in a few milliseconds on the processor. Nothing is sent anywhere.

use crate::intent::Action;
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::sync::OnceLock;

type Ptr = *mut c_void;

// ---------- ONNX Runtime ----------

/// Entries of the OrtApi table this file uses (their order never changes).
mod at {
    pub const GET_ERROR_MESSAGE: usize = 2;
    pub const CREATE_ENV: usize = 3;
    pub const CREATE_SESSION: usize = 7;
    pub const RUN: usize = 9;
    pub const CREATE_SESSION_OPTIONS: usize = 10;
    pub const SET_INTRA_OP_THREADS: usize = 24;
    pub const CREATE_TENSOR: usize = 49;
    pub const TENSOR_DATA: usize = 51;
    pub const CREATE_CPU_MEMORY: usize = 69;
    pub const RELEASE_STATUS: usize = 93;
    pub const RELEASE_MEMORY: usize = 94;
    pub const RELEASE_VALUE: usize = 96;
    pub const RELEASE_OPTIONS: usize = 100;
}
const API_VERSION: u32 = 17;
const INT64: i32 = 7;

#[derive(Clone, Copy)]
struct Ort(*const usize);
unsafe impl Send for Ort {}
unsafe impl Sync for Ort {}

macro_rules! ort {
    ($o:expr, $i:expr, fn($($t:ty),*) $(-> $r:ty)?, $($a:expr),*) => {
        std::mem::transmute::<usize, unsafe extern "system" fn($($t),*) $(-> $r)?>(*$o.0.add($i))($($a),*)
    };
}

impl Ort {
    fn load() -> Result<Self, String> {
        use windows::Win32::System::LibraryLoader::GetProcAddress;
        use windows::core::s;
        #[repr(C)]
        struct Base {
            api: unsafe extern "system" fn(u32) -> *const usize,
            version: *const c_void,
        }
        unsafe {
            let f = GetProcAddress(crate::speech::runtime()?, s!("OrtGetApiBase")).ok_or("no OrtGetApiBase")?;
            let base = std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "system" fn() -> *const Base>(f)();
            let api = ((*base).api)(API_VERSION);
            if api.is_null() { Err("this ONNX Runtime is too old".into()) } else { Ok(Ort(api)) }
        }
    }

    unsafe fn ok(&self, status: Ptr) -> Result<(), String> {
        if status.is_null() {
            return Ok(());
        }
        unsafe {
            let m = CStr::from_ptr(ort!(self, at::GET_ERROR_MESSAGE, fn(Ptr) -> *const c_char, status)).to_string_lossy().to_string();
            ort!(self, at::RELEASE_STATUS, fn(Ptr), status);
            Err(m)
        }
    }
}

// ---------- words to pieces ----------

struct Pieces(HashMap<String, i64>);

impl Pieces {
    fn load(text: &str) -> Self {
        Pieces(text.lines().enumerate().map(|(i, l)| (l.trim_end().to_string(), i as i64)).collect())
    }

    fn id(&self, s: &str) -> i64 {
        self.0.get(s).copied().unwrap_or(100) // [UNK]
    }

    /// BERT's WordPiece for lower-case English: longest known piece first.
    fn split(&self, text: &str) -> Vec<i64> {
        let mut words: Vec<String> = Vec::new();
        for w in text.to_lowercase().split_whitespace() {
            let mut cur = String::new();
            for c in w.chars() {
                if c.is_alphanumeric() {
                    cur.push(c);
                } else {
                    if !cur.is_empty() {
                        words.push(std::mem::take(&mut cur));
                    }
                    words.push(if c == '’' { "'".into() } else { c.to_string() });
                }
            }
            if !cur.is_empty() {
                words.push(cur);
            }
        }
        let mut out = vec![101]; // [CLS]
        for w in words {
            let c: Vec<char> = w.chars().collect();
            let (mut i, mut ids) = (0, Vec::new());
            while i < c.len() {
                let found = (i + 1..=c.len()).rev().find_map(|j| {
                    let s: String = c[i..j].iter().collect();
                    self.0.get(&if i > 0 { format!("##{s}") } else { s }).map(|id| (*id, j))
                });
                let Some((id, j)) = found else {
                    ids = vec![self.id("[UNK]")];
                    break;
                };
                ids.push(id);
                i = j;
            }
            out.extend(ids);
        }
        out.truncate(63);
        out.push(102); // [SEP]
        out
    }
}

// ---------- the sentence model ----------

const DIM: usize = 384;

pub struct Sentences {
    ort: Ort,
    session: usize,
    pieces: Pieces,
}

impl Sentences {
    pub fn new() -> Result<Self, String> {
        let dir = crate::models::dir();
        let vocab = std::fs::read_to_string(dir.join("meaning-vocab.txt")).map_err(|e| format!("meaning-vocab.txt: {e}"))?;
        let ort = Ort::load()?;
        let path = windows::core::HSTRING::from(dir.join("meaning.onnx").as_os_str());
        unsafe {
            let (mut env, mut opts, mut session): (Ptr, Ptr, Ptr) = (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            // Lives as long as Ledge does. 3 = errors only.
            ort.ok(ort!(ort, at::CREATE_ENV, fn(i32, *const c_char, *mut Ptr) -> Ptr, 3, c"ledge".as_ptr(), &mut env))?;
            ort.ok(ort!(ort, at::CREATE_SESSION_OPTIONS, fn(*mut Ptr) -> Ptr, &mut opts))?;
            let threads = ort.ok(ort!(ort, at::SET_INTRA_OP_THREADS, fn(Ptr, i32) -> Ptr, opts, 2));
            let made = ort.ok(ort!(ort, at::CREATE_SESSION, fn(Ptr, *const u16, Ptr, *mut Ptr) -> Ptr, env, path.as_ptr(), opts, &mut session));
            ort!(ort, at::RELEASE_OPTIONS, fn(Ptr), opts);
            threads.and(made)?;
            Ok(Sentences { ort, session: session as usize, pieces: Pieces::load(&vocab) })
        }
    }

    /// The sentence as a vector of length 1.
    pub fn vector(&self, text: &str) -> Result<Vec<f32>, String> {
        let mut ids = self.pieces.split(text);
        let n = ids.len();
        let (mut mask, mut kind) = (vec![1i64; n], vec![0i64; n]);
        let shape = [1i64, n as i64];
        let o = &self.ort;
        unsafe {
            let mut memory: Ptr = std::ptr::null_mut();
            // 1 = arena allocator, 0 = default memory.
            o.ok(ort!(o, at::CREATE_CPU_MEMORY, fn(i32, i32, *mut Ptr) -> Ptr, 1, 0, &mut memory))?;
            let mut inputs: [Ptr; 3] = [std::ptr::null_mut(); 3];
            let mut out: Ptr = std::ptr::null_mut();
            let mut run = || -> Result<Vec<f32>, String> {
                for (v, slot) in [&mut ids, &mut mask, &mut kind].into_iter().zip(inputs.iter_mut()) {
                    o.ok(ort!(
                        o,
                        at::CREATE_TENSOR,
                        fn(Ptr, Ptr, usize, *const i64, usize, i32, *mut Ptr) -> Ptr,
                        memory,
                        v.as_mut_ptr() as Ptr,
                        n * 8,
                        shape.as_ptr(),
                        2,
                        INT64,
                        slot
                    ))?;
                }
                let names = [c"input_ids".as_ptr(), c"attention_mask".as_ptr(), c"token_type_ids".as_ptr()];
                let outs = [c"last_hidden_state".as_ptr()];
                o.ok(ort!(
                    o,
                    at::RUN,
                    fn(Ptr, Ptr, *const *const c_char, *const Ptr, usize, *const *const c_char, usize, *mut Ptr) -> Ptr,
                    self.session as Ptr,
                    std::ptr::null_mut(),
                    names.as_ptr(),
                    inputs.as_ptr(),
                    3,
                    outs.as_ptr(),
                    1,
                    &mut out
                ))?;
                let mut data: *mut f32 = std::ptr::null_mut();
                o.ok(ort!(o, at::TENSOR_DATA, fn(Ptr, *mut *mut f32) -> Ptr, out, &mut data))?;
                let t = std::slice::from_raw_parts(data, n * DIM);
                // The average over the words.
                let mut v = vec![0f32; DIM];
                for row in t.chunks_exact(DIM) {
                    v.iter_mut().zip(row).for_each(|(a, b)| *a += b);
                }
                let len = v.iter().map(|a| a * a).sum::<f32>().sqrt().max(1e-9);
                v.iter_mut().for_each(|a| *a /= len);
                Ok(v)
            };
            let r = run();
            for p in inputs.into_iter().chain([out]).filter(|p| !p.is_null()) {
                ort!(o, at::RELEASE_VALUE, fn(Ptr), p);
            }
            ort!(o, at::RELEASE_MEMORY, fn(Ptr), memory);
            r
        }
    }
}

// ---------- what the examples mean ----------

const EXAMPLES: &str = include_str!("examples.txt");

/// (label, phrases) from examples.txt.
fn examples() -> Vec<(&'static str, Vec<&'static str>)> {
    EXAMPLES.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once(": ")).map(|(label, ps)| (label, ps.split(" | ").map(str::trim).collect())).collect()
}

fn action(label: &str) -> Option<Action> {
    use Action::*;
    Some(match label {
        "volume down" => VolumeStep(-0.15),
        "volume up" => VolumeStep(0.15),
        "mute" => Mute(true),
        "unmute" => Mute(false),
        "brighter" => BrightnessStep(20),
        "dimmer" => BrightnessStep(-20),
        "dnd on" => Dnd(true),
        "dnd off" => Dnd(false),
        "pause" => Media("pause"),
        "play" => Media("play"),
        "next" => Media("next"),
        "previous" => Media("previous"),
        "shuffle" => Media("shuffle"),
        "repeat" => Media("repeat"),
        "time" => Ask("time"),
        "date" => Ask("date"),
        "weather" => Ask("weather"),
        "battery" => Ask("battery"),
        "playing" => Ask("playing"),
        "calendar" => Ask("calendar"),
        "claude" => Ask("claude"),
        "timer" => Ask("timer"),
        "help" => Ask("help"),
        "thanks" => Ask("thanks"),
        "name" => Ask("name"),
        "cancel timer" => CancelTimer,
        "desktop" => Shell("desktop"),
        "task manager" => Shell("taskManager"),
        "close active" => CloseActive,
        "lock" => Lock,
        "screenshot" => Screenshot,
        "center" => Panel("center"),
        "control" => Panel("control"),
        "open calendar" => Panel("calendar"),
        "settings" => Settings,
        "wifi on" => Radio("wifi", true),
        "wifi off" => Radio("wifi", false),
        "bluetooth on" => Radio("bluetooth", true),
        "bluetooth off" => Radio("bluetooth", false),
        "undo" => Undo,
        "cancel" => Cancel,
        _ => return None, // "none": just talk
    })
}

/// Learns to tell the requests apart from their examples: softmax regression on
/// the sentence vectors. Small enough to train when Ledge starts, and the same
/// every time.
struct Sorter {
    kinds: usize,
    /// kinds x (DIM + 1): a weight for each number in the vector, and a bias.
    weights: Vec<f32>,
}

impl Sorter {
    fn learn(data: &[(Vec<f32>, usize)], kinds: usize) -> Self {
        const W: usize = DIM + 1;
        let mut s = Sorter { kinds, weights: vec![0.0; kinds * W] };
        // A rare request counts as much as a common one.
        let mut count = vec![0f32; kinds];
        data.iter().for_each(|(_, k)| count[*k] += 1.0);
        let share: Vec<f32> = count.iter().map(|c| (data.len() as f32 / kinds as f32 / c.max(1.0)).sqrt()).collect();
        let (mut m, mut v) = (vec![0f32; kinds * W], vec![0f32; kinds * W]);
        for step in 1..=160 {
            let mut g: Vec<f32> = s.weights.iter().map(|w| w * 0.0015).collect();
            for (x, k) in data {
                let p = s.odds(x);
                for (c, p) in p.iter().enumerate() {
                    let e = (p - f32::from(c == *k)) * share[*k] / data.len() as f32 * kinds as f32;
                    let row = &mut g[c * W..(c + 1) * W];
                    row[..DIM].iter_mut().zip(x).for_each(|(g, x)| *g += e * x * SCALE);
                    row[DIM] += e;
                }
            }
            // Adam.
            let (a, b) = (1.0 - 0.9f32.powi(step), 1.0 - 0.999f32.powi(step));
            for i in 0..g.len() {
                m[i] = 0.9 * m[i] + 0.1 * g[i];
                v[i] = 0.999 * v[i] + 0.001 * g[i] * g[i];
                s.weights[i] -= 0.03 * (m[i] / a) / ((v[i] / b).sqrt() + 1e-8);
            }
        }
        s
    }

    /// How likely each kind is; adds up to 1.
    fn odds(&self, x: &[f32]) -> Vec<f32> {
        let mut o: Vec<f32> = self.weights.chunks_exact(DIM + 1).map(|w| w[..DIM].iter().zip(x).map(|(a, b)| a * b).sum::<f32>() * SCALE + w[DIM]).collect();
        debug_assert_eq!(o.len(), self.kinds);
        let top = o.iter().copied().fold(f32::MIN, f32::max);
        o.iter_mut().for_each(|v| *v = (*v - top).exp());
        let sum: f32 = o.iter().sum();
        o.iter_mut().for_each(|v| *v /= sum);
        o
    }
}

/// Vectors have length 1; larger numbers let the weights stay small.
const SCALE: f32 = 6.0;

pub struct Meaning {
    model: Sentences,
    labels: Vec<&'static str>,
    sorter: Sorter,
    known: Vec<(Vec<f32>, usize)>,
}

struct Guess {
    label: &'static str,
    /// How likely (0 to 1), and how near the nearest example of it is.
    sure: f32,
    near: f32,
}

/// Anything less certain is left alone.
const SURE: f32 = 0.45;
const NEAR: f32 = 0.45;

impl Meaning {
    fn load() -> Result<Self, String> {
        let model = Sentences::new()?;
        let all = examples();
        let mut known = Vec::new();
        for (k, (_, ps)) in all.iter().enumerate() {
            for p in ps {
                known.push((model.vector(p)?, k));
            }
        }
        Ok(Meaning { model, sorter: Sorter::learn(&known, all.len()), labels: all.iter().map(|(l, _)| *l).collect(), known })
    }

    /// The model, loaded once; None while its files aren't here.
    pub fn get() -> Option<&'static Meaning> {
        static M: OnceLock<Meaning> = OnceLock::new();
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        if M.get().is_none() && crate::models::ready() {
            match Meaning::load() {
                Ok(m) => _ = M.set(m),
                Err(e) => crate::voice::log_line(&format!("meaning model: {e}")),
            }
        }
        M.get()
    }

    fn guess(&self, text: &str) -> Option<Guess> {
        let v = self.model.vector(text).ok()?;
        let (k, sure) = self.sorter.odds(&v).into_iter().enumerate().max_by(|a, b| a.1.total_cmp(&b.1))?;
        let near = self.known.iter().filter(|(_, l)| *l == k).map(|(e, _)| e.iter().zip(&v).map(|(a, b)| a * b).sum::<f32>()).fold(0.0, f32::max);
        Some(Guess { label: self.labels[k], sure, near })
    }

    #[cfg(test)]
    pub fn explain(&self, text: &str) -> String {
        self.guess(text).map(|g| format!("{} sure {:.2} near {:.2}", g.label, g.sure, g.near)).unwrap_or_default()
    }

    pub fn understand(&self, text: &str) -> Option<Action> {
        let g = self.guess(text)?;
        let a = action(g.label)?;
        // Anything that would interrupt you has to be clearer still.
        let more = if crate::intent::risky(&a) { 0.15 } else { 0.0 };
        (g.sure >= SURE + more && g.near >= NEAR + more / 2.0).then_some(a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_words_like_bert() {
        let p = Pieces::load("[PAD]\nplay\n##ing\nun\n##able\n'\ns\nit");
        assert_eq!(p.split("Playing"), vec![101, 1, 2, 102]);
        assert_eq!(p.split("It’s unable"), vec![101, 7, 5, 6, 3, 4, 102]);
        assert_eq!(p.split("zebra"), vec![101, 100, 102]);
    }

    #[test]
    fn every_example_belongs_to_one_request() {
        let mut seen = HashMap::new();
        for (label, ps) in examples() {
            assert!(label == "none" || action(label).is_some(), "unknown label {label}");
            assert!(ps.len() >= 4, "{label} needs more examples");
            for p in ps {
                assert!(seen.insert(p.to_lowercase(), label).is_none(), "twice: {p}");
            }
        }
    }

    #[test]
    fn learns_to_tell_kinds_apart() {
        let point = |i: usize, j: usize| {
            let mut v = vec![0f32; DIM];
            (v[i], v[j]) = (0.95, 0.31);
            v
        };
        let data: Vec<_> = (0..30).map(|n| (point(n % 3, 10 + n), n % 3)).collect();
        let s = Sorter::learn(&data, 3);
        for k in 0..3 {
            let o = s.odds(&point(k, 99));
            assert!(o[k] > 0.8, "{k}: {o:?}");
        }
    }
}
