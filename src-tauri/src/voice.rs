//! Voice: say "Hey Ledge, what's the weather?" (or press the hotkey / the dock's
//! mic and just ask). Ledge answers questions out loud (time, date, weather,
//! battery, what's playing, your next event, Claude usage, timers) and runs
//! commands: "open WhatsApp", "pause", "volume forty", "Wi-Fi off"...
//!
//! ear.rs hears, speech.rs writes it down, intent.rs and meaning.rs work out what
//! you meant; this file does it (after asking, before it closes anything), can
//! take it back, and shows the card. All of it runs on this PC. What was
//! heard is written to `%APPDATA%\Ledge\voice.log` for troubleshooting.

use crate::ear::{self, Event};
use crate::intent::{self, Action, Phrasebook, Understood, risky};
use crate::meaning::Meaning;
use crate::{appbar, claude_web, config, controls, glass, hub, quiet, shell, system, winwatch};
use chrono::{Datelike, Local, TimeZone};
use serde::Serialize;
use serde_json::Value;
use std::io::Write as _;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use windows::core::HSTRING;

#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct VoiceState {
    /// "listening", "thinking", "ask", "done", "unknown", "error", "teach"
    pub state: String,
    pub heard: String,
    pub said: String,
    pub detail: String,
    /// mic, clock, calendar, weather, battery, music, timer, check, help, lock, claude
    pub icon: String,
    /// The change can be taken back.
    pub undo: bool,
    /// Teaching Ledge your voice: takes so far.
    pub takes: usize,
}

/// What Ledge shows (and maybe says) after a command.
#[derive(Default, Debug, PartialEq)]
pub struct Reply {
    pub said: String,
    pub detail: String,
    pub icon: &'static str,
    /// Spoken out loud (when "Speak answers" is on).
    pub speak: Option<String>,
    pub undo: bool,
    pub takes: usize,
}

fn reply(said: impl Into<String>, icon: &'static str) -> Reply {
    Reply { said: said.into(), icon, ..Default::default() }
}

fn answer(said: impl Into<String>, detail: impl Into<String>, icon: &'static str, speak: impl Into<String>) -> Reply {
    Reply { said: said.into(), detail: detail.into(), icon, speak: Some(speak.into()), ..Default::default() }
}

/// Bumped whenever the card shows something new, so an older "hide" can't close it.
static CARD: AtomicU64 = AtomicU64::new(0);

fn publish(app: &AppHandle, state: &str, heard: &str, r: &Reply) {
    CARD.fetch_add(1, Ordering::SeqCst);
    let _ = app.emit_to(
        "voice",
        "voice",
        VoiceState { state: state.into(), heard: heard.into(), said: r.said.clone(), detail: r.detail.clone(), icon: r.icon.into(), undo: r.undo, takes: r.takes },
    );
}

// ---------- answers ----------

fn clock(ms: i64) -> String {
    let Some(t) = Local.timestamp_millis_opt(ms).single() else { return String::new() };
    if config::get().clock24 { t.format("%H:%M").to_string() } else { t.format("%-I:%M %p").to_string() }
}

fn day_name(ms: i64) -> String {
    Local.timestamp_millis_opt(ms).single().map(|t| t.format("%A, %-d %B").to_string()).unwrap_or_default()
}

fn duration_words(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    let part = |n: u64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    match (h, m) {
        (0, 0) => part(s, "second"),
        (0, _) if s >= 30 && m < 5 => format!("{} and {}", part(m, "minute"), part(s, "second")),
        (0, _) => part(m, "minute"),
        (_, 0) => part(h, "hour"),
        _ => format!("{} {}", part(h, "hour"), part(m, "minute")),
    }
}

/// (shown, spoken) for an Open-Meteo weather code.
fn weather_words(code: i64) -> (&'static str, &'static str) {
    match code {
        0 => ("Clear", "clear"),
        1 => ("Mostly clear", "mostly clear"),
        2 => ("Partly cloudy", "partly cloudy"),
        3 => ("Cloudy", "cloudy"),
        45 | 48 => ("Foggy", "foggy"),
        51..=57 => ("Drizzle", "drizzling"),
        61..=67 => ("Rain", "raining"),
        71..=77 => ("Snow", "snowing"),
        80..=82 => ("Showers", "showery"),
        85 | 86 => ("Snow showers", "snowy"),
        95..=99 => ("Thunderstorms", "stormy"),
        _ => ("", ""),
    }
}

fn round(v: &Value) -> Option<i64> {
    v.as_f64().map(|f| f.round() as i64)
}

