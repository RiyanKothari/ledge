//! The bigger voice models. They don't fit in the installer, so Ledge downloads
//! them once, when you turn voice on, and checks each against its SHA-256.
//! Until they're here it makes do with the small speech model it comes with.

use crate::hub;
use serde::Serialize;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::AppHandle;

pub fn dir() -> PathBuf {
    if let Some(d) = std::env::var_os("LEDGE_MODELS") {
        return d.into();
    }
    dirs::data_local_dir().unwrap_or_default().join("app.ledge.dock").join("models")
}

struct Item {
    file: &'static str,
    /// Pinned to a commit, so what's downloaded can't change.
    url: &'static str,
    size: u64,
    sha256: &'static str,
}

const ITEMS: [Item; 7] = [
    // Small ones first: voice identity and meaning work before the big one is in.
    Item {
        file: "meaning-vocab.txt",
        url: "https://huggingface.co/Xenova/all-MiniLM-L6-v2/resolve/751bff37182d3f1213fa05d7196b954e230abad9/vocab.txt",
        size: 231_508,
        sha256: "07eced375cec144d27c900241f3e339478dec958f92fddbc551f295c992038a3",
    },
    Item {
        file: "meaning.onnx",
        url: "https://huggingface.co/Xenova/all-MiniLM-L6-v2/resolve/751bff37182d3f1213fa05d7196b954e230abad9/onnx/model_int8.onnx",
        size: 22_972_370,
        sha256: "afdb6f1a0e45b715d0bb9b11772f032c399babd23bfc31fed1c170afc848bdb1",
    },
    Item {
        file: "speaker.onnx",
        url: "https://huggingface.co/csukuangfj/speaker-embedding-models/resolve/7829dca2f727a909e19d85983779c16db91a8f98/wespeaker_en_voxceleb_resnet34_LM.onnx",
        size: 26_530_589,
        sha256: "ce2c5db3fb2c438f1d58de35577c951bc27ea0d41ef74968de4a480a1a59e39b",
    },
    Item {
        file: "words-tokens.txt",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/resolve/84b478d541cdbf0c296a7ab5f1e20a6f8f998114/tokens.txt",
        size: 9_384,
        sha256: "ec182b70dd42113aff6c5372c75cac58c952443eb22322f57bbd7f53977d497d",
    },
    Item {
        file: "words-joiner.onnx",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/resolve/84b478d541cdbf0c296a7ab5f1e20a6f8f998114/joiner.int8.onnx",
        size: 1_739_080,
        sha256: "77a29f3e5ac7d37074e0af465391b80f314015d5b97f0f90c6c7767f1d56f428",
    },
    Item {
        file: "words-decoder.onnx",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/resolve/84b478d541cdbf0c296a7ab5f1e20a6f8f998114/decoder.int8.onnx",
        size: 7_257_753,
        sha256: "4d097bae3bac5c96018d5293ba39f1b657296102b142affda40378f38b020f41",
    },
    Item {
        file: "words-encoder.onnx",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/resolve/84b478d541cdbf0c296a7ab5f1e20a6f8f998114/encoder.int8.onnx",
        size: 652_282_309,
        sha256: "92a10bd9c23936ea0566c29f963bc57c2a5df4261b6a8921c39abea66557ca8b",
    },
];

fn here(i: &Item) -> bool {
    std::fs::metadata(dir().join(i.file)).is_ok_and(|m| m.len() == i.size)
}

/// Everything is downloaded (each file was checked before it got its name).
pub fn ready() -> bool {
    ITEMS.iter().all(here)
}

fn total() -> u64 {
    ITEMS.iter().map(|i| i.size).sum()
}

#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    /// "missing", "downloading", "ready", "error"
    state: &'static str,
    done: u64,
    total: u64,
    error: String,
}

fn publish(app: &AppHandle, state: &'static str, done: u64, error: String) {
    hub::publish(app, "voice-models", &Progress { state, done, total: total(), error });
}

static BUSY: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

/// Tells Settings where things stand, and carries on with a download that was cut short.
pub fn start(app: &AppHandle) {
    let begun = std::fs::read_dir(dir()).is_ok_and(|d| d.flatten().any(|f| f.path().extension().is_some_and(|e| e == "part")));
    if ready() {
        publish(app, "ready", total(), String::new());
    } else if begun && crate::config::get().wake_word {
        download(app);
    } else {
        publish(app, "missing", 0, String::new());
    }
}

pub fn cancel() {
    STOP.store(true, Ordering::SeqCst);
}

/// Downloads whatever is missing, in the background.
pub fn download(app: &AppHandle) {
    STOP.store(false, Ordering::SeqCst);
    if ready() || BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut done: u64 = ITEMS.iter().filter(|i| here(i)).map(|i| i.size).sum();
        publish(&app, "downloading", done, String::new());
        let mut failed = String::new();
        for i in ITEMS.iter().filter(|i| !here(i)) {
            let mut tries = 0;
            loop {
                let a = app.clone();
                match fetch(i, &dir(), move |n| publish(&a, "downloading", done + n, String::new())).await {
                    Ok(()) => break,
                    Err(_) if STOP.load(Ordering::SeqCst) => break,
                    Err(e) => {
                        crate::voice::log_line(&format!("downloading {}: {e}", i.file));
                        tries += 1;
                        if tries == 4 {
                            failed = e;
                            break;
                        }
                        tokio::time::sleep(Duration::from_secs(3 * tries)).await;
                    }
                }
            }
            if !failed.is_empty() || STOP.load(Ordering::SeqCst) {
                break;
            }
            done += i.size;
        }
        BUSY.store(false, Ordering::SeqCst);
        if ready() {
            crate::ear::reload();
            publish(&app, "ready", total(), String::new());
            std::thread::spawn(crate::meaning::Meaning::get);
        } else if failed.is_empty() {
            publish(&app, "missing", 0, String::new());
        } else {
            publish(&app, "error", done, failed);
        }
    });
}

