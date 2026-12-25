//! Voice match: recognises *your* "Hey Ledge" from samples of your voice, which
//! you give by saying it three times (Settings > Voice, or the welcome tour).
//!
//! Two parts. `Identity` asks "is this you?": a voiceprint model compares who is
//! talking with your samples. `Matcher` asks "is this how you say it?": a wake
//! word model is generic, and a quick or accented "Hey Ledge" can come out as
//! "village", so this compares the microphone stream with your samples using
//! dynamic time warping. Samples live in %APPDATA%\Ledge\voice\*.wav; Ledge adds
//! one now and then when it had to work to recognise you. Nothing is uploaded.

use crate::config;
use crate::speech::Printer;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

pub const SR: usize = 16_000;
const HOP: usize = 160; // 10 ms
const WIN: usize = 400; // 25 ms
const NFFT: usize = 512;
const NMEL: usize = 20;
const NCEP: usize = 12;
const WINDOW_FRAMES: usize = 120; // 1.2 s compared each check
const MAX_AUTO: usize = 9;

pub type Frame = [f64; NCEP];

// ---------- features ----------

struct Dsp {
    hamming: Vec<f64>,
    mel: Vec<Vec<(usize, f64)>>,
    dct: Vec<[f64; NMEL]>,
}

fn dsp() -> &'static Dsp {
    static D: std::sync::OnceLock<Dsp> = std::sync::OnceLock::new();
    D.get_or_init(|| {
        let hamming = (0..WIN).map(|n| 0.54 - 0.46 * (2.0 * std::f64::consts::PI * n as f64 / (WIN - 1) as f64).cos()).collect();
        let m = |h: f64| 2595.0 * (1.0 + h / 700.0).log10();
        let im = |v: f64| 700.0 * (10f64.powf(v / 2595.0) - 1.0);
        let (lo, hi) = (m(100.0), m(4000.0));
        let bins: Vec<usize> =
            (0..NMEL + 2).map(|i| (((NFFT + 1) as f64) * im(lo + (hi - lo) * i as f64 / (NMEL + 1) as f64) / SR as f64).floor() as usize).collect();
        let mel = (1..=NMEL)
            .map(|i| {
                let (l, c, r) = (bins[i - 1], bins[i], bins[i + 1]);
                let mut f = Vec::new();
                for k in l..c {
                    f.push((k, (k - l) as f64 / (c - l).max(1) as f64));
                }
                for k in c..r {
                    f.push((k, (r - k) as f64 / (r - c).max(1) as f64));
                }
                f
            })
            .collect();
        let dct = (1..=NCEP)
            .map(|k| {
                let mut row = [0.0; NMEL];
                for (n, v) in row.iter_mut().enumerate() {
                    *v = (std::f64::consts::PI * k as f64 * (n as f64 + 0.5) / NMEL as f64).cos();
                }
                row
            })
            .collect();
        Dsp { hamming, mel, dct }
    })
}

/// In-place radix-2 FFT (re, im), n a power of two.
fn fft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * std::f64::consts::PI / len as f64;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (ang * k as f64).sin_cos();
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len <<= 1;
    }
}

/// MFCC (c1..c12) and log energy for one 25 ms frame of pre-emphasised samples.
fn frame_features(x: &[f64]) -> (Frame, f64) {
    let d = dsp();
    let mut re = vec![0.0; NFFT];
    let mut im = vec![0.0; NFFT];
    for i in 0..WIN {
        re[i] = x[i] * d.hamming[i];
    }
    fft(&mut re, &mut im);
    let pow: Vec<f64> = (0..=NFFT / 2).map(|k| re[k] * re[k] + im[k] * im[k]).collect();
    let mel: Vec<f64> = d.mel.iter().map(|f| (f.iter().map(|&(k, w)| w * pow[k]).sum::<f64>() + 2e4).ln()).collect();
    let mut out = [0.0; NCEP];
    for (k, row) in d.dct.iter().enumerate() {
        out[k] = row.iter().zip(&mel).map(|(a, b)| a * b).sum();
    }
    (out, (pow.iter().sum::<f64>() + 1.0).ln())
}

