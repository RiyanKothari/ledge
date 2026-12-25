//! Now playing from Windows' media sessions (Spotify, browsers, any app that
//! shows in the volume flyout). Polled once a second; artwork read once per track.

use crate::hub;
use base64::Engine;
use serde::Serialize;
use std::sync::Mutex;
use std::time::Duration;
use tauri::AppHandle;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as Props,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::DataReader;

const MAX_ART_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Serialize, Clone, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    pub source_app: String,
    pub playing: bool,
    pub art: Option<String>,
    pub position_ms: i64,
    pub duration_ms: i64,
    /// Unix ms when `position_ms` was true; the UI extrapolates from here.
    pub updated_at: i64,
    pub can_seek: bool,
    /// None when the app doesn't expose it.
    pub shuffle: Option<bool>,
    /// "none", "track" or "list"; None when the app doesn't expose it.
    pub repeat: Option<String>,
}

/// 100ns ticks between 1601-01-01 and 1970-01-01.
const EPOCH_DIFF_TICKS: i64 = 116_444_736_000_000_000;

fn manager() -> windows::core::Result<Manager> {
    Manager::RequestAsync()?.join()
}

/// Apps Ledge paused while it listens (quiet.rs). To you they're still playing:
/// they go on when it's done, unless you ask for a pause.
static HELD: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn held() -> std::sync::MutexGuard<'static, Vec<String>> {
    HELD.lock().unwrap_or_else(|e| e.into_inner())
}

fn app_of(s: &Session) -> String {
    s.SourceAppUserModelId().map(|a| a.to_string()).unwrap_or_default()
}

fn status(s: &Session) -> Option<Status> {
    s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).ok()
}

/// Every app with something to play. Tests only ever see the player they started,
/// never your music.
fn sessions(mgr: &Manager) -> Vec<Session> {
    let all = mgr.GetSessions().map(|s| (&s).into_iter().collect::<Vec<_>>()).unwrap_or_default();
    if cfg!(test) {
        let mine = std::env::var("LEDGE_PLAYER").unwrap_or_else(|_| "none".into());
        return all.into_iter().filter(|s| app_of(s).to_lowercase().contains(&mine)).collect();
    }
    all
}

/// Pauses everything that's playing; how many apps that was.
pub fn hold() -> usize {
    let Ok(mgr) = manager() else { return 0 };
    let playing: Vec<Session> = sessions(&mgr).into_iter().filter(|s| status(s) == Some(Status::Playing)).collect();
    held().extend(playing.iter().map(app_of));
    for s in &playing {
        if !s.TryPauseAsync().and_then(|op| op.join()).unwrap_or(false) {
            let id = app_of(s);
            held().retain(|h| *h != id);
        }
    }
    held().len()
}

/// Lets what `hold` paused go on.
pub fn resume() {
    let ids = std::mem::take(&mut *held());
    if ids.is_empty() {
        return;
    }
    let Ok(mgr) = manager() else { return };
    for s in sessions(&mgr) {
        if ids.contains(&app_of(&s)) && !matches!(status(&s), Some(Status::Stopped | Status::Closed)) {
            let _ = s.TryPlayAsync().and_then(|op| op.join());
        }
    }
}

/// A session that is playing wins, then one Ledge is holding; otherwise
/// whatever Windows calls current.
fn pick(mgr: &Manager) -> Option<Session> {
    let all = sessions(mgr);
    let playing = all.iter().find(|s| status(s) == Some(Status::Playing));
    if let Some(s) = playing.or_else(|| all.iter().find(|s| held().contains(&app_of(s)))) {
        return Some(s.clone());
    }
    if cfg!(test) { None } else { mgr.GetCurrentSession().ok() }
}

fn read_art(props: &Props) -> Option<String> {
    let stream = props.Thumbnail().ok()?.OpenReadAsync().ok()?.join().ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > MAX_ART_BYTES {
        return None;
    }
    let mime = stream.ContentType().map(|s| s.to_string()).unwrap_or_default();
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    reader.LoadAsync(size as u32).ok()?.join().ok()?;
    let mut buf = vec![0u8; size as usize];
    reader.ReadBytes(&mut buf).ok()?;
    let mime = if mime.is_empty() { "image/png".to_string() } else { mime };
    Some(format!("data:{};base64,{}", mime, base64::engine::general_purpose::STANDARD.encode(buf)))
}