pub fn weather_reply(w: Option<&Value>) -> Reply {
    let Some(w) = w.filter(|w| w["configured"].as_bool() == Some(true)) else {
        return answer("Weather isn't set up", "Add your city in Ledge settings", "weather", "Add your city in Ledge settings and I'll tell you the weather.");
    };
    let Some(t) = round(&w["temp"]) else {
        return answer("Weather isn't available", w["error"].as_str().unwrap_or("Try again in a minute"), "weather", "I couldn't get the weather right now.");
    };
    let place = w["place"].as_str().unwrap_or("");
    let (shown, said) = weather_words(w["code"].as_i64().unwrap_or(-1));
    let mut detail = place.to_string();
    let mut speak = if said.is_empty() { format!("It's {t} degrees") } else { format!("It's {t} degrees and {said}") };
    if !place.is_empty() {
        speak += &format!(" in {place}");
    }
    if let (Some(h), Some(l)) = (round(&w["high"]), round(&w["low"])) {
        detail += &format!("{}High {h}°  Low {l}°", if place.is_empty() { "" } else { " · " });
        speak += &format!(", with a high of {h} and a low of {l}");
    }
    let said_line = if shown.is_empty() { format!("{t}°") } else { format!("{t}° · {shown}") };
    answer(said_line, detail, "weather", speak + ".")
}

pub fn battery_reply(sys: Option<&Value>) -> Reply {
    let b = sys.map(|s| &s["battery"]).filter(|b| b.is_object());
    let Some(b) = b else { return answer("No battery", "This PC runs on mains power", "battery", "This PC doesn't have a battery.") };
    let p = b["percent"].as_u64().unwrap_or(0);
    let charging = b["charging"].as_bool() == Some(true);
    answer(
        format!("{p}%"),
        if charging { "Charging" } else { "On battery" },
        "battery",
        format!("The battery is at {p} percent{}.", if charging { " and charging" } else { "" }),
    )
}

pub fn playing_reply(m: Option<&Value>) -> Reply {
    let title = m.and_then(|m| m["title"].as_str()).unwrap_or("").trim().to_string();
    if title.is_empty() {
        return answer("Nothing is playing", "", "music", "Nothing is playing right now.");
    }
    let m = m.unwrap_or(&Value::Null);
    let artist = m["artist"].as_str().unwrap_or("").trim();
    let playing = m["playing"].as_bool() == Some(true);
    let detail = if artist.is_empty() { String::new() } else { artist.to_string() };
    let by = if artist.is_empty() { String::new() } else { format!(" by {artist}") };
    let speak = if playing { format!("This is {title}{by}.") } else { format!("{title}{by} is paused.") };
    answer(title, detail, "music", speak)
}

pub fn calendar_reply(cal: Option<&Value>, now: i64) -> Reply {
    let events: Vec<&Value> = cal.and_then(|c| c["events"].as_array()).map(|a| a.iter().collect()).unwrap_or_default();
    let today = Local.timestamp_millis_opt(now).single().map(|t| t.date_naive());
    let same_day = |ms: i64| Local.timestamp_millis_opt(ms).single().map(|t| t.date_naive()) == today;
    let next = events.iter().find(|e| e["allDay"].as_bool() != Some(true) && e["end"].as_i64().unwrap_or(0) > now);
    match next {
        Some(e) => {
            let title = e["title"].as_str().unwrap_or("Event").to_string();
            let start = e["start"].as_i64().unwrap_or(now);
            let when = if start <= now {
                "Happening now".to_string()
            } else if same_day(start) {
                let mins = ((start - now) / 60_000).max(1) as u64;
                if mins < 90 { format!("{} · in {}", clock(start), duration_words(mins * 60)) } else { clock(start) }
            } else {
                format!("{} · {}", day_name(start), clock(start))
            };
            let speak = if start <= now {
                format!("{title} is happening now.")
            } else if same_day(start) {
                format!("Next up is {title} at {}.", clock(start))
            } else {
                format!("Nothing else today. Next is {title} on {} at {}.", day_name(start), clock(start))
            };
            answer(title, when, "calendar", speak)
        }
        None => answer("Your calendar is clear", "Nothing coming up", "calendar", "Your calendar is clear."),
    }
}

pub fn claude_reply(five: Option<(f64, Option<i64>)>, week: Option<f64>) -> Reply {
    let Some((used, resets)) = five else {
        return answer("Claude isn't connected", "Connect it in Ledge settings", "claude", "Connect Claude in Ledge settings to see your usage.");
    };
    let used = used.round() as i64;
    let mut detail = format!("5-hour limit {used}% used");
    let mut speak = format!("You've used {used} percent of your five hour limit");
    if let Some(w) = week {
        let w = w.round() as i64;
        detail += &format!(" · week {w}%");
        speak += &format!(", and {w} percent of the week");
    }
    if let Some(r) = resets {
        speak += &format!(". It resets at {}", clock(r));
    }
    answer(format!("{}% left", (100 - used).max(0)), detail, "claude", speak + ".")
}

// ---------- timers ----------

static TIMER: Mutex<Option<(u64, Instant, u32)>> = Mutex::new(None); // (id, ends, seconds)
static TIMER_ID: AtomicU64 = AtomicU64::new(0);

