//! What did you ask for? Turns the words Ledge heard into things to do.
//!
//! First a phrasebook (every fixed command plus "open <app>"), then free-form
//! requests ("set a timer for an hour and ten minutes", "volume down by five",
//! "search for ..."), then the closest match, because a speech model writes
//! "what's app" for WhatsApp and "cloud" for Claude. Two requests can be joined
//! with "and". Anything that would interrupt you (lock, close, Wi-Fi off) has
//! to match exactly.

use crate::shell::AppEntry;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Open(String, String), // (app name, AppsFolder id)
    Close(String, String),
    CloseActive,
    /// "play", "pause", "next", "previous", "shuffle", "repeat"
    Media(&'static str),
    Volume(f32),
    VolumeStep(f32),
    Mute(bool),
    Dnd(bool),
    Radio(&'static str, bool),
    Brightness(u8),
    BrightnessStep(i32),
    Shell(&'static str),
    Panel(&'static str),
    Settings,
    /// A question Ledge answers: "time", "date", "weather", "battery", "playing",
    /// "calendar", "claude", "timer", "help", "thanks", "name".
    Ask(&'static str),
    Timer(u32),
    CancelTimer,
    Lock,
    Screenshot,
    /// (what the card says, the address to open)
    Go(String, String),
    /// Put the last change back (volume, brightness, Do Not Disturb, radios).
    Undo,
    Cancel,
}

/// "Yes" or "no" to a question Ledge asked.
pub fn yes_or_no(text: &str) -> Option<bool> {
    let words: Vec<String> = text.split_whitespace().map(canon).collect();
    let has = |list: &[&str]| words.iter().any(|w| list.contains(&w.as_str()));
    if words.is_empty() || words.len() > 6 {
        return None;
    }
    // "No, don't do it" has both; the no counts.
    if has(&["no", "nope", "nah", "don't", "dont", "not", "cancel", "stop", "never", "wait", "leave"]) {
        return Some(false);
    }
    has(&["yes", "yeah", "yep", "yup", "ya", "yah", "sure", "okay", "ok", "do", "please", "confirm", "right", "correct", "absolutely"]).then_some(true)
}

/// Ask first: anything that closes, and locking on a guess.
pub fn ask_first(a: &Action, exact: bool) -> bool {
    matches!(a, Action::Close(..) | Action::CloseActive) || (!exact && *a == Action::Lock)
}

/// Commands that interrupt you if Ledge mishears.
pub fn risky(a: &Action) -> bool {
    matches!(a, Action::Lock | Action::Close(..) | Action::CloseActive | Action::Screenshot | Action::Radio(_, false) | Action::Shell(_))
}

#[derive(Debug, PartialEq)]
pub struct Understood {
    pub actions: Vec<Action>,
    /// Matched word for word, not just closely.
    pub exact: bool,
}

// ---------- words and numbers ----------

const ONES: [&str; 20] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen",
    "seventeen", "eighteen", "nineteen",
];
const TENS: [&str; 10] = ["", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];

pub fn num_words(n: u32) -> String {
    match n {
        0..=19 => ONES[n as usize].into(),
        20..=99 if n % 10 == 0 => TENS[(n / 10) as usize].into(),
        20..=99 => format!("{} {}", TENS[(n / 10) as usize], ONES[(n % 10) as usize]),
        100 => "one hundred".into(),
        _ => n.to_string(),
    }
}

/// The number at the start of `t` and how many words it took.
fn number(t: &[&str]) -> Option<(u32, usize)> {
    let first = *t.first()?;
    if let Ok(n) = first.parse() {
        return Some((n, 1));
    }
    if first == "hundred" {
        return Some((100, 1));
    }
    let one = |w: &str| ONES.iter().position(|o| *o == w).map(|i| i as u32);
    let (n, used) = match TENS.iter().skip(2).position(|w| *w == first) {
        Some(i) => match t.get(1).and_then(|w| one(w)).filter(|d| (1..10).contains(d)) {
            Some(d) => (i as u32 * 10 + 20 + d, 2),
            None => (i as u32 * 10 + 20, 1),
        },
        None => (one(first)?, 1),
    };
    if (1..10).contains(&n) && t.get(used) == Some(&"hundred") { Some((n * 100, used + 1)) } else { Some((n, used)) }
}

fn any_number(t: &[&str]) -> Option<u32> {
    (0..t.len()).find_map(|i| number(&t[i..])).map(|(n, _)| n)
}

/// One spelling for every way a phrase might be written: lower case, no
/// punctuation or apostrophes, numbers as words ("Wi-Fi 40%" -> "wi fi forty").
pub fn canon(s: &str) -> String {
    s.to_lowercase()
        .replace(['\'', '’'], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.parse::<u32>().map(num_words).unwrap_or_else(|_| w.to_string()))
        .collect::<Vec<_>>()
        .join(" ")
}

const FILLER: [&str; 14] = ["the", "a", "an", "my", "some", "please", "um", "uh", "just", "percent", "ledge", "now", "okay", "ok"];
const POLITE: [&str; 13] = [
    "can you", "could you", "would you", "will you", "i want you to", "i want to", "i would like to", "id like to", "i need you to", "go ahead and", "lets", "and", "so",
];

/// `canon` without the words that don't change what's asked.
fn key(s: &str) -> String {
    let c = format!(" {} ", canon(s)).replace(" whats app ", " whatsapp ").replace(" whats ", " what is ").replace(" hows ", " how is ").replace(" wi fi ", " wifi ").replace(" for me ", " ");
    let c = c.split(' ').filter(|w| !w.is_empty() && !FILLER.contains(w)).collect::<Vec<_>>().join(" ");
    let mut k = c.as_str();
    while let Some(rest) = POLITE.iter().find_map(|p| k.strip_prefix(p).and_then(|r| r.strip_prefix(' '))) {
        k = rest;
    }
    k.to_string()
}

/// How alike two strings are, 0 to 1 (edit distance).
fn alike(a: &str, b: &str) -> f32 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let longest = a.len().max(b.len());
    if longest == 0 {
        return 1.0;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut diag = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let next = (diag + usize::from(x != y)).min(row[j] + 1).min(row[j + 1] + 1);
            diag = std::mem::replace(&mut row[j + 1], next);
        }
    }
    1.0 - row[b.len()] as f32 / longest as f32
}

/// The consonants you'd hear: "cloud" and "claude" are both "kld".
fn bones(s: &str) -> String {
    let s = s.replace("ph", "f").replace("ck", "k").replace(['c', 'q'], "k").replace('z', "s");
    let mut out = String::new();
    for c in s.chars().filter(|c| c.is_alphanumeric() && !"aeiouyhw".contains(*c)) {
        if !out.ends_with(c) {
            out.push(c);
        }
    }
    out
}

/// How much a heard name sounds like an app's: 1 = the same letters.
fn sounds_like(heard: &str, name: &str) -> f32 {
    let (h, n) = (heard.replace(' ', ""), name.replace(' ', ""));
    let s = alike(&h, &n);
    let (bh, bn) = (bones(&h), bones(&n));
    if s < 0.8 && s > 0.45 && bh.len() >= 3 && bh == bn { 0.8 } else { s }
}

// ---------- "Hey Ledge" in writing ----------

const GREETINGS: [&str; 14] = ["hey", "hi", "hello", "ok", "okay", "he", "hay", "hei", "eh", "ay", "a", "high", "hate", "heh"];

/// Does this end the way "Ledge" sounds? "ledge", "letch", "lege", "village".
fn ledgy(word: &str) -> bool {
    let Some(i) = word.rfind('l') else { return false };
    let tail = &word[i + 1..];
    let end = tail.trim_start_matches(['a', 'e', 'i', 'o', 'u']);
    if end.len() == tail.len() {
        return false;
    }
    let base = ["es", "ed", "e", "s"].iter().find_map(|s| end.strip_suffix(s)).unwrap_or(end);
    matches!(base, "dg" | "dgg" | "gg" | "tch" | "ch" | "sh" | "tsh" | "j" | "dj") || (base == "g" && end.starts_with("ge"))
}

/// The words after "Hey Ledge", or None if it isn't there.
pub fn after_wake(text: &str) -> Option<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let clean: Vec<String> = words.iter().map(|w| canon(w)).collect();
    for i in 0..words.len() {
        let greeted = i > 0 && GREETINGS.contains(&clean[i - 1].as_str());
        // In one breath it's a single word, "village", and only at the start.
        let alone = i == 0 && clean[i].len() > 5;
        if ledgy(&clean[i]) && (greeted || alone) {
            return Some(words[i + 1..].join(" "));
        }
    }
    None
}