/// Features for a whole signal (samples on the 16-bit scale).
pub fn features(x: &[f64]) -> (Vec<Frame>, Vec<f64>) {
    if x.len() < WIN {
        return (Vec::new(), Vec::new());
    }
    let mut p = Vec::with_capacity(x.len());
    p.push(x[0]);
    for i in 1..x.len() {
        p.push(x[i] - 0.97 * x[i - 1]);
    }
    (0..=(p.len() - WIN) / HOP).map(|f| frame_features(&p[f * HOP..f * HOP + WIN])).unzip()
}

fn percentile(v: &[f64], q: f64) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    s.get(((s.len() as f64 - 1.0) * q) as usize).copied().unwrap_or(0.0)
}

/// Voiced frames: about 9 dB over the noise floor.
fn voiced(e: &[f64], floor: f64) -> Vec<bool> {
    e.iter().map(|&v| v > floor + 2.0).collect()
}

fn mean_normalise(f: &[Frame], mask: &[bool]) -> Vec<Frame> {
    let n = mask.iter().filter(|&&v| v).count().max(1) as f64;
    let mut mu = [0.0; NCEP];
    for (fr, &m) in f.iter().zip(mask) {
        if m {
            for k in 0..NCEP {
                mu[k] += fr[k] / n;
            }
        }
    }
    f.iter().map(|fr| std::array::from_fn(|k| fr[k] - mu[k])).collect()
}