fn start_timer(app: &AppHandle, secs: u32) -> Reply {
    let id = TIMER_ID.fetch_add(1, Ordering::SeqCst) + 1;
    let ends = Instant::now() + Duration::from_secs(secs as u64);
    *TIMER.lock().unwrap_or_else(|e| e.into_inner()) = Some((id, ends, secs));
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(secs as u64));
        let mine = TIMER.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|(t, _, _)| t == id);
        if !mine {
            return;
        }
        *TIMER.lock().unwrap_or_else(|e| e.into_inner()) = None;
        log(&format!("timer done ({secs}s)"));
        let r = answer("Time's up", format!("{} timer", duration_words(secs as u64)), "timer", format!("Your {} timer is done.", duration_words(secs as u64)));
        publish(&app, "done", "", &r);
        show(&app, true);
        sound("Alarms\\Alarm01.wav", false);
        if let Some(s) = &r.speak {
            say(s);
        }
        hide_later(&app, Duration::from_secs(4));
    });
    let end_ms = Local::now().timestamp_millis() + secs as i64 * 1000;
    let d = duration_words(secs as u64);
    answer(format!("Timer · {d}"), format!("Ends at {}", clock(end_ms)), "timer", format!("Timer set for {d}."))
}

fn timer_left() -> Reply {
    match *TIMER.lock().unwrap_or_else(|e| e.into_inner()) {
        Some((_, ends, _)) => {
            let left = ends.saturating_duration_since(Instant::now()).as_secs().max(1);
            let d = duration_words(left);
            answer(format!("{d} left"), "On your timer", "timer", format!("{d} left."))
        }
        None => answer("No timer running", "Say “set a timer for five minutes”", "timer", "There's no timer running."),
    }
}

// ---------- speaking ----------

static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Plays a Windows sound (C:\Windows\Media\…).
fn sound(name: &str, wait: bool) {
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FILENAME, SND_NODEFAULT, SND_SYNC};
    let dir = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let path = HSTRING::from(format!("{dir}\\Media\\{name}"));
    unsafe {
        let _ = PlaySoundW(&path, None, SND_FILENAME | SND_NODEFAULT | if wait { SND_SYNC } else { SND_ASYNC });
    }
}

fn synth(text: &str) -> windows::core::Result<Vec<u8>> {
    use windows::Media::SpeechSynthesis::SpeechSynthesizer;
    use windows::Storage::Streams::DataReader;
    let s = SpeechSynthesizer::new()?;
    // A touch quicker than default sounds less robotic.
    let _ = s.Options().and_then(|o| o.SetSpeakingRate(1.08));
    let stream = s.SynthesizeTextToStreamAsync(&HSTRING::from(text))?.join()?;
    let size = stream.Size()? as u32;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    reader.LoadAsync(size)?.join()?;
    let mut buf = vec![0u8; size as usize];
    reader.ReadBytes(&mut buf)?;
    Ok(buf)
}

/// Says `text` with the Windows voice (blocking). Ledge ignores what it hears
/// meanwhile, so it never answers itself.
fn say(text: &str) {
    use windows::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_SYNC};
    if !config::get().voice_replies {
        return;
    }
    com_init();
    match synth(text) {
        Ok(wav) => {
            SPEAKING.store(true, Ordering::SeqCst);
            unsafe {
                let _ = PlaySoundW(windows::core::PCWSTR(wav.as_ptr() as *const u16), None, SND_MEMORY | SND_SYNC | SND_NODEFAULT);
            }
            std::thread::sleep(Duration::from_millis(350));
            SPEAKING.store(false, Ordering::SeqCst);
        }
        Err(e) => log(&format!("speech synthesis failed: {}", e.message())),
    }
}

fn hush() {
    use windows::Win32::Media::Audio::{PlaySoundW, SND_FLAGS};
    unsafe {
        let _ = PlaySoundW(windows::core::PCWSTR::null(), None, SND_FLAGS(0));
    }
}

// ---------- taking it back ----------

