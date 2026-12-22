//! The last value of each live channel ("system", "media", "ai", ...).
//! Background workers publish here; a window that mounts later asks for
//! the latest value instead of waiting for the next tick.

use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use tauri::{AppHandle, Emitter};

static LAST: LazyLock<Mutex<HashMap<String, Value>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn publish<T: Serialize>(app: &AppHandle, channel: &str, value: &T) {
    let Ok(v) = serde_json::to_value(value) else { return };
    {
        let mut map = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if map.get(channel) == Some(&v) {
            return; // unchanged: don't wake the UI
        }
        map.insert(channel.to_string(), v.clone());
    }
    let _ = app.emit(channel, v);
}

pub fn last(channel: &str) -> Option<Value> {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).get(channel).cloned()
}

// ---------- resting pollers ----------

static WAKES: Mutex<u64> = Mutex::new(0);
static WOKEN: std::sync::Condvar = std::sync::Condvar::new();

/// The dock or a panel is coming on screen (or something just changed):
/// every resting poller refreshes now instead of at its next tick.
pub fn wake() {
    *WAKES.lock().unwrap_or_else(|e| e.into_inner()) += 1;
    WOKEN.notify_all();
}

/// Sleeps for `d`, or until `wake`.
pub fn rest(d: std::time::Duration) {
    let g = WAKES.lock().unwrap_or_else(|e| e.into_inner());
    let was = *g;
    let _ = WOKEN.wait_timeout_while(g, d, |n| *n == was);
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    #[test]
    fn wake_ends_a_rest_early() {
        let t = std::thread::spawn(|| {
            let t = Instant::now();
            super::rest(Duration::from_secs(20));
            t.elapsed()
        });
        // Keep nudging until it returns, so the test can't race the thread's start.
        while !t.is_finished() {
            std::thread::sleep(Duration::from_millis(10));
            super::wake();
        }
        assert!(t.join().unwrap() < Duration::from_secs(5));
    }
}
