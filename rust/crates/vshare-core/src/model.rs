//! The data the UI sees. Field names and values match `apps/desktop/electron/shared.ts`, so the
//! existing React UI works unchanged.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

/// Interface language. Older settings files have none, and a code this build does not know (a
/// settings file written by a newer version, say) also reads as English.
///
/// The serde names are the BCP 47 codes used by the UI's language registry
/// (`rust/ui/src/languages.ts`); `npm run check:locales` fails if the two lists differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub enum Language {
    #[default]
    #[serde(rename = "en")]
    En,
    #[serde(rename = "zh-Hans")]
    ZhHans,
    #[serde(rename = "hi")]
    Hi,
    #[serde(rename = "es")]
    Es,
    #[serde(rename = "ar")]
    Ar,
    #[serde(rename = "fr")]
    Fr,
    #[serde(rename = "bn")]
    Bn,
    #[serde(rename = "pt")]
    Pt,
    #[serde(rename = "ta")]
    Ta,
}

impl<'de> Deserialize<'de> for Language {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = String::deserialize(deserializer)?;
        Ok(Language::from_code(&code))
    }
}

impl Language {
    /// Unknown codes read as English rather than making the whole settings file unreadable.
    pub fn from_code(code: &str) -> Language {
        [
            Language::En,
            Language::ZhHans,
            Language::Hi,
            Language::Es,
            Language::Ar,
            Language::Fr,
            Language::Bn,
            Language::Pt,
            Language::Ta,
        ]
        .into_iter()
        .find(|language| language.code() == code)
        .unwrap_or_default()
    }

    /// The code used in settings files, the UI and the locale file names.
    pub fn code(self) -> &'static str {
        match self {
            Language::En => "en",
            Language::ZhHans => "zh-Hans",
            Language::Hi => "hi",
            Language::Es => "es",
            Language::Ar => "ar",
            Language::Fr => "fr",
            Language::Bn => "bn",
            Language::Pt => "pt",
            Language::Ta => "ta",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub device_id: String,
    pub device_name: String,
    pub port: u16,
    pub download_dir: String,
    pub theme: ThemeMode,
    #[serde(default)]
    pub language: Language,
    /// Accept senders that connect by IP:port without scanning the QR code.
    pub allow_manual_connections: bool,
}

/// A partial update from the UI. `device_id` can never be changed.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsPatch {
    pub device_name: Option<String>,
    pub port: Option<u16>,
    pub download_dir: Option<String>,
    pub theme: Option<ThemeMode>,
    pub language: Option<Language>,
    pub allow_manual_connections: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TransferState {
    Preparing,
    Connecting,
    Verifying,
    Waiting,
    Sending,
    Receiving,
    Paused,
    Done,
    Declined,
    Cancelled,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Send,
    Receive,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferView {
    pub id: String,
    pub direction: Direction,
    pub peer: String,
    pub file_names: Vec<String>,
    pub file_count: usize,
    pub total_bytes: u64,
    pub bytes_done: u64,
    pub current_file: Option<String>,
    pub state: TransferState,
    pub paused: bool,
    pub verification_code: Option<String>,
    pub error: Option<String>,
    pub started_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HistoryStatus {
    Done,
    Declined,
    Cancelled,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: String,
    pub direction: Direction,
    pub name: String,
    pub size: u64,
    pub peer: String,
    pub status: HistoryStatus,
    pub when: u64,
    pub location: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingOffer {
    pub id: String,
    pub peer: String,
    pub file_names: Vec<String>,
    pub file_count: usize,
    pub total_bytes: u64,
    pub verification_code: String,
    pub expires_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListenInfo {
    pub listening: bool,
    pub host: Option<String>,
    pub port: u16,
    pub pair_uri: Option<String>,
    pub pair_expires_at: Option<u64>,
    pub qr_data_url: Option<String>,
    pub error: Option<String>,
}

/// A device paired with this computer. `address` looks like `AA:BB:CC:DD:EE:FF`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BluetoothDeviceInfo {
    pub name: String,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BluetoothPairedResult {
    Ok { devices: Vec<BluetoothDeviceInfo> },
    Err { error: String },
}

impl Serialize for BluetoothPairedResult {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(2))?;
        match self {
            BluetoothPairedResult::Ok { devices } => {
                map.serialize_entry("ok", &true)?;
                map.serialize_entry("devices", devices)?;
            }
            BluetoothPairedResult::Err { error } => {
                map.serialize_entry("ok", &false)?;
                map.serialize_entry("error", error)?;
            }
        }
        map.end()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BluetoothInfo {
    pub available: bool,
    pub accepting: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub settings: Settings,
    pub listen: ListenInfo,
    pub local_addresses: Vec<String>,
    pub transfers: Vec<TransferView>,
    pub history: Vec<HistoryEntry>,
    pub offers: Vec<PendingOffer>,
    pub bluetooth: BluetoothInfo,
    /// Outgoing transfers that lost their connection after the receiver accepted them.
    #[serde(default)]
    pub resumable: Vec<ResumableView>,
}

/// A send that can continue where it stopped. Only held in memory: after a restart the user sends
/// again, and the receiver still keeps what it already has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumableView {
    pub id: String,
    pub peer: String,
    pub file_names: Vec<String>,
    pub file_count: usize,
    pub total_bytes: u64,
    pub interrupted_at: u64,
}

/// `name` is the path the receiver sees. For folder contents it includes the folder: `Trip/day1/a.txt`.
/// `path` is a file path, or a content URI on Android.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickedFile {
    pub path: String,
    pub name: String,
    pub size: u64,
}

/// The result of starting a transfer. Serialized as `{ok: true}` or `{ok: false, error}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    Err(String),
}

impl Outcome {
    pub fn err(text: impl Into<String>) -> Self {
        Outcome::Err(text.into())
    }
}

impl Serialize for Outcome {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self {
            Outcome::Ok => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("ok", &true)?;
                map.end()
            }
            Outcome::Err(error) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("ok", &false)?;
                map.serialize_entry("error", error)?;
                map.end()
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TransferAction {
    Pause,
    Resume,
    Cancel,
}