/// Deterministic low-level noise, like a real microphone's floor.
fn with_noise(x: &[f64], lead: f64, tail: f64) -> Vec<f64> {
    let mut s = vec![0.0; (lead * SR as f64) as usize];
    s.extend_from_slice(x);
    s.extend(std::iter::repeat_n(0.0, (tail * SR as f64) as usize));
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut rnd = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    for v in &mut s {
        let (u1, u2) = (rnd().max(1e-12), rnd());
        *v += 8.0 * (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos();
    }
    s
}

/// A template from one clip of you saying the wake phrase: voiced part only, mean-normalised.
pub fn template(clip: &[f64]) -> Option<Vec<Frame>> {
    let (f, e) = features(&with_noise(clip, 0.2, 0.2));
    let v = voiced(&e, percentile(&e, 0.1));
    let first = v.iter().position(|&b| b)?;
    let last = v.iter().rposition(|&b| b)?;
    (last - first >= 25).then(|| mean_normalise(&f[first..=last], &v[first..=last]))
}

/// Template vs window: the match may start anywhere and must end at the window's
/// last frame. Mean frame distance along the path; slope limited (no two
/// non-diagonal steps in a row).
pub fn dtw_end(t: &[Frame], q: &[Frame]) -> f64 {
    let (tn, qn) = (t.len(), q.len());
    if tn < 2 || qn < 2 {
        return f64::INFINITY;
    }
    let dist = |i: usize, j: usize| t[i].iter().zip(&q[j]).map(|(a, b)| (a - b) * (a - b)).sum::<f64>().sqrt();
    // (cost, length) for arrival by a diagonal step [0] or another step [1]
    let mut prev = vec![[(f64::INFINITY, 1.0); 2]; qn];
    for (j, p) in prev.iter_mut().enumerate() {
        p[0] = (dist(0, j), 1.0);
    }
    let mean = |(c, l): (f64, f64)| c / l;
    for i in 1..tn {
        let mut cur = vec![[(f64::INFINITY, 1.0); 2]; qn];
        for j in 1..qn {
            let c = dist(i, j);
            let d = if mean(prev[j - 1][0]) <= mean(prev[j - 1][1]) { prev[j - 1][0] } else { prev[j - 1][1] };
            cur[j][0] = (d.0 + c, d.1 + 1.0);
            let (v, h) = (prev[j][0], cur[j - 1][0]);
            let o = if mean(v) <= mean(h) { v } else { h };
            cur[j][1] = (o.0 + c, o.1 + 1.0);
        }
        prev = cur;
    }
    mean(prev[qn - 1][0]).min(mean(prev[qn - 1][1]))
}

/// The best score of `templates` against windows ending every 100 ms in a stream.
pub fn best_in_stream(templates: &[Vec<Frame>], x: &[f64]) -> f64 {
    let (f, e) = features(&with_noise(x, 0.5, 0.6));
    let v = voiced(&e, percentile(&e, 0.1));
    let mut best = f64::INFINITY;
    let mut end = 40;
    while end <= f.len() {
        best = best.min(score_window(templates, &f, &v, end));
        end += 10;
    }
    best
}

/// Score for the window ending at `end` (exclusive), or infinity if it isn't speech ending now.
fn score_window(templates: &[Vec<Frame>], f: &[Frame], v: &[bool], end: usize) -> f64 {
    let a = end.saturating_sub(WINDOW_FRAMES);
    if v[a..end].iter().filter(|&&b| b).count() < 25 || !v[end.saturating_sub(15)..end].iter().any(|&b| b) {
        return f64::INFINITY;
    }
    let w = mean_normalise(&f[a..end], &v[a..end]);
    templates.iter().map(|t| dtw_end(t, &w)).fold(f64::INFINITY, f64::min)
}

/// Thresholds from your own samples (each scored against the others):
/// strong = wakes Ledge on its own; weak = vouches for Windows' guess.
pub fn calibrate(clips: &[Vec<f64>]) -> Option<(f64, f64)> {
    if clips.len() < 3 {
        return None;
    }
    let temps: Vec<Option<Vec<Frame>>> = clips.iter().map(|c| template(c)).collect();
    let mut own: Vec<f64> = (0..clips.len())
        .filter_map(|i| {
            let others: Vec<Vec<Frame>> = temps.iter().enumerate().filter(|(k, t)| *k != i && t.is_some()).map(|(_, t)| t.clone().unwrap()).collect();
            let s = best_in_stream(&others, &clips[i]);
            s.is_finite().then_some(s)
        })
        .collect();
    if own.len() < 3 {
        return None;
    }
    own.sort_by(|a, b| a.total_cmp(b));
    let median = own[own.len() / 2];
    let worst = *own.last().unwrap();
    let strong = median + 0.6;
    // Background sound scored ~15.9-16.2 live, so vouching stays close to the wake line.
    Some((strong, (worst + 0.4).min(strong + 0.8)))
}

// ---------- samples on disk ----------

pub fn dir() -> PathBuf {
    if let Some(d) = std::env::var_os("LEDGE_VOICE_DIR") {
        return d.into();
    }
    config::dir().join("voice")
}

pub fn read_wav(p: &Path) -> Option<Vec<f64>> {
    let b = std::fs::read(p).ok()?;
    if b.len() < 44 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return None;
    }
    let (mut i, mut ch, mut rate, mut bits) = (12, 1u16, 0u32, 0u16);
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let len = u32::from_le_bytes(b[i + 4..i + 8].try_into().ok()?) as usize;
        let body = &b[i + 8..(i + 8 + len).min(b.len())];
        if id == b"fmt " && body.len() >= 16 {
            ch = u16::from_le_bytes([body[2], body[3]]);
            rate = u32::from_le_bytes(body[4..8].try_into().ok()?);
            bits = u16::from_le_bytes([body[14], body[15]]);
        } else if id == b"data" {
            if rate as usize != SR || bits != 16 || ch == 0 {
                return None;
            }
            let frames = body.len() / (2 * ch as usize);
            return Some(
                (0..frames)
                    .map(|f| (0..ch as usize).map(|c| i16::from_le_bytes([body[(f * ch as usize + c) * 2], body[(f * ch as usize + c) * 2 + 1]]) as f64).sum::<f64>() / ch as f64)
                    .collect(),
            );
        }
        i += 8 + len + (len & 1);
    }
    None
}