/// How things were before a change.
#[derive(Debug, Clone, PartialEq)]
enum Back {
    Volume(f32, bool),
    Brightness(u8),
    Dnd(bool),
    Radio(&'static str, bool),
    Music(bool),
    Timer,
}

static BACK: Mutex<Option<(Instant, Vec<Back>)>> = Mutex::new(None);

/// What `a` is about to change, as it is now.
fn before(a: &Action) -> Option<Back> {
    let radio = |k: &str| hub::last("controls").and_then(|c| c[if k == "wifi" { "wifiOn" } else { "bluetoothOn" }].as_bool());
    match a {
        Action::Volume(_) | Action::VolumeStep(_) | Action::Mute(_) => system::volume().map(|v| Back::Volume(v.level, v.muted)),
        Action::Brightness(_) | Action::BrightnessStep(_) => crate::levels::panel_brightness().map(Back::Brightness),
        Action::Dnd(on) => Some(config::get().dnd).filter(|d| d != on).map(Back::Dnd),
        Action::Radio(k, on) => radio(k).filter(|r| r != on).map(|r| Back::Radio(k, r)),
        Action::Media("play" | "pause") => hub::last("media").and_then(|m| m["playing"].as_bool()).filter(|p| *p != (*a == Action::Media("play"))).map(Back::Music),
        Action::Timer(_) => Some(Back::Timer),
        _ => None,
    }
}

fn put_back(app: &AppHandle, b: &Back) -> Reply {
    match b {
        Back::Volume(l, muted) => {
            run(app, &Action::Volume(*l));
            run(app, &Action::Mute(*muted));
            reply(if *muted { "Muted again".to_string() } else { format!("Volume back to {}", (l * 100.0).round()) }, "undo")
        }
        Back::Brightness(p) => match controls::set_brightness(*p) {
            Ok(()) => reply(format!("Brightness back to {p}"), "undo"),
            Err(e) => reply(e, "help"),
        },
        Back::Dnd(on) => Reply { icon: "undo", ..run(app, &Action::Dnd(*on)) },
        Back::Radio(k, on) => Reply { icon: "undo", ..run(app, &Action::Radio(k, *on)) },
        Back::Music(playing) => Reply { icon: "undo", ..run(app, &Action::Media(if *playing { "play" } else { "pause" })) },
        Back::Timer => run(app, &Action::CancelTimer),
    }
}

/// Puts the last change back, if it was in the last ten minutes.
fn undo_last(app: &AppHandle) -> Reply {
    let last = BACK.lock().unwrap_or_else(|e| e.into_inner()).take().filter(|(at, _)| at.elapsed() < Duration::from_secs(600));
    let Some((_, all)) = last else { return reply("Nothing to undo", "help") };
    let mut r: Vec<Reply> = all.iter().rev().map(|b| put_back(app, b)).collect();
    let said = r.iter().map(|r| r.said.as_str()).collect::<Vec<_>>().join(" · ");
    Reply { said, speak: None, ..r.remove(0) }
}

/// The Undo button on the card.
pub fn undo(app: &AppHandle) {
    let r = undo_last(app);
    log(&format!("undo button -> {}", r.said));
    publish(app, "done", "", &r);
    hide_later(app, Duration::from_millis(1800));
}

// ---------- running a command ----------

fn run(app: &AppHandle, action: &Action) -> Reply {
    match action {
        Action::Open(name, id) => {
            if !winwatch::focus_app(id) {
                let id = id.clone();
                let _ = shell::run(move || shell::launch_app_id(&id));
            }
            reply(format!("Opening {name}"), "check")
        }
        Action::Close(name, id) => match winwatch::close_app(id) {
            0 => reply(format!("{name} isn't open"), "help"),
            _ => reply(format!("Closing {name}"), "check"),
        },
        Action::CloseActive => match winwatch::close_active() {
            Some(t) if !t.is_empty() => reply(format!("Closing {t}"), "check"),
            Some(_) => reply("Closing the window", "check"),
            None => reply("No window to close", "help"),
        },
        Action::Media(a) => {
            // "Pause" never starts the music, and "play" never stops it.
            let playing = hub::last("media").and_then(|m| m["playing"].as_bool()).unwrap_or(false);
            match *a {
                "play" | "pause" if playing == (*a == "play") => {}
                "play" | "pause" => {
                    crate::media::control("toggle", None);
                }
                other => {
                    crate::media::control(other, None);
                }
            }
            reply(
                match *a {
                    "play" => "Playing",
                    "pause" => "Paused",
                    "next" => "Next song",
                    "previous" => "Previous song",
                    "shuffle" => "Shuffle",
                    "repeat" => "Repeat",
                    _ => "Play / pause",
                },
                "music",
            )
        }
        Action::Volume(l) => {
            crate::levels::set_volume(*l);
            reply(format!("Volume {}", (l * 100.0).round()), "check")
        }
        Action::Mute(on) => {
            if system::volume().is_some_and(|v| v.muted) != *on {
                crate::levels::toggle_mute();
            }
            reply(if *on { "Muted" } else { "Sound on" }, "check")
        }
        Action::VolumeStep(d) => {
            let now = system::volume().map(|v| v.level).unwrap_or(0.5);
            let next = (now + d).clamp(0.0, 1.0);
            crate::levels::set_volume(next);
            reply(format!("Volume {}", (next * 100.0).round()), "check")
        }
        Action::Dnd(on) => {
            if let Ok(cfg) = config::update(|c| c.dnd = *on) {
                let _ = app.emit("config", &cfg);
            }
            reply(if *on { "Do not disturb is on" } else { "Do not disturb is off" }, "check")
        }
        Action::Radio(kind, on) => match controls::set_radio(kind, *on) {
            Ok(()) => reply(format!("{} {}", if *kind == "wifi" { "Wi-Fi" } else { "Bluetooth" }, if *on { "on" } else { "off" }), "check"),
            Err(e) => reply(e, "help"),
        },
        Action::Brightness(p) => match controls::set_brightness(*p) {
            Ok(()) => reply(format!("Brightness {p}"), "check"),
            Err(e) => reply(e, "help"),
        },
        Action::BrightnessStep(d) => {
            let p = (crate::levels::panel_brightness().unwrap_or(50) as i32 + d).clamp(0, 100) as u8;
            match controls::set_brightness(p) {
                Ok(()) => reply(format!("Brightness {p}"), "check"),
                Err(e) => reply(e, "help"),
            }
        }
        Action::Go(said, url) => {
            let url = url.clone();
            let _ = shell::run(move || shell::launch(&url));
            reply(said.clone(), "check")
        }
        Action::Shell(a) => {
            shell::shell_action(a);
            reply(if *a == "desktop" { "Showing the desktop" } else { "Task Manager" }, "check")
        }
        Action::Panel(kind) => {
            let (w, h, label) = match *kind {
                "calendar" => (1000.0, 660.0, "Your calendar"),
                "claude" => (340.0, 420.0, "Claude usage"),
                "center" => (384.0, 640.0, "Notifications"),
                "control" => (372.0, 520.0, "Control Center"),
                _ => (520.0, 560.0, "Search"),
            };
            let g = appbar::geometry();
            let _ = crate::flyout::open(app, kind.to_string(), None, if *kind == "calendar" { -1.0 } else { g.width / 2.0 }, w, h);
            reply(label, "check")
        }
        Action::Settings => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = crate::open_settings_window(&app).await;
            });
            reply("Opening Ledge settings", "check")
        }
        Action::Ask(q) => ask(q),
        Action::Timer(s) => start_timer(app, *s),
        Action::CancelTimer => {
            let had = TIMER.lock().unwrap_or_else(|e| e.into_inner()).take().is_some();
            if had { answer("Timer cancelled", "", "timer", "Timer cancelled.") } else { timer_left() }
        }
        Action::Lock => {
            unsafe {
                let _ = windows::Win32::System::Shutdown::LockWorkStation();
            }
            reply("Locking", "lock")
        }
        Action::Screenshot => {
            let _ = shell::run(|| shell::launch("ms-screenclip:"));
            reply("Snip a screenshot", "check")
        }
        Action::Undo => undo_last(app),
        Action::Cancel => {
            hush();
            reply("", "mic")
        }
    }
}

