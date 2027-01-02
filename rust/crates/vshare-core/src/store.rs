//! Settings and history in one JSON file. Same layout as the Electron app's `vshare-store.json`,
//! so an existing store can be reused. Writes go to a temp file first and are renamed into place,
//! so a crash cannot leave a half-written file.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use vshare_protocol::{random_hex, DEFAULT_PORT};

use crate::model::{HistoryEntry, Language, Settings, SettingsPatch, ThemeMode};

pub const HISTORY_LIMIT: usize = 500;
const SAVE_DELAY: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoreFile {
    settings: Settings,
    history: Vec<HistoryEntry>,
}

pub fn new_id() -> String {
    random_hex(6)
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Settings {
    /// First-run settings. The caller supplies the platform's device name and download folder.
    pub fn defaults(device_name: &str, download_dir: &str) -> Self {
        let name: String = device_name.chars().take(64).collect();
        Settings {
            device_id: random_hex(16),
            device_name: if name.is_empty() {
                "My device".into()
            } else {
                name
            },
            port: DEFAULT_PORT,
            download_dir: download_dir.to_owned(),
            theme: ThemeMode::System,
            language: Language::En,
            allow_manual_connections: true,
        }
    }
}

pub struct Store {
    file: PathBuf,
    data: Mutex<StoreFile>,
    save_pending: AtomicBool,
}

impl Store {
    /// Opens the store at `file`, creating its folder. A corrupt file is moved aside and replaced.
    /// The folder that holds the store file. Other app data, such as partial-file records, goes here.
    pub fn data_dir(&self) -> PathBuf {
        self.file
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default()
    }

    pub fn open(file: impl Into<PathBuf>, defaults: Settings) -> Arc<Self> {
        let file = file.into();
        if let Some(dir) = file.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let data = load(&file, defaults);
        Arc::new(Self {
            file,
            data: Mutex::new(data),
            save_pending: AtomicBool::new(false),
        })
    }

    pub fn settings(&self) -> Settings {
        self.data.lock().expect("store lock").settings.clone()
    }

    pub fn history(&self) -> Vec<HistoryEntry> {
        self.data.lock().expect("store lock").history.clone()
    }

    pub fn update_settings(&self, patch: SettingsPatch) -> Settings {
        let updated = {
            let mut data = self.data.lock().expect("store lock");
            let s = &mut data.settings;
            if let Some(name) = patch.device_name {
                let name: String = name.trim().chars().take(64).collect();
                if !name.is_empty() {
                    s.device_name = name;
                }
            }
            if let Some(port) = patch.port {
                s.port = port;
            }
            if let Some(dir) = patch.download_dir {
                if !dir.trim().is_empty() {
                    s.download_dir = dir;
                }
            }
            if let Some(theme) = patch.theme {
                s.theme = theme;
            }
            if let Some(language) = patch.language {
                s.language = language;
            }
            if let Some(allow) = patch.allow_manual_connections {
                s.allow_manual_connections = allow;
            }
            s.clone()
        };
        self.save_now();
        updated
    }

    /// Saves are batched: a folder of thousands of files adds one row each, without a disk write each.
    pub fn add_history(self: &Arc<Self>, entry: HistoryEntry) {
        {
            let mut data = self.data.lock().expect("store lock");
            data.history.insert(0, entry);
            data.history.truncate(HISTORY_LIMIT);
        }
        self.save_soon();
    }

    pub fn clear_history(&self) {
        self.data.lock().expect("store lock").history.clear();
        self.save_now();
    }

    /// Writes any batched changes now. Call before the app quits.
    pub fn flush(&self) {
        self.save_now();
    }

    fn save_soon(self: &Arc<Self>) {
        if self.save_pending.swap(true, Ordering::SeqCst) {
            return;
        }
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                let store = self.clone();
                runtime.spawn(async move {
                    tokio::time::sleep(SAVE_DELAY).await;
                    store.save_now();
                });
            }
            Err(_) => self.save_now(),
        }
    }

    fn save_now(&self) {
        self.save_pending.store(false, Ordering::SeqCst);
        let json = {
            let data = self.data.lock().expect("store lock");
            serde_json::to_string_pretty(&*data)
        };
        let Ok(json) = json else { return };
        let temp = with_suffix(&self.file, ".tmp");
        if fs::write(&temp, json).is_ok() {
            let _ = fs::rename(&temp, &self.file);
        }
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn load(file: &Path, defaults: Settings) -> StoreFile {
    let fresh = |settings: Settings| StoreFile {
        settings,
        history: Vec::new(),
    };
    let Ok(text) = fs::read_to_string(file) else {
        return fresh(defaults);
    };

    // Old files may lack newer settings, so merge field by field over the defaults.
    let parsed: Result<serde_json::Value, _> = serde_json::from_str(&text);
    let Ok(value) = parsed else {
        let _ = fs::rename(file, with_suffix(file, &format!(".corrupt-{}", now_ms())));
        return fresh(defaults);
    };
    let mut merged = serde_json::to_value(&defaults).expect("settings serialize");
    if let (Some(base), Some(saved)) = (
        merged.as_object_mut(),
        value.get("settings").and_then(|s| s.as_object()),
    ) {
        for (key, field) in saved {
            base.insert(key.clone(), field.clone());
        }
    }
    let settings = serde_json::from_value(merged).unwrap_or(defaults);
    let history = value
        .get("history")
        .and_then(|h| h.as_array())
        .map(|rows| {
            rows.iter()
                .filter_map(|row| serde_json::from_value(row.clone()).ok())
                .collect()
        })
        .unwrap_or_default();
    StoreFile { settings, history }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Direction, HistoryStatus};

    fn entry(n: u64) -> HistoryEntry {
        HistoryEntry {
            id: format!("id{n}"),
            direction: Direction::Receive,
            name: format!("f{n}"),
            size: n,
            peer: "p".into(),
            status: HistoryStatus::Done,
            when: n,
            location: None,
        }
    }

    #[test]
    fn settings_persist_and_device_id_is_stable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.json");
        let store = Store::open(&path, Settings::defaults("PC", "/d"));
        let id = store.settings().device_id;
        assert_eq!(id.len(), 32);
        store.update_settings(SettingsPatch {
            device_name: Some("Desk".into()),
            port: Some(5000),
            ..Default::default()
        });
        let again = Store::open(&path, Settings::defaults("Other", "/x"));
        assert_eq!(again.settings().device_id, id);
        assert_eq!(again.settings().device_name, "Desk");
        assert_eq!(again.settings().port, 5000);
    }

    #[test]
    fn history_is_newest_first_and_capped() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("s.json"), Settings::defaults("PC", "/d"));
        for n in 0..(HISTORY_LIMIT as u64 + 20) {
            store.add_history(entry(n));
        }
        let history = store.history();
        assert_eq!(history.len(), HISTORY_LIMIT);
        assert_eq!(history[0].id, format!("id{}", HISTORY_LIMIT + 19));
        store.flush();
        store.clear_history();
        assert!(store.history().is_empty());
    }

    #[test]
    fn corrupt_file_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        fs::write(&path, "{ not json").unwrap();
        let store = Store::open(&path, Settings::defaults("PC", "/d"));
        assert_eq!(store.settings().device_name, "PC");
        let corrupt = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_string_lossy().contains("corrupt"));
        assert!(corrupt);
    }

    #[test]
    fn reads_a_store_written_by_the_electron_app() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        fs::write(&path, r#"{"settings":{"deviceId":"abc","deviceName":"Old","port":47800,"downloadDir":"C:\\x","theme":"dark"},
            "history":[{"id":"1","direction":"send","name":"a.txt","size":3,"peer":"Phone","status":"done","when":5,"location":null}]}"#).unwrap();
        let store = Store::open(&path, Settings::defaults("PC", "/d"));
        assert_eq!(store.settings().device_id, "abc");
        assert_eq!(store.settings().theme, ThemeMode::Dark);
        assert!(store.settings().allow_manual_connections); // missing field falls back to the default
        assert_eq!(store.settings().language, Language::En); // so does the language
        assert_eq!(store.history().len(), 1);
    }

    #[test]
    fn language_is_saved_and_reloaded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        let store = Store::open(&path, Settings::defaults("PC", "/d"));
        store.update_settings(SettingsPatch {
            language: Some(Language::Ta),
            ..SettingsPatch::default()
        });
        drop(store);
        let again = Store::open(&path, Settings::defaults("PC", "/d"));
        assert_eq!(again.settings().language, Language::Ta);
    }

    #[test]
    fn every_language_round_trips_through_settings_json() {
        for language in [
            Language::En,
            Language::ZhHans,
            Language::Hi,
            Language::Es,
            Language::Ar,
            Language::Fr,
            Language::Bn,
            Language::Pt,
            Language::Ta,
        ] {
            let json = serde_json::to_string(&language).unwrap();
            assert_eq!(json, format!("\"{}\"", language.code()));
            assert_eq!(serde_json::from_str::<Language>(&json).unwrap(), language);
        }
    }

    #[test]
    fn an_unknown_language_code_reads_as_english() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        fs::write(&path, r#"{"settings":{"deviceId":"abc","deviceName":"N","port":47800,"downloadDir":"/d","theme":"dark","language":"xx-Future"},"history":[]}"#).unwrap();
        let store = Store::open(&path, Settings::defaults("PC", "/d"));
        assert_eq!(store.settings().device_id, "abc"); // the file was still read
        assert_eq!(store.settings().language, Language::En);
    }
}