pub fn write_wav(p: &Path, x: &[f64]) -> std::io::Result<()> {
    let data: Vec<u8> = x.iter().flat_map(|v| (v.round().clamp(-32768.0, 32767.0) as i16).to_le_bytes()).collect();
    let mut b = Vec::with_capacity(44 + data.len());
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&(SR as u32).to_le_bytes());
    b.extend_from_slice(&(SR as u32 * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.extend_from_slice(&data);
    std::fs::write(p, b)
}

struct Model {
    templates: Vec<Vec<Frame>>,
    strong: f64,
    weak: f64,
}

static MODEL: Mutex<Option<Model>> = Mutex::new(None);

fn sample_files() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir())
        .map(|r| r.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("wav"))).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// (Re)builds the model from the samples folder. Returns how many samples it uses.
pub fn reload() -> usize {
    let clips: Vec<Vec<f64>> = sample_files().iter().filter_map(|p| read_wav(p)).collect();
    let templates: Vec<Vec<Frame>> = clips.iter().filter_map(|c| template(c)).collect();
    let model = calibrate(&clips).map(|(strong, weak)| Model { templates: templates.clone(), strong, weak });
    let n = templates.len();
    match &model {
        Some(m) => log(&format!("voice match ready: {n} samples, wake under {:.2}, vouch under {:.2}", m.strong, m.weak)),
        None => log(&format!("voice match off: needs 3 clear samples in {} (has {n})", dir().display())),
    }
    *MODEL.lock().unwrap_or_else(|e| e.into_inner()) = model;
    VERSION.fetch_add(1, Ordering::SeqCst);
    n
}

/// Goes up whenever the samples change.
static VERSION: AtomicU32 = AtomicU32::new(0);

pub fn version() -> u32 {
    VERSION.load(Ordering::SeqCst)
}

// ---------- is it you? ----------

/// Your voiceprint: the average of your samples' prints.
pub struct Identity {
    printer: Printer,
    centre: Option<Vec<f32>>,
    version: u32,
}

/// At least this alike counts as you. In tests the same voice scored 0.50 or
/// more (usually 0.73), other voices 0.38 at most (usually 0.28).
pub const YOU: f32 = 0.45;
/// Enough when the words were clearly "Hey Ledge" too (a cold, a whisper, across the room).
pub const MAYBE_YOU: f32 = 0.40;
/// Enough even if it only vaguely sounded like your "Hey Ledge".
pub const SURELY_YOU: f32 = 0.55;

/// Just the speech in a clip. Silence around half a second of words drowns out
/// whose voice it is, so it has to go, from the samples and from what's heard.
fn speech_in(clip: &[f32]) -> &[f32] {
    const N: usize = SR / 50; // 20 ms
    let level: Vec<f32> = clip.chunks_exact(N).map(|c| (c.iter().map(|v| v * v).sum::<f32>() / N as f32).sqrt()).collect();
    let mut by_size = level.clone();
    by_size.sort_by(f32::total_cmp);
    let Some(top) = by_size.get(by_size.len() * 9 / 10) else { return clip };
    let loud = |v: &f32| *v > top * 0.06; // within 24 dB of the loudest
    match (level.iter().position(loud), level.iter().rposition(loud)) {
        (Some(a), Some(b)) if b - a >= 12 => &clip[a * N..(b + 1) * N],
        _ => clip,
    }
}

impl Identity {
    pub fn new() -> Result<Self, String> {
        let mut me = Identity { printer: Printer::new()?, centre: None, version: 0 };
        me.refresh();
        Ok(me)
    }

    /// Picks up new samples.
    pub fn refresh(&mut self) {
        let now = version();
        if self.version == now && self.centre.is_some() {
            return;
        }
        self.version = now;
        let clips: Vec<Vec<f32>> = sample_files().iter().filter_map(|p| read_wav(p)).map(|c| c.iter().map(|v| (*v / 32768.0) as f32).collect()).collect();
        self.centre = if clips.len() >= 3 { self.centre_of(&clips) } else { None };
    }