fn ask(q: &str) -> Reply {
    let now = Local::now();
    let ms = now.timestamp_millis();
    match q {
        "time" => answer(clock(ms), day_name(ms), "clock", format!("It's {}.", clock(ms))),
        "date" => answer(
            now.format("%A, %-d %B").to_string(),
            format!("Week {} · {}", now.iso_week().week(), now.year()),
            "calendar",
            format!("Today is {}.", now.format("%A, the %-d of %B")),
        ),
        "weather" => weather_reply(hub::last("weather").as_ref()),
        "battery" => battery_reply(hub::last("system").as_ref()),
        "playing" => playing_reply(hub::last("media").as_ref()),
        "calendar" => calendar_reply(hub::last("calendar").as_ref(), ms),
        "claude" => {
            let s = claude_web::state();
            claude_reply(s.five_hour.map(|w| (w.used_percent, w.resets_at)), s.seven_day.map(|w| w.used_percent))
        }
        "timer" => timer_left(),
        "thanks" => answer("You're welcome", "", "check", "You're welcome."),
        "name" => answer("I'm Ledge", "Your dock — I listen on this PC only", "help", "I'm Ledge, your dock."),
        _ => answer(
            "Try asking",
            "“Set a timer for ten minutes” · “Search for …” · “Pause and lock the computer”",
            "help",
            "You can ask me the time, the weather or your next meeting, set a timer, control music, search the web, ask Claude something, or open and close any app.",
        ),
    }
}

// ---------- listening ----------

static SHOWN: AtomicBool = AtomicBool::new(false);
/// The card is up and waiting for a request.
static AWAKE: AtomicBool = AtomicBool::new(false);
/// Opened with the button or the hotkey, so it was certainly meant for Ledge.
static ASKED: AtomicBool = AtomicBool::new(false);
/// One more try after words Ledge couldn't use.
static RETRIED: AtomicBool = AtomicBool::new(false);

/// Requests being worked out, done or answered.
static WORKING: AtomicUsize = AtomicUsize::new(0);

struct Working;

impl Working {
    fn new() -> Self {
        WORKING.fetch_add(1, Ordering::SeqCst);
        Working
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        WORKING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Listening to you or busy with what you asked: other sound stays away (quiet.rs).
pub(crate) fn attentive() -> bool {
    AWAKE.load(Ordering::SeqCst) || WORKING.load(Ordering::SeqCst) > 0
}

pub(crate) fn log_line(line: &str) {
    log(line);
}

pub(crate) fn speaking() -> bool {
    SPEAKING.load(Ordering::SeqCst)
}

fn text_case(s: &str) -> String {
    let mut c = s.trim().chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// Appends a line to %APPDATA%\Ledge\voice.log (kept under ~128 KB).
fn log(line: &str) {
    if cfg!(test) {
        println!("    {line}");
        return;
    }
    let path = config::dir().join("voice.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 128 * 1024) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{} {line}", Local::now().format("%Y-%m-%d %H:%M:%S"));
    }
}

/// Everything you can say, with your apps in it; looked up again every ten
/// minutes, in the background, so an answer never waits for it.
fn phrasebook() -> Arc<Phrasebook> {
    static BOOK: Mutex<Option<(Instant, Arc<Phrasebook>)>> = Mutex::new(None);
    let read = || {
        let b = Arc::new(Phrasebook::new(&shell::apps_cached()));
        *BOOK.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), b.clone()));
        b
    };
    let now = BOOK.lock().unwrap_or_else(|e| e.into_inner()).clone();
    match now {
        Some((at, b)) => {
            if at.elapsed() > Duration::from_secs(600) {
                std::thread::spawn(read);
            }
            b
        }
        None => read(),
    }
}