/// Downloads one file next to where it goes, picking up where it stopped, and
/// gives it its name only once its contents are what they should be.
async fn fetch(i: &'static Item, dir: &Path, mut on: impl FnMut(u64)) -> Result<(), String> {
    let say = |e: reqwest::Error| if e.is_connect() || e.is_timeout() { "the internet connection dropped".to_string() } else { e.without_url().to_string() };
    let disk = |e: std::io::Error| format!("couldn't save it ({e})");
    std::fs::create_dir_all(dir).map_err(disk)?;
    let part = dir.join(format!("{}.part", i.file));
    let mut f = std::fs::OpenOptions::new().create(true).read(true).append(true).open(&part).map_err(disk)?;
    let mut have = f.metadata().map_err(disk)?.len();
    if have > i.size {
        f.set_len(0).map_err(disk)?;
        have = 0;
    }
    if have < i.size {
        let client = reqwest::Client::builder().connect_timeout(Duration::from_secs(20)).read_timeout(Duration::from_secs(30)).build().map_err(say)?;
        let mut r = client.get(i.url).header("Range", format!("bytes={have}-")).send().await.map_err(say)?.error_for_status().map_err(say)?;
        if r.status().as_u16() != 206 {
            f.set_len(0).map_err(disk)?; // the whole file is coming
            have = 0;
        }
        let mut told = have;
        while let Some(c) = r.chunk().await.map_err(say)? {
            if STOP.load(Ordering::SeqCst) {
                return Err("stopped".into());
            }
            have += c.len() as u64;
            if have > i.size {
                break;
            }
            f.write_all(&c).map_err(disk)?;
            if have - told > 4 << 20 {
                told = have;
                on(have);
            }
        }
    }
    let ok = have == i.size
        && tauri::async_runtime::spawn_blocking(move || {
            f.seek(SeekFrom::Start(0)).ok()?;
            sha256(f).ok()
        })
        .await
        .ok()
        .flatten()
        .is_some_and(|h| h == i.sha256);
    if !ok {
        let _ = std::fs::remove_file(&part);
        return Err("the download arrived damaged".into());
    }
    std::fs::rename(&part, dir.join(i.file)).map_err(disk)
}

/// With Windows' own cryptography.
fn sha256(mut f: impl Read) -> Result<String, String> {
    use windows::Win32::Security::Cryptography::{BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash, BCryptHashData};
    let mut h = BCRYPT_HASH_HANDLE::default();
    let mut out = [0u8; 32];
    unsafe {
        BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut h, None, None, 0).ok().map_err(|e| e.message())?;
        let mut buf = vec![0u8; 1 << 20];
        let r = loop {
            match f.read(&mut buf) {
                Ok(0) => break BCryptFinishHash(h, &mut out, 0).ok().map_err(|e| e.message()),
                Ok(n) => {
                    if let Err(e) = BCryptHashData(h, &buf[..n], 0).ok() {
                        break Err(e.message());
                    }
                }
                Err(e) => break Err(e.to_string()),
            }
        };
        let _ = BCryptDestroyHash(h);
        r?;
    }
    Ok(out.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_like_everyone_else() {
        assert_eq!(sha256(&b"abc"[..]).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(sha256(&b""[..]).unwrap(), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    }

    #[test]
    fn every_model_is_pinned() {
        for i in &ITEMS {
            assert!(i.url.starts_with("https://huggingface.co/") && i.sha256.len() == 64 && i.size > 0, "{}", i.file);
        }
    }

    /// Downloads the smallest models for real: from nothing, then from half.
    #[test]
    #[ignore]
    fn live_download() {
        let d = std::env::temp_dir().join("ledge-models-test");
        let _ = std::fs::remove_dir_all(&d);
        for i in ITEMS.iter().filter(|i| i.size < 1_000_000) {
            tauri::async_runtime::block_on(fetch(i, &d, |_| ())).unwrap();
            let whole = std::fs::read(d.join(i.file)).unwrap();
            std::fs::write(d.join(format!("{}.part", i.file)), &whole[..whole.len() / 2]).unwrap();
            tauri::async_runtime::block_on(fetch(i, &d, |_| ())).unwrap();
            assert_eq!(std::fs::read(d.join(i.file)).unwrap(), whole);
            // Damaged: refused, and gone.
            std::fs::write(d.join(format!("{}.part", i.file)), vec![7u8; i.size as usize]).unwrap();
            assert!(tauri::async_runtime::block_on(fetch(i, &d, |_| ())).is_err());
            assert!(!d.join(format!("{}.part", i.file)).exists());
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