    fn centre_of(&self, clips: &[Vec<f32>]) -> Option<Vec<f32>> {
        let prints: Vec<Vec<f32>> = clips.iter().filter_map(|c| self.printer.print(speech_in(c))).collect();
        let mut sum = vec![0f32; prints.first()?.len()];
        prints.iter().for_each(|p| sum.iter_mut().zip(p).for_each(|(a, b)| *a += b));
        let len = sum.iter().map(|a| a * a).sum::<f32>().sqrt().max(1e-9);
        sum.iter_mut().for_each(|a| *a /= len);
        Some(sum)
    }

    /// You've given samples.
    pub fn known(&self) -> bool {
        self.centre.is_some()
    }

    /// How much `clip` sounds like the person in `others`.
    pub fn alike(&self, others: &[Vec<f32>], clip: &[f32]) -> Option<f32> {
        let p = self.printer.print(speech_in(clip))?;
        Some(self.centre_of(others)?.iter().zip(&p).map(|(a, b)| a * b).sum())
    }

    /// How much the voice in `clip` is yours (-1 to 1); None until you've given samples.
    pub fn score(&self, clip: &[f32]) -> Option<f32> {
        let centre = self.centre.as_ref()?;
        let (a, b) = phrase(clip).unwrap_or((0, clip.len()));
        let p = self.printer.print(speech_in(&clip[a..b]))?;
        Some(p.iter().zip(centre).map(|(x, y)| x * y).sum())
    }
}

/// Where the last thing said in `clip` starts and ends, bridging gaps under 250 ms.
pub fn phrase(clip: &[f32]) -> Option<(usize, usize)> {
    let audio: Vec<f64> = clip.iter().map(|v| *v as f64 * 32768.0).collect();
    if audio.len() < SR / 2 {
        return None;
    }
    let (_, e) = features(&audio);
    let v = voiced(&e, percentile(&e, 0.1));
    let end = v.iter().rposition(|&b| b)?;
    let (mut start, mut gap) = (end, 0);
    for i in (0..end).rev() {
        if v[i] {
            start = i;
            gap = 0;
        } else {
            gap += 1;
            if gap > 25 {
                break;
            }
        }
    }
    (end - start >= 25).then(|| ((start * HOP).saturating_sub(SR / 20), (end * HOP + WIN + SR / 20).min(audio.len())))
}

/// Your three answers to "say Hey Ledge", in place of any earlier samples.
pub fn enrol(clips: &[Vec<f32>]) -> Result<(), String> {
    let d = dir();
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let old = sample_files();
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    for (i, c) in clips.iter().enumerate() {
        let audio: Vec<f64> = c.iter().map(|v| *v as f64 * 32768.0).collect();
        write_wav(&d.join(format!("me-{stamp}-{}.wav", i + 1)), &audio).map_err(|e| e.to_string())?;
    }
    // Only now that the new ones are safely there.
    old.iter().for_each(|p| _ = std::fs::remove_file(p));
    reload();
    Ok(())
}

/// Forgets your voice.
pub fn forget() {
    sample_files().iter().for_each(|p| _ = std::fs::remove_file(p));
    reload();
}

pub fn sample_count() -> usize {
    sample_files().len()
}

fn log(s: &str) {
    crate::voice::log_line(s);
}

// ---------- live listening ----------

pub fn ensure_loaded() {
    if MODEL.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
        reload();
    }
}

/// Compares a live stream with your samples.
#[derive(Default)]
pub struct Matcher {
    pending: Vec<f64>, // pre-emphasised samples not yet framed
    last_raw: f64,
    feats: Vec<Frame>,
    energy: Vec<f64>,
    since_check: usize,
    rest: usize,
}