fn hide_later(app: &AppHandle, after: Duration) {
    let app = app.clone();
    let id = CARD.load(Ordering::SeqCst);
    std::thread::spawn(move || {
        std::thread::sleep(after);
        if !AWAKE.load(Ordering::SeqCst) && CARD.load(Ordering::SeqCst) == id {
            show(&app, false);
        }
    });
}

fn wake_up(app: &AppHandle, said: &str, chime: bool) {
    AWAKE.store(true, Ordering::SeqCst);
    quiet::start();
    publish(app, "listening", "", &reply(said, "mic"));
    show(app, true);
    if chime {
        sound("Speech On.wav", false);
    }
}

fn on_event(app: &AppHandle, e: Event) {
    match e {
        Event::Awake => {
            ASKED.store(false, Ordering::SeqCst);
            RETRIED.store(false, Ordering::SeqCst);
            wake_up(app, "Listening…", true);
            std::thread::spawn(Meaning::get);
        }
        Event::Thinking => {
            if AWAKE.load(Ordering::SeqCst) {
                let _ = app.emit_to("voice", "voice-thinking", ());
            }
        }
        Event::Level(l) => {
            let _ = app.emit_to("voice", "voice-level", l);
        }
        Event::Taught { takes, note } => {
            if takes == ear::TAKES {
                AWAKE.store(false, Ordering::SeqCst);
                publish(app, "teach", "", &Reply { said: "Got it, I know your voice".into(), detail: "Say “Hey Ledge” whenever you need me".into(), icon: "check", takes, ..Default::default() });
                hub::publish(app, "voice-samples", &crate::voicematch::sample_count());
                sound("Speech Sleep.wav", false);
                hide_later(app, Duration::from_millis(3200));
            } else {
                lesson_card(app, takes, note);
            }
        }
        Event::TaughtNot(why) => {
            AWAKE.store(false, Ordering::SeqCst);
            publish(app, "unknown", "", &Reply { said: why, detail: "Start again from Ledge settings".into(), icon: "help", ..Default::default() });
            hide_later(app, Duration::from_millis(2600));
        }
        Event::Words(w) => {
            if AWAKE.load(Ordering::SeqCst) {
                publish(app, "listening", "", &reply(text_case(&w), "mic"));
            }
        }
        Event::Said { texts, sure, learn } => {
            let working = Working::new();
            AWAKE.store(false, Ordering::SeqCst);
            // Not on the listening thread: commands and answers take a while.
            let app = app.clone();
            std::thread::spawn(move || {
                let _working = working;
                com_init();
                on_said(&app, &texts, sure, learn);
            });
        }
        Event::Nobody { button } => {
            AWAKE.store(false, Ordering::SeqCst);
            if PENDING.lock().unwrap_or_else(|e| e.into_inner()).take().is_some() {
                return show(app, false); // no answer: leave things as they are
            }
            if button && ASKED.load(Ordering::SeqCst) {
                publish(app, "unknown", "", &Reply { said: "I didn't hear anything".into(), detail: "Try “what's the weather?” or “open WhatsApp”".into(), icon: "help", ..Default::default() });
                hide_later(app, Duration::from_millis(1800));
            } else {
                // Most likely not meant for Ledge: leave quietly.
                show(app, false);
            }
        }
        Event::Broken(e) => {
            AWAKE.store(false, Ordering::SeqCst);
            publish(app, "error", "", &Reply { said: "Voice isn't available".into(), detail: e, icon: "help", ..Default::default() });
            show(app, true);
            hide_later(app, Duration::from_millis(3600));
        }
    }
}

/// What was asked, from the readings of it: word for word in any of them, then
/// by meaning, best reading first. Only half `sure` it was for Ledge: just a
/// clear, harmless request counts.
pub(crate) fn make_out(book: &Phrasebook, texts: &[String], sure: bool) -> Option<(String, Understood)> {
    let exact = texts.iter().filter_map(|t| Some((t.clone(), book.understand(t)?))).find(|(_, u)| u.exact);
    if !sure {
        return exact.filter(|(_, u)| !u.actions.iter().any(risky));
    }
    exact.or_else(|| {
        let m = Meaning::get();
        texts.iter().find_map(|t| Some((t.clone(), book.understand_loosely(t, &|s| m.and_then(|m| m.understand(s)))?)))
    })
}