pub fn control(action: &str, position_ms: Option<i64>) -> bool {
    let run = || -> windows::core::Result<bool> {
        let mgr = manager()?;
        let Some(s) = pick(&mgr) else { return Ok(false) };
        if action == "toggle" {
            // Paused by Ledge, so "playing": pausing it means not going on later.
            let id = app_of(&s);
            let was = held().len();
            held().retain(|h| *h != id);
            if held().len() < was {
                return if status(&s) == Some(Status::Playing) { s.TryPauseAsync()?.join() } else { Ok(true) };
            }
        }
        let op = match action {
            "toggle" => s.TryTogglePlayPauseAsync()?,
            "next" => s.TrySkipNextAsync()?,
            "previous" => s.TrySkipPreviousAsync()?,
            "seek" => s.TryChangePlaybackPositionAsync(position_ms.unwrap_or(0).max(0) * 10_000)?,
            "shuffle" => {
                let on = s.GetPlaybackInfo()?.IsShuffleActive().and_then(|v| v.Value()).unwrap_or(false);
                s.TryChangeShuffleActiveAsync(!on)?
            }
            "repeat" => {
                use windows::Media::MediaPlaybackAutoRepeatMode as R;
                let now = s.GetPlaybackInfo()?.AutoRepeatMode().and_then(|v| v.Value()).unwrap_or(R::None);
                let next = if now == R::None { R::List } else if now == R::List { R::Track } else { R::None };
                s.TryChangeAutoRepeatModeAsync(next)?
            }
            _ => return Ok(false),
        };
        op.join()
    };
    run().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs an app that's playing (LEDGE_PLAYER: part of its id); no other is
    /// touched. `cargo test --lib media::tests::live_hold -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_hold() {
        let now = || -> Vec<(String, Option<Status>)> { sessions(&manager().unwrap()).into_iter().map(|s| (app_of(&s), status(&s))).collect() };
        let playing = |v: &[(String, Option<Status>)]| v.iter().filter(|(_, s)| *s == Some(Status::Playing)).map(|(a, _)| a.clone()).collect::<Vec<_>>();
        let wait = || std::thread::sleep(Duration::from_millis(600));
        let before = playing(&now());
        println!("playing: {before:?}");
        assert!(before.len() == 1, "start one player first");

        let t = std::time::Instant::now();
        assert_eq!(hold(), 1);
        println!("paused in {:?}", t.elapsed());
        wait();
        assert!(playing(&now()).is_empty());
        resume();
        wait();
        assert_eq!(playing(&now()), before, "goes on by itself");

        // "Hey Ledge, pause": it stays paused.
        hold();
        wait();
        assert!(control("toggle", None));
        resume();
        wait();
        assert!(playing(&now()).is_empty(), "a pause you asked for stays");

        // Paused before you woke Ledge: it stays paused.
        assert_eq!(hold(), 0);
        resume();
        wait();
        assert!(playing(&now()).is_empty());
    }
}

pub fn spawn(app: AppHandle) {
    std::thread::Builder::new()
        .name("ledge-media".into())
        .spawn(move || {
            let mut mgr: Option<Manager> = None;
            let mut art_key = String::new();
            let mut art: Option<String> = None;
            loop {
                if mgr.is_none() {
                    mgr = manager().ok();
                }
                let now = mgr.as_ref().and_then(|m| {
                    let s = pick(m)?;
                    let props = s.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
                    let title = props.Title().ok()?.to_string();
                    if title.is_empty() {
                        return None;
                    }
                    let artist = props.Artist().map(|a| a.to_string()).unwrap_or_default();
                    let key = format!("{title}\u{1f}{artist}");
                    // Apps often set artwork a moment after the title: retry until it arrives.
                    if key != art_key || art.is_none() {
                        art = read_art(&props);
                        art_key = key;
                    }
                    let info = s.GetPlaybackInfo().ok();
                    let shuffle = info.as_ref().and_then(|i| i.IsShuffleActive().ok()).and_then(|v| v.Value().ok());
                    let repeat = info.as_ref().and_then(|i| i.AutoRepeatMode().ok()).and_then(|v| v.Value().ok()).map(|m| {
                        use windows::Media::MediaPlaybackAutoRepeatMode as R;
                        if m == R::Track { "track" } else if m == R::List { "list" } else { "none" }.to_string()
                    });
                    let playing = info.as_ref().and_then(|i| i.PlaybackStatus().ok()) == Some(Status::Playing) || held().contains(&app_of(&s));
                    let can_seek = info
                        .as_ref()
                        .and_then(|i| i.Controls().ok())
                        .and_then(|c| c.IsPlaybackPositionEnabled().ok())
                        .unwrap_or(false);
                    let tl = s.GetTimelineProperties().ok();
                    let pos = tl.as_ref().and_then(|t| t.Position().ok()).map(|d| d.Duration / 10_000).unwrap_or(0);
                    let dur = tl
                        .as_ref()
                        .and_then(|t| Some(t.EndTime().ok()?.Duration - t.StartTime().ok()?.Duration))
                        .map(|d| d / 10_000)
                        .unwrap_or(0);
                    let upd = tl
                        .as_ref()
                        .and_then(|t| t.LastUpdatedTime().ok())
                        .map(|t| (t.UniversalTime - EPOCH_DIFF_TICKS) / 10_000)
                        .unwrap_or(0);
                    Some(NowPlaying {
                        title,
                        artist,
                        source_app: app_of(&s),
                        playing,
                        art: art.clone(),
                        position_ms: pos,
                        duration_ms: dur.max(0),
                        updated_at: upd,
                        can_seek,
                        shuffle,
                        repeat,
                    })
                });
                hub::publish(&app, "media", &now);
                std::thread::sleep(Duration::from_millis(1000));
            }
        })
        .expect("spawn media watcher");
}