impl Matcher {
    /// Hears more audio (-1 to 1). On a match: (a strong one, its score).
    pub fn hear(&mut self, x: &[f32]) -> Option<(bool, f64)> {
        for v in x {
            let v = *v as f64 * 32768.0;
            self.pending.push(v - 0.97 * self.last_raw);
            self.last_raw = v;
        }
        while self.pending.len() >= WIN {
            let (f, e) = frame_features(&self.pending[..WIN]);
            self.feats.push(f);
            self.energy.push(e);
            self.pending.drain(..HOP);
            self.since_check += 1;
            self.rest = self.rest.saturating_sub(1);
        }
        // 3 s of frames, for the noise floor.
        let cut = self.feats.len().saturating_sub(300);
        self.feats.drain(..cut);
        self.energy.drain(..cut);
        if self.since_check < 10 || self.feats.len() < 40 || self.rest > 0 {
            return None;
        }
        self.since_check = 0;
        let model = MODEL.lock().unwrap_or_else(|e| e.into_inner());
        let m = model.as_ref()?;
        let v = voiced(&self.energy, percentile(&self.energy, 0.1));
        let s = score_window(&m.templates, &self.feats, &v, self.feats.len());
        if s >= m.weak {
            return None;
        }
        let strong = s < m.strong;
        self.rest = if strong { 200 } else { 60 };
        Some((strong, s))
    }
}