/// Waiting for a yes before doing this.
static PENDING: Mutex<Option<(String, Vec<Action>)>> = Mutex::new(None);

fn question(a: &[Action]) -> String {
    match a.iter().find(|a| intent::ask_first(a, false)) {
        Some(Action::Close(name, _)) => format!("Close {name}?"),
        Some(Action::Lock) => "Lock this PC?".into(),
        _ => "Close this window?".into(),
    }
}

/// Yes or No on the card.
pub fn answer_card(app: &AppHandle, yes: bool) {
    let _working = Working::new();
    AWAKE.store(false, Ordering::SeqCst);
    ear::cancel();
    let p = PENDING.lock().unwrap_or_else(|e| e.into_inner()).take();
    match p.filter(|_| yes) {
        Some((text, actions)) => carry_out(app, &text, &actions),
        None => show(app, false),
    }
}

/// Does what was asked, shows the result, and says the answer.
fn on_said(app: &AppHandle, texts: &[String], sure: bool, learn: Option<Vec<f32>>) {
    let book = phrasebook();
    let waiting = PENDING.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some((text, actions)) = waiting {
        match texts.iter().find_map(|t| intent::yes_or_no(t)) {
            Some(true) => return carry_out(app, &text, &actions),
            Some(false) => return show(app, false),
            None => {} // something else entirely
        }
    }
    let found = make_out(&book, texts, sure);
    log(&format!("heard {texts:?} -> {}", found.as_ref().map(|(_, u)| format!("{:?}", u.actions)).unwrap_or_else(|| "nothing I can do".into())));
    let Some((text, u)) = found else {
        if !sure {
            return;
        }
        let heard = texts.first().map(|t| text_case(t)).unwrap_or_default();
        if RETRIED.swap(true, Ordering::SeqCst) {
            publish(app, "unknown", &heard, &reply("I can't do that yet", "help"));
            show(app, true);
            hide_later(app, Duration::from_millis(2200));
        } else {
            wake_up(app, if heard.is_empty() { "Say that again?" } else { "Didn't get that. Say it again?" }, false);
            ear::arm();
            start_ear(app);
        }
        return;
    };
    ear::trusted();
    RETRIED.store(false, Ordering::SeqCst);
    // It was you, and your voice match missed it: keep it as a new sample.
    if let Some(clip) = learn {
        std::thread::spawn(move || crate::voicematch::learn(&clip));
    }
    if u.actions == [Action::Cancel] {
        hush();
        show(app, false);
        return;
    }
    if u.actions.iter().any(|a| intent::ask_first(a, u.exact)) {
        let q = question(&u.actions);
        *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some((text.clone(), u.actions));
        AWAKE.store(true, Ordering::SeqCst);
        quiet::start();
        ASKED.store(false, Ordering::SeqCst);
        publish(app, "ask", &text_case(&text), &reply(q, "help"));
        show(app, true);
        ear::arm();
        return start_ear(app);
    }
    carry_out(app, &text, &u.actions);
}

fn carry_out(app: &AppHandle, text: &str, actions: &[Action]) {
    let back: Vec<Back> = actions.iter().filter_map(before).collect();
    let undo = !back.is_empty();
    let replies: Vec<Reply> = actions.iter().map(|a| run(app, a)).collect();
    if undo {
        *BACK.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), back));
    }
    let r = Reply {
        said: replies.iter().map(|r| r.said.as_str()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "),
        detail: replies.iter().map(|r| r.detail.as_str()).find(|d| !d.is_empty()).unwrap_or_default().to_string(),
        icon: replies[0].icon,
        speak: Some(replies.iter().filter_map(|r| r.speak.as_deref()).collect::<Vec<_>>().join(" ")).filter(|s| !s.is_empty()),
        undo,
        takes: 0,
    };
    publish(app, "done", &text_case(text), &r);
    show(app, true);
    let start = Instant::now();
    if let Some(s) = &r.speak {
        say(s);
    }
    // Answers stay long enough to read; quick actions just confirm.
    let keep = Duration::from_millis(if r.speak.is_some() { 5000 } else if r.undo { 3400 } else { 1800 });
    hide_later(app, keep.saturating_sub(start.elapsed()).max(Duration::from_millis(900)));
}

fn com_init() {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
}

fn start_ear(app: &AppHandle) {
    let app = app.clone();
    ear::ensure(move |e| on_event(&app, e));
}

fn lesson_card(app: &AppHandle, takes: usize, note: &'static str) {
    publish(
        app,
        "teach",
        &format!("Teach Ledge your voice · {} of {}", takes + 1, ear::TAKES),
        &Reply { said: "Say “Hey Ledge”".into(), detail: if note.is_empty() && takes > 0 { "Good. Once more".into() } else { note.into() }, icon: "mic", takes, ..Default::default() },
    );
}