// ---------- the phrasebook ----------

/// Spoken names for an app: "Google Chrome" -> also "Chrome".
fn spoken(name: &str) -> Vec<String> {
    let clean = canon(name);
    let mut out = vec![clean.clone()];
    for prefix in ["google ", "microsoft ", "windows "] {
        if let Some(rest) = clean.strip_prefix(prefix) {
            if rest.len() > 2 {
                out.push(rest.to_string());
            }
        }
    }
    out.retain(|s| !s.is_empty() && s.len() <= 40);
    out
}

const OPEN: [&str; 10] = ["open up", "open", "launch", "start", "switch to", "go to", "bring up", "show me", "show", "run"];
const CLOSE: [&str; 5] = ["close", "quit", "exit", "kill", "shut down"];

/// Ledge's own commands and questions (not "open <app>").
pub fn commands() -> Vec<(&'static str, Action)> {
    use Action::*;
    let groups: Vec<(&[&'static str], Action)> = vec![
        // Questions
        (&["what time is it", "what is the time", "tell me the time", "time", "do you have the time"], Ask("time")),
        (&["what is the date", "what day is it", "what is today's date", "what is today", "today's date", "date", "what day is it today"], Ask("date")),
        (
            &[
                "what is the weather", "what is the weather like", "what is the weather today", "how is the weather", "weather", "what is the temperature", "temperature",
                "how hot is it", "how cold is it", "is it going to rain", "will it rain", "is it raining", "do i need an umbrella",
            ],
            Ask("weather"),
        ),
        (&["battery", "battery level", "how much battery", "how much battery is left", "how much battery do i have", "what is my battery", "is it charging"], Ask("battery")),
        (&["what is playing", "what song is this", "what is this song", "who sings this", "who is this", "what am i listening to"], Ask("playing")),
        (
            &[
                "what is next", "what is on my calendar", "what is my next meeting", "next meeting", "next event", "do i have any meetings", "do i have any meetings today",
                "what is on today", "what is my schedule", "am i free",
            ],
            Ask("calendar"),
        ),
        (
            &["claude usage", "what is my claude usage", "how much claude is left", "how much claude do i have left", "claude limits", "how much claude have i used"],
            Ask("claude"),
        ),
        (&["how much time is left", "how long is left", "timer"], Ask("timer")),
        (&["help", "what can you do", "what can i say"], Ask("help")),
        (&["thank you", "thanks", "thank you very much", "thank you so much"], Ask("thanks")),
        (&["who are you", "what is your name"], Ask("name")),
        // Music
        (&["pause", "pause music", "pause it", "pause this", "pause song", "stop music", "stop playing", "stop song"], Media("pause")),
        (&["play", "play music", "play it", "play something", "play song", "resume", "resume music", "continue music", "keep playing", "unpause"], Media("play")),
        (&["next", "next song", "next track", "play next song", "play next", "skip", "skip song", "skip this", "skip it", "skip this song"], Media("next")),
        (&["previous", "previous song", "previous track", "last song", "go back", "play previous song", "play last song", "go back song"], Media("previous")),
        (&["shuffle", "shuffle music"], Media("shuffle")),
        (&["repeat", "repeat this", "repeat this song"], Media("repeat")),
        // Sound and screen
        (&["mute", "mute sound", "mute it", "silence", "be quiet", "sound off"], Mute(true)),
        (&["unmute", "unmute sound", "sound on"], Mute(false)),
        (&["volume up", "louder", "turn it up", "turn up", "make it louder", "too quiet"], VolumeStep(0.1)),
        (&["volume down", "quieter", "turn it down", "turn down", "make it quieter", "too loud"], VolumeStep(-0.1)),
        (&["brighter", "make it brighter", "too dark", "make screen brighter"], BrightnessStep(15)),
        (&["dimmer", "dim", "dim screen", "make it dimmer", "too bright", "make screen dimmer"], BrightnessStep(-15)),
        // Windows and Ledge
        (&["close this window", "close this", "close window", "close this app", "close app", "close it"], CloseActive),
        (&["show desktop", "go to desktop", "minimize everything", "hide everything"], Shell("desktop")),
        (&["task manager", "open task manager"], Shell("taskManager")),
        (&["lock", "lock computer", "lock pc", "lock screen", "lock this pc", "lock it"], Lock),
        (&["take screenshot", "screenshot", "take a screen shot"], Screenshot),
        (&["search", "open search"], Panel("launcher")),
        (&["show calendar", "open calendar", "calendar"], Panel("calendar")),
        (&["show claude usage", "open claude usage"], Panel("claude")),
        (&["show notifications", "open notifications", "notifications", "do i have any messages", "any messages"], Panel("center")),
        (&["control center", "open control center", "show control center", "quick settings"], Panel("control")),
        (&["open ledge settings", "ledge settings", "dock settings"], Settings),
        (&["undo", "undo that", "undo it", "put it back", "change it back"], Undo),
        (&["cancel", "stop", "never mind", "nevermind", "nothing", "forget it", "go away", "no"], Cancel),
    ];
    groups.into_iter().flat_map(|(ps, a)| ps.iter().map(move |p| (*p, a.clone())).collect::<Vec<_>>()).collect()
}

pub struct Phrasebook {
    fixed: HashMap<String, Action>,
    /// (spoken name, name, id)
    apps: Vec<(String, String, String)>,
    has_spotify: bool,
}

fn has(t: &[&str], any: &[&str]) -> bool {
    t.iter().any(|w| any.contains(w))
}

impl Phrasebook {
    pub fn new(apps: &[AppEntry]) -> Self {
        let mut fixed = HashMap::new();
        for (p, a) in commands() {
            fixed.entry(key(p)).or_insert(a);
        }
        let apps: Vec<_> = apps.iter().flat_map(|a| spoken(&a.name).into_iter().map(|s| (s, a.name.clone(), a.id.clone()))).collect();
        let has_spotify = apps.iter().any(|(s, ..)| s == "spotify");
        Phrasebook { fixed, apps, has_spotify }
    }

    /// What was asked for, or None if it isn't something Ledge does.
    pub fn understand(&self, text: &str) -> Option<Understood> {
        if let Some((a, exact)) = self.one(text) {
            return Some(Understood { actions: vec![a], exact });
        }
        // "Pause the music and lock the computer", "open Spotify and WhatsApp".
        let lower = text.to_lowercase();
        for joint in [" and then ", " and ", " then "] {
            let Some(i) = lower.find(joint).filter(|_| lower.len() == text.len()) else { continue };
            let (first, second) = (&text[..i], &text[i + joint.len()..]);
            let Some((a, ea)) = self.one(first) else { continue };
            let again = match a {
                Action::Open(..) => format!("open {second}"),
                Action::Close(..) => format!("close {second}"),
                _ => second.to_string(),
            };
            if let Some(b) = self.understand(second).or_else(|| self.understand(&again)) {
                let mut actions = vec![a];
                actions.extend(b.actions);
                return Some(Understood { actions, exact: ea && b.exact });
            }
        }
        None
    }

    /// `understand`, with the sentence model for whatever the phrasebook doesn't know.
    pub fn understand_loosely(&self, text: &str, meant: &dyn Fn(&str) -> Option<Action>) -> Option<Understood> {
        let known = self.understand(text);
        // "Play my songs in a random order" is a request about the music, not a
        // song to look up; "how late is it" only looks like "how hot is it".
        let unsure = match &known {
            Some(u) => !u.exact || matches!(u.actions[..], [Action::Go(..)] if key(text).starts_with("play ")),
            None => true,
        };
        if !unsure {
            return known;
        }
        if known.as_ref().is_some_and(|u| u.actions.len() == 1) {
            return meant(text).map(|a| Understood { actions: vec![a], exact: false }).or(known);
        }
        // Word for word, then by meaning, then the nearest phrase.
        let whole = |s: &str| {
            let (u, m) = match self.understand(s) {
                Some(u) if u.exact => return Some(u.actions),
                u => (u, meant(s)),
            };
            m.map(|a| vec![a]).or(u.map(|u| u.actions))
        };
        // A comma rarely starts another request ("my eyes hurt, make it darker"),
        // so what follows it only counts when the whole means nothing.
        let one = |s: &str| whole(s).or_else(|| s.rsplit(',').find_map(|p| whole(p.trim())));
        // "It's too loud and I need to focus": every part has to be a request.
        let lower = text.to_lowercase();
        let parts = lower.replace(" and then ", "|").replace(" and ", "|").replace(" then ", "|");
        let parts: Vec<&str> = parts.split('|').map(str::trim).filter(|p| !p.is_empty()).collect();
        if (2..=3).contains(&parts.len()) {
            if let Some(all) = parts.iter().map(|p| one(p)).collect::<Option<Vec<_>>>() {
                let mut actions: Vec<Action> = Vec::new();
                all.into_iter().flatten().for_each(|a| if !actions.contains(&a) && a != Action::Cancel { actions.push(a) });
                if !actions.is_empty() {
                    return Some(Understood { actions, exact: false });
                }
            }
        }
        one(text).or(known.map(|u| u.actions)).map(|actions| Understood { actions, exact: false })
    }

    fn one(&self, text: &str) -> Option<(Action, bool)> {
        let k = key(text);
        if k.is_empty() {
            return None;
        }
        if let Some(a) = self.fixed.get(&k) {
            return Some((a.clone(), true));
        }
        if let Some(a) = self.free_text(text) {
            return Some((a, true));
        }
        let t: Vec<&str> = k.split(' ').collect();
        if let Some(a) = self.pattern(&t) {
            return Some((a, true));
        }
        if let Some((_, name, id)) = self.apps.iter().find(|(s, ..)| key(s) == k) {
            return Some((Action::Open(name.clone(), id.clone()), true));
        }
        if let Some(found) = self.app(&k) {
            return Some(found);
        }
        // The nearest fixed command. Short ones are too easy to hit by accident.
        let (best, score) = self.fixed.iter().map(|(p, a)| (a, if p.len() < 5 { 0.0 } else { alike(p, &k) })).max_by(|a, b| a.1.total_cmp(&b.1))?;
        let enough = if k.len() >= 10 { 0.76 } else { 0.82 };
        (score >= enough && !risky(best)).then(|| (best.clone(), false))
    }

    /// "open <something like an app's name>"
    fn app(&self, k: &str) -> Option<(Action, bool)> {
        let verb = |list: &[&str]| list.iter().find_map(|v| k.strip_prefix(v)?.strip_prefix(' ').map(str::to_string));
        let (name, closing) = match verb(&OPEN) {
            Some(n) => (n, false),
            None => (verb(&CLOSE)?, true),
        };
        let name = name.trim_end_matches(" app").trim_end_matches(" window");
        let (best, score) = self.apps.iter().map(|a| (a, sounds_like(name, &key(&a.0)))).max_by(|a, b| a.1.total_cmp(&b.1))?;
        let exact = score > 0.99;
        if score < if closing { 0.86 } else { 0.72 } {
            return None;
        }
        let (n, id) = (best.1.clone(), best.2.clone());
        Some((if closing { Action::Close(n, id) } else { Action::Open(n, id) }, exact))
    }

    /// Requests with a number or an on/off in them.
    fn pattern(&self, t: &[&str]) -> Option<Action> {
        let on = has(t, &["on", "enable"]);
        let off = has(t, &["off", "disable"]);
        let up = has(t, &["up", "raise", "increase", "higher", "louder", "brighter"]);
        let down = has(t, &["down", "lower", "decrease", "reduce", "quieter", "dimmer", "dim"]);
        if has(t, &["timer", "countdown"]) {
            if has(t, &["cancel", "stop", "end", "delete", "clear"]) {
                return Some(Action::CancelTimer);
            }
            if has(t, &["left", "remaining"]) {
                return Some(Action::Ask("timer"));
            }
            if let Some(s) = duration(t) {
                return Some(Action::Timer(s));
            }
            return has(t, &["left", "long", "much", "remaining"]).then_some(Action::Ask("timer"));
        }
        let level = || {
            if has(t, &["max", "maximum", "full"]) {
                Some(100)
            } else if has(t, &["min", "minimum", "lowest"]) {
                Some(0)
            } else if has(t, &["half", "halfway"]) {
                Some(50)
            } else {
                any_number(t).filter(|n| *n <= 100)
            }
        };
        let by = t.iter().position(|w| *w == "by").and_then(|i| any_number(&t[i..])).filter(|n| *n <= 100);
        if has(t, &["volume", "sound"]) && t.len() <= 8 {
            return match (up, down) {
                (true, _) if by.is_some() || level().is_none() => Some(Action::VolumeStep(by.unwrap_or(10) as f32 / 100.0)),
                (_, true) if by.is_some() || level().is_none() => Some(Action::VolumeStep(-(by.unwrap_or(10) as f32) / 100.0)),
                _ => level().map(|n| Action::Volume(n as f32 / 100.0)),
            };
        }
        if has(t, &["brightness", "screen"]) {
            return match (up, down) {
                (true, _) if by.is_some() || level().is_none() => Some(Action::BrightnessStep(by.unwrap_or(15) as i32)),
                (_, true) if by.is_some() || level().is_none() => Some(Action::BrightnessStep(-(by.unwrap_or(15) as i32))),
                _ if t.contains(&"brightness") => level().map(|n| Action::Brightness(n as u8)),
                _ => None,
            };
        }
        if on != off {
            if t.windows(3).any(|w| w == ["do", "not", "disturb"]) || t.contains(&"focus") {
                return Some(Action::Dnd(on));
            }
            if t.contains(&"wifi") {
                return Some(Action::Radio("wifi", on));
            }
            if t.contains(&"bluetooth") || t.windows(2).any(|w| w == ["blue", "tooth"]) {
                return Some(Action::Radio("bluetooth", on));
            }
        }
        if has(t, &["weather", "temperature", "forecast", "umbrella"]) && t.len() <= 9 && !has(t, &["was", "were", "told", "said", "he", "she", "they"]) {
            return Some(Action::Ask("weather"));
        }
        None
    }

    /// "Search for ...", "ask Claude ...", "play ...": the rest is passed on as you said it.
    fn free_text(&self, text: &str) -> Option<Action> {
        let words: Vec<&str> = text.split_whitespace().collect();
        let clean: Vec<String> = words.iter().map(|w| canon(w)).collect();
        // Skip "can you", "please", "um".
        let start = (0..clean.len().min(6)).find(|&i| matches!(clean[i].as_str(), "search" | "google" | "look" | "ask" | "play"))?;
        if start > 0 && !key(&format!("{} x", clean[..start].join(" "))).eq("x") {
            return None;
        }
        let after = |ps: &[&str]| {
            ps.iter().find_map(|p| {
                let p: Vec<&str> = p.split(' ').collect();
                let end = start + p.len();
                (clean.len() > end && clean[start..end].iter().map(String::as_str).eq(p.iter().copied())).then(|| words[end..].join(" "))
            })
        };
        let tidy = |s: String| s.trim_matches(|c: char| ",.?! ".contains(c)).to_string();
        if let Some(q) = after(&["search the web for", "search google for", "search for", "search up", "search", "google", "look up"]).map(tidy).filter(|q| !q.is_empty()) {
            let low = q.to_lowercase();
            if let Some(q) = low.strip_suffix(" on youtube").and_then(|s| q.get(..s.len())) {
                return Some(Action::Go(format!("YouTube: {q}"), format!("https://www.youtube.com/results?search_query={}", encode(q))));
            }
            return Some(Action::Go(format!("Searching for {q}"), format!("https://www.google.com/search?q={}", encode(&q))));
        }
        if clean[start] == "ask" && clean.len() > start + 2 && bones(&clean[start + 1]) == bones("claude") {
            let q = tidy(words[start + 2..].join(" "));
            return (!q.is_empty()).then(|| Action::Go("Asking Claude".into(), format!("https://claude.ai/new?q={}", encode(&q))));
        }
        if self.has_spotify {
            let q = after(&["play me", "play"]).map(tidy)?;
            let low = q.to_lowercase();
            let q = low.strip_suffix(" on spotify").and_then(|s| q.get(..s.len())).map(str::to_string).unwrap_or(q);
            return (!key(&q).is_empty()).then(|| Action::Go(format!("{q} in Spotify"), format!("spotify:search:{}", encode(&q))));
        }
        None
    }
}

fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// "one hour and ten minutes", "half hour", "one and half hours", "ninety seconds"; a bare number is minutes.
fn duration(t: &[&str]) -> Option<u32> {
    let unit = |w: Option<&&str>| match w.copied() {
        Some("second" | "seconds" | "sec" | "secs") => Some(1u32),
        Some("minute" | "minutes" | "min" | "mins") => Some(60),
        Some("hour" | "hours") => Some(3600),
        _ => None,
    };
    let (mut i, mut total, mut last, mut bare) = (0, 0u32, 0u32, None);
    while i < t.len() {
        if t[i] == "half" {
            match unit(t.get(i + 1)) {
                Some(u) => {
                    total += u / 2;
                    i += 1;
                }
                None => total += last / 2,
            }
            i += 1;
        } else if let Some((n, used)) = number(&t[i..]) {
            i += used;
            let half = t.get(i) == Some(&"and") && t.get(i + 1) == Some(&"half") && unit(t.get(i + 2)).is_some();
            if half {
                i += 2;
            }
            if let Some(u) = unit(t.get(i)) {
                total = total.saturating_add(n.saturating_mul(u) + if half { u / 2 } else { 0 });
                last = u;
                i += 1;
            } else {
                bare = Some(n);
            }
        } else {
            if let Some(u) = unit(t.get(i)) {
                total += u;
                last = u;
            }
            i += 1;
        }
    }
    let s = if total > 0 { total } else { bare?.saturating_mul(60) };
    (1..=24 * 3600).contains(&s).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book() -> Phrasebook {
        let app = |n: &str| AppEntry { name: n.into(), id: n.to_lowercase() };
        Phrasebook::new(&["WhatsApp", "Google Chrome", "Calendar", "Spotify", "Claude", "Visual Studio Code", "Settings", "Discord", "Notepad"].map(app))
    }
    fn got(s: &str) -> Vec<Action> {
        book().understand(s).map(|u| u.actions).unwrap_or_default()
    }
    fn open(n: &str) -> Vec<Action> {
        vec![Action::Open(n.into(), n.to_lowercase())]
    }

    #[test]
    fn one_spelling_for_everything() {
        assert_eq!(canon("Volume 40"), "volume forty");
        assert_eq!(canon("Turn off Wi-Fi"), "turn off wi fi");
        assert_eq!(num_words(45), "forty five");
        assert_eq!(key("Um, could you please pause the music?"), "pause music");
        assert_eq!(key("What's the weather?"), key("what is the weather"));
        assert_eq!(number(&["forty", "five", "x"]), Some((45, 2)));
        assert_eq!(number(&["one", "hundred"]), Some((100, 2)));
    }

    #[test]
    fn hears_yes_and_no() {
        for (t, want) in [("Yes.", Some(true)), ("Yeah, do it", Some(true)), ("No, don't do it.", Some(false)), ("Nope", Some(false)), ("cancel", Some(false)), ("what time is it", None), ("", None)] {
            assert_eq!(yes_or_no(t), want, "{t}");
        }
        assert!(ask_first(&Action::CloseActive, true) && ask_first(&Action::Lock, false) && !ask_first(&Action::Lock, true));
    }

    #[test]
    fn hears_the_wake_word_however_it_is_written() {
        assert_eq!(after_wake("Hey Ledge, open WhatsApp.").as_deref(), Some("open WhatsApp."));
        assert_eq!(after_wake("Hey, letch. Pause.").as_deref(), Some("Pause."));
        assert_eq!(after_wake("Village.").as_deref(), Some(""));
        assert_eq!(after_wake("The hellage, what time is it?").as_deref(), None);
        assert_eq!(after_wake("so anyway hey ledge pause").as_deref(), Some("pause"));
        for other in ["Hey, legend!", "Hey, lads.", "the ledge was high", "Highlands,", "open the knowledge base", "hey let's go", "hey lady"] {
            assert_eq!(after_wake(other), None, "{other}");
        }
    }

    #[test]
    fn opens_and_closes_apps_even_misspelt() {
        assert_eq!(got("Open what's app."), open("WhatsApp"));
        assert_eq!(got("can you open chrome for me"), vec![Action::Open("Google Chrome".into(), "google chrome".into())]);
        assert_eq!(got("open cloud"), open("Claude"));
        assert_eq!(got("Open Spotifi"), open("Spotify"));
        assert_eq!(got("Discord"), open("Discord"));
        assert_eq!(got("close whatsapp"), vec![Action::Close("WhatsApp".into(), "whatsapp".into())]);
        assert_eq!(got("open calendar"), vec![Action::Panel("calendar")], "commands win over apps");
        assert_eq!(got("open the pod bay doors"), vec![]);
        assert_eq!(got("close this window"), vec![Action::CloseActive]);
    }

    #[test]
    fn understands_numbers() {
        assert_eq!(got("Set a timer for twelve minutes."), vec![Action::Timer(720)]);
        assert_eq!(got("timer for an hour and 10 minutes"), vec![Action::Timer(4200)]);
        assert_eq!(got("set a timer for half an hour"), vec![Action::Timer(1800)]);
        assert_eq!(got("one and a half hour timer"), vec![Action::Timer(5400)]);
        assert_eq!(got("set a 90 second timer"), vec![Action::Timer(90)]);
        assert_eq!(got("cancel the timer"), vec![Action::CancelTimer]);
        assert_eq!(got("Set the volume to 35%."), vec![Action::Volume(0.35)]);
        assert_eq!(got("turn the volume down by five"), vec![Action::VolumeStep(-0.05)]);
        assert_eq!(got("turn the volume up"), vec![Action::VolumeStep(0.1)]);
        assert_eq!(got("volume max"), vec![Action::Volume(1.0)]);
        assert_eq!(got("brightness 70"), vec![Action::Brightness(70)]);
        assert_eq!(got("turn down the brightness"), vec![Action::BrightnessStep(-15)]);
        assert_eq!(got("turn off the Wi-Fi"), vec![Action::Radio("wifi", false)]);
        assert_eq!(got("turn on do not disturb"), vec![Action::Dnd(true)]);
    }

    #[test]
    fn takes_two_requests_at_once() {
        assert_eq!(got("Pause the music and lock the computer"), vec![Action::Media("pause"), Action::Lock]);
        assert_eq!(got("open Spotify and WhatsApp"), [open("Spotify"), open("WhatsApp")].concat());
        assert_eq!(got("open spotify and dance"), vec![]);
    }

    #[test]
    fn passes_free_text_on() {
        assert_eq!(got("search for rock and roll"), vec![Action::Go("Searching for rock and roll".into(), "https://www.google.com/search?q=rock%20and%20roll".into())]);
        assert_eq!(got("Ask cloud, why is the sky blue?"), vec![Action::Go("Asking Claude".into(), "https://claude.ai/new?q=why%20is%20the%20sky%20blue".into())]);
        assert_eq!(got("play Blinding Lights on Spotify"), vec![Action::Go("Blinding Lights in Spotify".into(), "spotify:search:Blinding%20Lights".into())]);
        assert_eq!(got("play some music"), vec![Action::Media("play")]);
        assert_eq!(got("search"), vec![Action::Panel("launcher")]);
    }

    fn tag(a: &Action) -> String {
        match a {
            Action::Open(n, _) => format!("open {n}"),
            Action::Close(n, _) => format!("close {n}"),
            Action::CloseActive => "close active".into(),
            Action::Media(m) => m.to_string(),
            Action::Volume(v) => format!("volume {v}"),
            Action::VolumeStep(d) => if *d > 0.0 { "volume up" } else { "volume down" }.into(),
            Action::Mute(on) => if *on { "mute" } else { "unmute" }.into(),
            Action::Dnd(on) => if *on { "dnd on" } else { "dnd off" }.into(),
            Action::Radio(k, on) => format!("{k} {}", if *on { "on" } else { "off" }),
            Action::BrightnessStep(d) => if *d > 0 { "brighter" } else { "dimmer" }.into(),
            Action::Shell("taskManager") => "task manager".into(),
            Action::Shell(s) | Action::Panel(s) | Action::Ask(s) => s.to_string(),
            Action::CancelTimer => "cancel timer".into(),
            Action::Go(..) => "go".into(),
            other => format!("{other:?}").to_lowercase(),
        }
    }

    /// Requests in everyday words, with and without the sentence model.
    /// testdata/phrases.tsv must stay out of examples.txt, or this proves nothing.
    /// `LEDGE_MODELS=... cargo test --lib everyday_words -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_everyday_words() {
        let b = book();
        let file = std::env::var("LEDGE_PHRASES").ok().map(|p| std::fs::read_to_string(p).unwrap());
        let m = crate::meaning::Meaning::get().expect("models");
        let t = std::time::Instant::now();
        let (mut rules, mut both, mut asks, mut wrong, mut quiet, mut idle) = (0, 0, 0, 0, 0, 0);
        for l in file.as_deref().unwrap_or(include_str!("../testdata/phrases.tsv")).lines() {
            let (want, said) = l.split_once('\t').unwrap();
            let got = |u: Option<Understood>| u.map(|u| u.actions.iter().map(tag).collect::<Vec<_>>().join(" + ")).unwrap_or("none".into());
            let (r, x) = (got(b.understand(said)), got(b.understand_loosely(said, &|s| m.understand(s))));
            if want == "none" {
                idle += 1;
                quiet += usize::from(x == "none");
            } else {
                asks += 1;
                rules += usize::from(r == want);
                both += usize::from(x == want);
                wrong += usize::from(x != want && x != "none");
            }
            if x != want {
                println!("MISS\t{said}\twant {want}\tgot {x}\t(rules {r})\t{}", m.explain(said));
            }
        }
        println!("TOTAL requests {asks}: rules {rules}, with meaning {both}, wrong action {wrong}; chatter left alone {quiet}/{idle}; {:?}", t.elapsed());
        assert!(both * 100 >= asks * 88 && wrong * 100 <= asks * 10 && quiet * 100 >= idle * 80, "the sentence model got worse");
    }

    #[test]
    fn near_misses_only_do_harmless_things() {
        let u = book().understand("paused the music").unwrap();
        assert_eq!((u.actions, u.exact), (vec![Action::Media("pause")], false));
        assert_eq!(got("look the computer"), vec![]);
        for chatter in ["", "you", "I think we should leave", "that was a good one", "and then she said no way"] {
            assert_eq!(got(chatter), vec![], "{chatter}");
        }
    }
}