/// Saves a "Hey Ledge" (if the clip ends in a short phrase) as a new sample, keeping at most MAX_AUTO learned ones, and rebuilds the model.
pub fn learn(clip: &[f32]) -> bool {
    let audio: Vec<f64> = clip.iter().map(|v| *v as f64 * 32768.0).collect();
    let Some((a, b)) = phrase(clip).filter(|(a, b)| (SR * 3 / 10..=SR * 14 / 10).contains(&(b - a))) else { return false };
    let _ = std::fs::create_dir_all(dir());
    let name = format!("learned-{}.wav", chrono::Local::now().format("%Y%m%d-%H%M%S"));
    if write_wav(&dir().join(&name), &audio[a..b]).is_err() {
        return false;
    }
    let mut learned: Vec<PathBuf> = sample_files().into_iter().filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("learned-"))).collect();
    while learned.len() > MAX_AUTO {
        let _ = std::fs::remove_file(learned.remove(0));
    }
    log(&format!("voice match learned a new sample ({name})"));
    reload();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f64, secs: f64) -> Vec<f64> {
        (0..(secs * SR as f64) as usize).map(|i| 3000.0 * (2.0 * std::f64::consts::PI * freq * i as f64 / SR as f64).sin()).collect()
    }

    #[test]
    fn fft_matches_a_known_tone() {
        let mut re: Vec<f64> = (0..NFFT).map(|i| (2.0 * std::f64::consts::PI * 8.0 * i as f64 / NFFT as f64).cos()).collect();
        let mut im = vec![0.0; NFFT];
        fft(&mut re, &mut im);
        let peak = (0..NFFT / 2).max_by(|&a, &b| (re[a].hypot(im[a])).total_cmp(&re[b].hypot(im[b]))).unwrap();
        assert_eq!(peak, 8);
    }

    #[test]
    fn wav_round_trips() {
        let p = std::env::temp_dir().join("ledge-voicematch-test.wav");
        let x = tone(440.0, 0.1);
        write_wav(&p, &x).unwrap();
        let y = read_wav(&p).unwrap();
        assert_eq!(x.len(), y.len());
        assert!((x[100] - y[100]).abs() < 1.0);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn same_sound_matches_closer_than_a_different_one() {
        // a rising then falling sweep vs a flat tone
        let sweep: Vec<f64> = (0..SR * 6 / 10)
            .map(|i| {
                let t = i as f64 / SR as f64;
                let f = 300.0 + 1500.0 * (std::f64::consts::PI * t / 0.6).sin();
                3000.0 * (2.0 * std::f64::consts::PI * f * t).sin()
            })
            .collect();
        let t = template(&sweep).expect("template");
        assert!(best_in_stream(&[t.clone()], &sweep) < best_in_stream(&[t], &tone(700.0, 0.6)));
    }

    #[test]
    fn finds_the_phrase_in_a_clip() {
        let mut x = vec![0f64; SR / 2];
        x.extend(tone(500.0, 0.6));
        x.extend(vec![0f64; SR / 2]);
        let x: Vec<f32> = x.iter().enumerate().map(|(i, v)| (*v / 32768.0) as f32 + if i % 2 == 0 { 1e-4 } else { -1e-4 }).collect();
        let (a, b) = phrase(&x).expect("a phrase");
        assert!((SR * 4 / 10..=SR / 2).contains(&a) && (SR * 11 / 10..=SR * 13 / 10).contains(&b), "{a} {b}");
        assert_eq!(phrase(&vec![0.0; SR]), None);
    }

    #[test]
    fn leaves_only_the_speech() {
        let mut x = vec![0.0001f32; SR];
        x.extend(tone(500.0, 0.5).iter().map(|v| (*v / 32768.0) as f32));
        x.extend(vec![0.0f32; SR / 2]);
        let n = speech_in(&x).len();
        assert!((SR * 48 / 100..=SR * 54 / 100).contains(&n), "{n}");
        assert_eq!(speech_in(&[]).len(), 0);
    }

    /// How sure Ledge is that the WAVs in LEDGE_CLIPS are you, each of your own
    /// samples against the others.
    #[test]
    #[ignore]
    fn live_identity() {
        let me = Identity::new().expect("models");
        let read = |p: &Path| read_wav(p).map(|c| c.iter().map(|v| (*v / 32768.0) as f32).collect::<Vec<f32>>());
        let own: Vec<_> = sample_files().iter().filter_map(|p| read(p)).collect();
        for i in 0..own.len() {
            let others: Vec<_> = own.iter().enumerate().filter(|(k, _)| *k != i).map(|(_, c)| c.clone()).collect();
            let c = me.centre_of(&others).unwrap();
            let p = me.printer.print(speech_in(&own[i])).unwrap();
            println!("OWN {:.3}", p.iter().zip(&c).map(|(a, b)| a * b).sum::<f32>());
        }
        let mut s: Vec<f32> = std::env::var("LEDGE_CLIPS").unwrap().split(';').flat_map(|d| std::fs::read_dir(d).unwrap().flatten()).filter_map(|e| me.score(&read(&e.path())?)).collect();
        s.sort_by(f32::total_cmp);
        println!("OTHERS {} clips, median {:.3}, highest {:.3}", s.len(), s[s.len() / 2], s[s.len() - 1]);
    }

    /// Scores the samples in %APPDATA%\Ledge\voice and any WAVs in LEDGE_VOICE_NEG.
    /// `cargo test --release --lib voicematch::tests::live_samples -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_samples() {
        let files = sample_files();
        let clips: Vec<Vec<f64>> = files.iter().filter_map(|p| read_wav(p)).collect();
        println!("{} samples", clips.len());
        let (strong, weak) = calibrate(&clips).expect("needs 3 samples");
        println!("wake under {strong:.2}, vouch under {weak:.2}");
        let temps: Vec<Vec<Frame>> = clips.iter().filter_map(|c| template(c)).collect();
        if let Ok(d) = std::env::var("LEDGE_VOICE_NEG") {
            let mut worst = f64::INFINITY;
            let mut false_wakes = 0;
            for e in std::fs::read_dir(d).unwrap().flatten() {
                if let Some(x) = read_wav(&e.path()) {
                    let s = best_in_stream(&temps, &x);
                    worst = worst.min(s);
                    if s < strong {
                        false_wakes += 1;
                        println!("  would wake: {} {s:.2}", e.path().display());
                    }
                }
            }
            println!("closest other speech {worst:.2}; false wakes {false_wakes}");
        }
    }
}