/// Learns your voice: asks for "Hey Ledge" three times.
pub fn teach(app: &AppHandle) -> Result<(), String> {
    if !crate::models::ready() {
        return Err("The voice models are still missing".into());
    }
    hush();
    AWAKE.store(true, Ordering::SeqCst);
    quiet::start();
    lesson_card(app, 0, "");
    show(app, true);
    ear::teach();
    start_ear(app);
    Ok(())
}

/// Mic button / hotkey: listen for one request (or close the card if it's open).
pub fn listen(app: &AppHandle) {
    if AWAKE.swap(false, Ordering::SeqCst) {
        ear::cancel();
        PENDING.lock().unwrap_or_else(|e| e.into_inner()).take();
        show(app, false);
        return;
    }
    hush();
    ASKED.store(true, Ordering::SeqCst);
    RETRIED.store(false, Ordering::SeqCst);
    wake_up(app, "Listening…", false);
    ear::arm();
    start_ear(app);
    std::thread::spawn(phrasebook);
    std::thread::spawn(Meaning::get);
}

/// Turns the "Hey Ledge" listener on or off (Settings → General → Voice).
pub fn set_wake(app: &AppHandle, on: bool) {
    ear::set_wake(on);
    if on {
        start_ear(app);
        std::thread::spawn(phrasebook);
    }
}

/// The voice card, centred just above the dock.
fn show(app: &AppHandle, on: bool) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{HWND_TOPMOST, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetWindowPos, ShowWindow};
    let Some(w) = app.get_webview_window("voice") else { return };
    let Ok(h) = w.hwnd() else { return };
    let h = HWND(h.0);
    unsafe {
        if !on {
            SHOWN.store(false, Ordering::SeqCst);
            let _ = ShowWindow(h, SW_HIDE);
            glass::hide(glass::VOICE);
            // Empty the page too: a hidden window's light would go on moving, unseen, at 60 fps.
            let _ = w.emit("voice", ());
            return;
        }
        if SHOWN.swap(true, Ordering::SeqCst) {
            return;
        }
        let g = appbar::geometry();
        let s = g.scale;
        let (pw, ph) = ((CARD_W * s) as i32, (CARD_H * s) as i32);
        let x = (g.mon_left + g.mon_right) / 2 - pw / 2;
        let y = g.dock_top - (12.0 * s) as i32 - ph;
        glass::prepare(glass::VOICE, x, y, pw, ph, s);
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, pw, ph, SWP_NOACTIVATE);
        glass::place(glass::VOICE, x, y, pw, ph, s);
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        glass::splash(glass::VOICE);
    }
}

/// The card's size in DIPs (flyout.rs creates the window at this size).
pub const CARD_W: f64 = 460.0;
pub const CARD_H: f64 = 124.0;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn answers_read_naturally() {
        let w = json!({ "configured": true, "place": "Chennai", "temp": 28.4, "high": 31.2, "low": 24.0, "code": 2, "unit": "°C" });
        let r = weather_reply(Some(&w));
        assert_eq!(r.said, "28° · Partly cloudy");
        assert_eq!(r.detail, "Chennai · High 31°  Low 24°");
        assert_eq!(r.speak.as_deref(), Some("It's 28 degrees and partly cloudy in Chennai, with a high of 31 and a low of 24."));
        assert_eq!(weather_reply(Some(&json!({ "configured": false }))).said, "Weather isn't set up");

        let b = battery_reply(Some(&json!({ "battery": { "percent": 76, "charging": true } })));
        assert_eq!((b.said.as_str(), b.detail.as_str()), ("76%", "Charging"));
        assert_eq!(battery_reply(Some(&json!({ "battery": null }))).said, "No battery");

        let m = playing_reply(Some(&json!({ "title": "Blinding Lights", "artist": "The Weeknd", "playing": true })));
        assert_eq!(m.speak.as_deref(), Some("This is Blinding Lights by The Weeknd."));
        assert_eq!(playing_reply(None).said, "Nothing is playing");

        let c = claude_reply(Some((42.0, None)), Some(18.0));
        assert_eq!(c.said, "58% left");
        assert_eq!(c.detail, "5-hour limit 42% used · week 18%");

        let now = Local::now().timestamp_millis();
        let cal = json!({ "events": [
            { "title": "Holiday", "start": now - 1000, "end": now + 3_600_000, "allDay": true },
            { "title": "Standup", "start": now + 25 * 60_000, "end": now + 40 * 60_000, "allDay": false }
        ]});
        let r = calendar_reply(Some(&cal), now);
        assert_eq!(r.said, "Standup");
        assert!(r.detail.contains("in 25 minutes") || r.speak.as_deref().unwrap_or("").contains("Nothing else today"), "{r:?}");
        assert_eq!(calendar_reply(None, now).said, "Your calendar is clear");
        assert_eq!(duration_words(300), "5 minutes");
        assert_eq!(duration_words(90), "1 minute and 30 seconds");
        assert_eq!(duration_words(3600), "1 hour");
    }

    #[test]
    #[ignore]
    fn live_speak() {
        com_init();
        let wav = synth("It's 28 degrees and partly cloudy in Chennai.").expect("synth");
        assert!(wav.len() > 10_000);
    }
}
