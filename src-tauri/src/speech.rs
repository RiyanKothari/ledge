//! The speech engine: sherpa-onnx (Apache-2.0) running two small models on this
//! PC. One spots "Hey Ledge" in the microphone stream (a 3.3 M parameter
//! keyword model), the other writes down what you said (Moonshine tiny, MIT).
//! Nothing is sent anywhere.
//!
//! The library is loaded from the `voice` folder next to ledge.exe when it's
//! first needed, so Ledge still starts if those files are missing.
//! `npm run voice:fetch` downloads them for a build.

use std::ffi::{CStr, CString, c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

type Str = *const c_char;
type Handle = *const c_void;

// The C API's config structs (sherpa-onnx v2.0.4). Zero means "not used".

#[repr(C)]
struct OnlineModel {
    transducer: [Str; 3],
    paraformer: [Str; 2],
    zipformer2_ctc: Str,
    tokens: Str,
    num_threads: i32,
    provider: Str,
    debug: i32,
    model_type: Str,
    modeling_unit: Str,
    bpe_vocab: Str,
    tokens_buf: Str,
    tokens_buf_size: i32,
    nemo_ctc: Str,
    tone_ctc: Str,
    kaldi: Str,
}

#[repr(C)]
struct SpotterConfig {
    sample_rate: i32,
    feature_dim: i32,
    model: OnlineModel,
    max_active_paths: i32,
    num_trailing_blanks: i32,
    keywords_score: f32,
    keywords_threshold: f32,
    keywords_file: Str,
    keywords_buf: Str,
    keywords_buf_size: i32,
}

#[repr(C)]
struct Whisper(Str, Str, Str, Str, i32, i32, i32);
#[repr(C)]
struct SenseVoice(Str, Str, i32);
#[repr(C)]
struct Canary(Str, Str, Str, Str, i32);
#[repr(C)]
struct FunAsr([Str; 6], i32, f32, f32, i32, Str, i32, Str);
#[repr(C)]
struct Qwen3([Str; 4], i32, i32, f32, f32, i32, Str);
#[repr(C)]
struct Cohere(Str, Str, Str, i32, i32);
#[repr(C)]
struct Moonshine {
    preprocessor: Str,
    encoder: Str,
    uncached_decoder: Str,
    cached_decoder: Str,
    merged_decoder: Str,
}

#[repr(C)]
struct OfflineModel {
    transducer: [Str; 3],
    paraformer: Str,
    nemo_ctc: Str,
    whisper: Whisper,
    tdnn: Str,
    tokens: Str,
    num_threads: i32,
    debug: i32,
    provider: Str,
    model_type: Str,
    modeling_unit: Str,
    bpe_vocab: Str,
    telespeech_ctc: Str,
    sense_voice: SenseVoice,
    moonshine: Moonshine,
    fire_red: [Str; 2],
    dolphin: Str,
    zipformer_ctc: Str,
    canary: Canary,
    wenet_ctc: Str,
    omnilingual: Str,
    medasr: Str,
    funasr: FunAsr,
    fire_red_ctc: Str,
    qwen3: Qwen3,
    cohere: Cohere,
    w2v_bert: Str,
    kaldi: Str,
}

#[repr(C)]
struct WriterConfig {
    sample_rate: i32,
    feature_dim: i32,
    model: OfflineModel,
    lm: Str,
    lm_scale: f32,
    decoding_method: Str,
    max_active_paths: i32,
    hotwords_file: Str,
    hotwords_score: f32,
    rule_fsts: Str,
    rule_fars: Str,
    blank_penalty: f32,
    homophones: [Str; 3],
    ctc_graph: Str,
    ctc_max_active: i32,
}

macro_rules! api {
    ($($name:ident = $symbol:literal: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        struct Api { $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }
        impl Api {
            fn load(dir: &Path) -> Result<Self, String> {
                use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
                use windows::core::{HSTRING, PCSTR};
                let open = |file: &str| unsafe {
                    LoadLibraryExW(&HSTRING::from(dir.join(file).as_os_str()), None, LOAD_WITH_ALTERED_SEARCH_PATH).map_err(|e| format!("{file}: {}", e.message()))
                };
                // By full path and first: Windows has an older onnxruntime.dll of its own.
                open("onnxruntime.dll")?;
                let lib = open("sherpa-onnx-c-api.dll")?;
                Ok(Api { $($name: unsafe {
                    let f = GetProcAddress(lib, PCSTR(concat!($symbol, "\0").as_ptr())).ok_or(concat!("missing ", $symbol))?;
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(f)
                },)* })
            }
        }
    };
}

api! {
    spotter_new = "SherpaOnnxCreateKeywordSpotter": fn(*const SpotterConfig) -> Handle;
    spotter_free = "SherpaOnnxDestroyKeywordSpotter": fn(Handle);
    stream_new = "SherpaOnnxCreateKeywordStream": fn(Handle) -> Handle;
    stream_free = "SherpaOnnxDestroyOnlineStream": fn(Handle);
    stream_feed = "SherpaOnnxOnlineStreamAcceptWaveform": fn(Handle, i32, *const f32, i32);
    stream_ready = "SherpaOnnxIsKeywordStreamReady": fn(Handle, Handle) -> i32;
    stream_step = "SherpaOnnxDecodeKeywordStream": fn(Handle, Handle);
    stream_reset = "SherpaOnnxResetKeywordStream": fn(Handle, Handle);
    hit_get = "SherpaOnnxGetKeywordResult": fn(Handle, Handle) -> *const Str;
    hit_free = "SherpaOnnxDestroyKeywordResult": fn(*const Str);
    writer_new = "SherpaOnnxCreateOfflineRecognizer": fn(*const WriterConfig) -> Handle;
    writer_free = "SherpaOnnxDestroyOfflineRecognizer": fn(Handle);
    clip_new = "SherpaOnnxCreateOfflineStream": fn(Handle) -> Handle;
    clip_free = "SherpaOnnxDestroyOfflineStream": fn(Handle);
    clip_feed = "SherpaOnnxAcceptWaveformOffline": fn(Handle, i32, *const f32, i32);
    clip_decode = "SherpaOnnxDecodeOfflineStream": fn(Handle, Handle);
    clip_json = "SherpaOnnxGetOfflineStreamResultAsJson": fn(Handle) -> Str;
    clip_json_free = "SherpaOnnxDestroyOfflineStreamResultJson": fn(Str);
}

fn dir() -> PathBuf {
    let near = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join("voice"))).unwrap_or_default();
    if cfg!(debug_assertions) && !near.join("onnxruntime.dll").exists() {
        return PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("voice");
    }
    near
}

fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| Api::load(&dir())).as_ref().map_err(Clone::clone)
}

/// Keeps C strings alive while a config that points at them is in use.
#[derive(Default)]
struct Strings(Vec<CString>);
impl Strings {
    fn add(&mut self, s: &str) -> Str {
        self.0.push(CString::new(s).unwrap_or_default());
        self.0.last().unwrap().as_ptr()
    }
    /// A model file, or an error naming what's missing (the C side would just abort).
    fn file(&mut self, name: &str) -> Result<Str, String> {
        let p = dir().join(name);
        if !p.is_file() {
            return Err(format!("voice\\{name} is missing: reinstall Ledge"));
        }
        Ok(self.add(&p.to_string_lossy()))
    }
}

pub const RATE: i32 = 16_000;

/// "Hey Ledge" and how it comes out in quick or accented speech: said in one
/// breath it is "hillage", "village", "hey letch". Pieces of words from the
/// model's own vocabulary.
const WAKE: [&str; 13] = [
    "▁HE Y ▁LE D GE",
    "▁HI ▁LE D GE",
    "▁HE LL O ▁LE D GE",
    "▁OKAY ▁LE D GE",
    "▁HE ▁LE D GE",
    "▁HE LE D GE",
    "▁HI LL AGE",
    "▁HE LL AGE",
    "▁VI LL AGE",
    "▁HE Y ▁LE T CH",
    "▁HE Y ▁LA T CH",
    "▁HE Y ▁LE G E",
    "▁HE Y ▁ ED GE",
];
/// Eager on purpose: ear.rs checks every hit with the second model.
const BOOST: f32 = 2.0;
const THRESHOLD: f32 = 0.1;

/// Listens for "Hey Ledge" in a stream of audio.
pub struct Spotter {
    api: &'static Api,
    spotter: Handle,
    stream: Handle,
}
unsafe impl Send for Spotter {}

