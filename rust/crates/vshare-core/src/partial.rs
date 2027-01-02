//! What a receiver keeps when a connection drops, so the sender can continue instead of starting over.
//!
//! The incomplete file stays where it was being written. A small record next to the app's data says
//! which transfer it belongs to, who sent it and how many whole chunks are safe. The record is
//! untrusted input on the next start: every field is compared with the new offer before any byte of
//! the old file is reused, and the file is hashed again from disk.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Partial files older than this are deleted. The sender has almost certainly given up by then.
pub const PARTIAL_TTL_MS: u64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartialRecord {
    pub transfer_id: String,
    pub file_id: String,
    pub sender_id: String,
    pub name: String,
    pub size: u64,
    pub sha256: String,
    pub chunk_size: u64,
    /// Whole chunks that were received and written.
    pub chunks: u64,
    /// Length of the file on disk when the record was written.
    pub bytes: u64,
    /// Where the (incomplete, or when `done` complete) file is.
    pub path: String,
    pub done: bool,
    pub updated_at: u64,
}

/// A folder of small JSON records, one per file of an interrupted or finished transfer.
#[derive(Debug, Clone)]
pub struct PartialDir {
    dir: PathBuf,
}

impl PartialDir {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn key(transfer_id: &str, file_id: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(transfer_id.as_bytes());
        hasher.update([0]);
        hasher.update(file_id.as_bytes());
        hasher.finalize()[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn record_path(&self, transfer_id: &str, file_id: &str) -> PathBuf {
        self.dir
            .join(format!("{}.json", Self::key(transfer_id, file_id)))
    }

    /// Writes the record through a temporary file, so a crash never leaves half a record.
    pub fn save(&self, record: &PartialRecord) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.record_path(&record.transfer_id, &record.file_id);
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec(record).map_err(io::Error::other)?)?;
        std::fs::rename(&tmp, &path)
    }

    pub fn load(&self, transfer_id: &str, file_id: &str) -> Option<PartialRecord> {
        let bytes = std::fs::read(self.record_path(transfer_id, file_id)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    pub fn remove(&self, transfer_id: &str, file_id: &str) {
        let _ = std::fs::remove_file(self.record_path(transfer_id, file_id));
    }

    /// Deletes records older than `PARTIAL_TTL_MS`, and the incomplete files they point to. A file
    /// is removed only if it is still exactly as long as when the record was written, so a file the
    /// user replaced or kept working on is never touched. Unreadable records are removed too.
    pub fn sweep(&self, now: u64) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let record: Option<PartialRecord> = std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok());
            let Some(record) = record else {
                let _ = std::fs::remove_file(&path);
                continue;
            };
            if now.saturating_sub(record.updated_at) < PARTIAL_TTL_MS {
                continue;
            }
            if !record.done {
                let kept = Path::new(&record.path);
                if std::fs::metadata(kept).is_ok_and(|info| info.len() == record.bytes) {
                    let _ = std::fs::remove_file(kept);
                }
            }
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Hashes the first `length` bytes of a file, reading it in blocks.
pub async fn hash_prefix(path: &Path, length: u64) -> io::Result<Sha256> {
    use tokio::io::AsyncReadExt;
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut remaining = length;
    let mut buffer = vec![0u8; 1024 * 1024];
    while remaining > 0 {
        let want = remaining.min(buffer.len() as u64) as usize;
        let read = file.read(&mut buffer[..want]).await?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the partial file is shorter than its record says",
            ));
        }
        hasher.update(&buffer[..read]);
        remaining -= read as u64;
    }
    Ok(hasher)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(path: &Path, updated_at: u64, bytes: u64) -> PartialRecord {
        PartialRecord {
            transfer_id: "t".into(),
            file_id: "f".into(),
            sender_id: "s".into(),
            name: "a.bin".into(),
            size: 100,
            sha256: "00".into(),
            chunk_size: 10,
            chunks: 4,
            bytes,
            path: path.to_string_lossy().into_owned(),
            done: false,
            updated_at,
        }
    }

    #[test]
    fn saves_loads_and_removes() {
        let dir = tempfile::tempdir().unwrap();
        let partials = PartialDir::new(dir.path().join("p"));
        let rec = record(&dir.path().join("a.bin"), 5, 40);
        partials.save(&rec).unwrap();
        assert_eq!(partials.load("t", "f"), Some(rec));
        assert_eq!(partials.load("t", "other"), None);
        partials.remove("t", "f");
        assert_eq!(partials.load("t", "f"), None);
    }

    #[test]
    fn sweep_deletes_old_partials_only_when_the_file_is_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let partials = PartialDir::new(dir.path().join("p"));
        let old = dir.path().join("old.bin");
        let changed = dir.path().join("changed.bin");
        let fresh = dir.path().join("fresh.bin");
        std::fs::write(&old, [1u8; 40]).unwrap();
        std::fs::write(&changed, [1u8; 55]).unwrap(); // the user kept working on it
        std::fs::write(&fresh, [1u8; 40]).unwrap();
        let mut a = record(&old, 1, 40);
        a.file_id = "a".into();
        let mut b = record(&changed, 1, 40);
        b.file_id = "b".into();
        let mut c = record(&fresh, PARTIAL_TTL_MS + 10, 40);
        c.file_id = "c".into();
        for rec in [&a, &b, &c] {
            partials.save(rec).unwrap();
        }
        std::fs::write(dir.path().join("p").join("garbage.json"), b"not json").unwrap();
        partials.sweep(PARTIAL_TTL_MS + 20);
        assert!(!old.exists());
        assert!(changed.exists(), "a file that changed is left alone");
        assert!(fresh.exists());
        assert!(partials.load("t", "a").is_none() && partials.load("t", "b").is_none());
        assert!(partials.load("t", "c").is_some());
        assert!(!dir.path().join("p").join("garbage.json").exists());
    }

    #[tokio::test]
    async fn hashes_a_prefix_and_rejects_a_short_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x");
        std::fs::write(&path, b"hello world").unwrap();
        let prefix = hash_prefix(&path, 5).await.unwrap().finalize();
        assert_eq!(prefix.as_slice(), Sha256::digest(b"hello").as_slice());
        assert!(hash_prefix(&path, 50).await.is_err());
    }
}