impl Spotter {
    pub fn new() -> Result<Self, String> {
        let api = api()?;
        let mut s = Strings::default();
        let words = WAKE.iter().map(|w| format!("{w} :{BOOST} #{THRESHOLD} @{}", w.replace(' ', "").replace('▁', "_"))).collect::<Vec<_>>().join("\n");
        let mut c: SpotterConfig = unsafe { std::mem::zeroed() };
        (c.sample_rate, c.feature_dim) = (RATE, 80);
        c.model.transducer = [s.file("wake-encoder.onnx")?, s.file("wake-decoder.onnx")?, s.file("wake-joiner.onnx")?];
        c.model.tokens = s.file("wake-tokens.txt")?;
        c.model.num_threads = 1;
        c.model.provider = s.add("cpu");
        (c.max_active_paths, c.num_trailing_blanks) = (8, 1);
        (c.keywords_score, c.keywords_threshold) = (1.0, 0.25);
        c.keywords_buf = s.add(&words);
        c.keywords_buf_size = words.len() as i32;
        unsafe {
            let spotter = (api.spotter_new)(&c);
            if spotter.is_null() {
                return Err("the wake word model didn't load".into());
            }
            Ok(Spotter { api, spotter, stream: (api.stream_new)(spotter) })
        }
    }

    /// Hears more audio; true when "Hey Ledge" was just said.
    pub fn hear(&mut self, x: &[f32]) -> bool {
        let mut hit = false;
        unsafe {
            (self.api.stream_feed)(self.stream, RATE, x.as_ptr(), x.len() as i32);
            while (self.api.stream_ready)(self.spotter, self.stream) != 0 {
                (self.api.stream_step)(self.spotter, self.stream);
                let r = (self.api.hit_get)(self.spotter, self.stream);
                if !r.is_null() {
                    // The first field is the keyword; empty when nothing was heard.
                    if !(*r).is_null() && **r != 0 {
                        hit = true;
                        (self.api.stream_reset)(self.spotter, self.stream);
                    }
                    (self.api.hit_free)(r);
                }
            }
        }
        hit
    }

    /// Forgets what it heard so far.
    pub fn restart(&mut self) {
        unsafe {
            (self.api.stream_free)(self.stream);
            self.stream = (self.api.stream_new)(self.spotter);
        }
    }
}

impl Drop for Spotter {
    fn drop(&mut self) {
        unsafe {
            (self.api.stream_free)(self.stream);
            (self.api.spotter_free)(self.spotter);
        }
    }
}

/// Writes down a clip of speech.
pub struct Writer {
    api: &'static Api,
    handle: Handle,
}
unsafe impl Send for Writer {}

impl Writer {
    pub fn new() -> Result<Self, String> {
        let api = api()?;
        let mut s = Strings::default();
        let mut c: WriterConfig = unsafe { std::mem::zeroed() };
        (c.sample_rate, c.feature_dim) = (RATE, 80);
        c.model.moonshine.encoder = s.file("words-encoder.ort")?;
        c.model.moonshine.merged_decoder = s.file("words-decoder.ort")?;
        c.model.tokens = s.file("words-tokens.txt")?;
        c.model.num_threads = 2;
        c.model.provider = s.add("cpu");
        c.decoding_method = s.add("greedy_search");
        let handle = unsafe { (api.writer_new)(&c) };
        if handle.is_null() { Err("the speech model didn't load".into()) } else { Ok(Writer { api, handle }) }
    }

    pub fn write(&self, x: &[f32]) -> String {
        unsafe {
            let clip = (self.api.clip_new)(self.handle);
            (self.api.clip_feed)(clip, RATE, x.as_ptr(), x.len() as i32);
            (self.api.clip_decode)(self.handle, clip);
            let j = (self.api.clip_json)(clip);
            let text = if j.is_null() {
                String::new()
            } else {
                let v: serde_json::Value = serde_json::from_slice(CStr::from_ptr(j).to_bytes()).unwrap_or_default();
                (self.api.clip_json_free)(j);
                v["text"].as_str().unwrap_or_default().trim().to_string()
            };
            (self.api.clip_free)(clip);
            text
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        unsafe { (self.api.writer_free)(self.handle) }
    }
}
