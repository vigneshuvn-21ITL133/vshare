//! Local file access: sendable sources, safe receive sinks, and picking folder contents.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use tokio::fs::{self, File, OpenOptions};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use vshare_protocol::{safe_relative_segments, FileSink, FileSource, MAX_FILES_PER_OFFER};

use crate::model::PickedFile;

pub fn mime_for(name: &str) -> &'static str {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "txt" => "text/plain",
        "pdf" => "application/pdf",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "mp4" => "video/mp4",
        "mp3" => "audio/mpeg",
        "zip" => "application/zip",
        "json" => "application/json",
        _ => "application/octet-stream",
    }
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Turns picked paths into sendable files. A folder becomes all of its files, named relative to the
/// folder's parent (`Trip/day1/a.txt`). Symbolic links are skipped so a link cannot pull in files
/// from outside the folder.
pub async fn expand_paths(paths: &[String]) -> Result<Vec<PickedFile>, String> {
    let mut out = Vec::new();
    for path in paths {
        let path = PathBuf::from(path);
        let info = fs::metadata(&path)
            .await
            .map_err(|e| format!("{}: {e}", file_name_of(&path)))?;
        if info.is_file() {
            out.push(PickedFile {
                path: path.to_string_lossy().into_owned(),
                name: file_name_of(&path),
                size: info.len(),
            });
        } else if info.is_dir() {
            let root = file_name_of(&path);
            let before = out.len();
            walk(&path, &root, &mut out).await?;
            if out.len() == before {
                return Err(format!("\"{root}\" has no files to send."));
            }
        } else {
            return Err(format!("{} is not a file or folder.", file_name_of(&path)));
        }
        if out.len() > MAX_FILES_PER_OFFER {
            return Err(format!(
                "Too many files. Send at most {MAX_FILES_PER_OFFER} at a time."
            ));
        }
    }
    Ok(out)
}

async fn walk(dir: &Path, prefix: &str, out: &mut Vec<PickedFile>) -> Result<(), String> {
    // An explicit stack avoids deep async recursion on deeply nested folders.
    let mut stack = vec![(dir.to_path_buf(), prefix.to_owned())];
    while let Some((dir, prefix)) = stack.pop() {
        let mut entries = fs::read_dir(&dir)
            .await
            .map_err(|e| format!("{}: {e}", file_name_of(&dir)))?;
        let mut children = Vec::new();
        while let Some(entry) = entries.next_entry().await.map_err(|e| e.to_string())? {
            children.push(entry);
        }
        children.sort_by_key(|entry| entry.file_name());
        for entry in children {
            let file_type = entry.file_type().await.map_err(|e| e.to_string())?;
            if file_type.is_symlink() {
                continue;
            }
            let entry_name = entry.file_name().to_string_lossy().into_owned();
            let name = format!("{prefix}/{entry_name}");
            if file_type.is_dir() {
                stack.push((entry.path(), name));
            } else if file_type.is_file() {
                if safe_relative_segments(&name).is_none() {
                    return Err(format!("\"{entry_name}\" has a name that cannot be sent."));
                }
                let info = entry.metadata().await.map_err(|e| e.to_string())?;
                out.push(PickedFile {
                    path: entry.path().to_string_lossy().into_owned(),
                    name,
                    size: info.len(),
                });
                if out.len() > MAX_FILES_PER_OFFER {
                    return Err(format!(
                        "Too many files. Send at most {MAX_FILES_PER_OFFER} at a time."
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Reads a local file in ranges. The file is opened per read, so nothing stays locked between chunks.
pub struct FsSource {
    path: PathBuf,
    name: String,
    size: u64,
}

impl FsSource {
    pub async fn open(path: &Path, display_name: Option<&str>) -> io::Result<Arc<Self>> {
        let info = fs::metadata(path).await?;
        if !info.is_file() {
            return Err(io::Error::other(format!(
                "{} is not a regular file",
                file_name_of(path)
            )));
        }
        let name = display_name
            .map(str::to_owned)
            .unwrap_or_else(|| file_name_of(path));
        Ok(Arc::new(Self {
            path: path.to_path_buf(),
            name,
            size: info.len(),
        }))
    }
}

#[async_trait]
impl FileSource for FsSource {
    fn name(&self) -> &str {
        &self.name
    }
    fn size(&self) -> u64 {
        self.size
    }
    fn mime(&self) -> &str {
        mime_for(&self.name)
    }
    async fn read(&self, offset: u64, length: usize) -> io::Result<Vec<u8>> {
        let mut file = File::open(&self.path).await?;
        file.seek(io::SeekFrom::Start(offset)).await?;
        let mut buffer = Vec::with_capacity(length);
        file.take(length as u64).read_to_end(&mut buffer).await?;
        Ok(buffer)
    }
}

/// Returns a path inside `dir` that does not exist yet: `name.ext`, then `name (2).ext`, and so on.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(name);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (2..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|candidate| !candidate.exists())
        .expect("an unused name exists")
}

/// Strips reserved Windows characters and names from a name sent by a peer.
pub fn sanitize_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
                || (c as u32) < 0x20
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim_end_matches(['.', ' ']).to_owned();
    let stem = cleaned.split('.').next().unwrap_or("").to_ascii_lowercase();
    let reserved = matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.as_bytes()[3].is_ascii_digit());
    let safe = if cleaned.is_empty() || reserved {
        format!("file_{cleaned}")
    } else {
        cleaned
    };
    safe.chars().take(200).collect()
}

pub struct FsSink {
    file: File,
    path: PathBuf,
}

/// Creates the destination for an incoming file. A relative name such as `Trip/day1/a.txt` creates
/// the folders under `dir`. Every segment is checked and sanitized, so nothing lands outside `dir`.
pub async fn open_sink_in(dir: &str, name: &str) -> io::Result<(Box<dyn FileSink>, String)> {
    let segments = safe_relative_segments(name).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Refusing an unsafe file name: {name}"),
        )
    })?;
    let parts: Vec<String> = segments
        .iter()
        .map(|segment| sanitize_name(segment))
        .collect();
    let mut folder = PathBuf::from(dir);
    for part in &parts[..parts.len() - 1] {
        folder.push(part);
    }
    // Only create folders when needed: creating a drive root such as D:\ fails on Windows.
    if parts.len() > 1 || !folder.exists() {
        fs::create_dir_all(&folder).await?;
    }
    let last = parts.last().expect("a safe name has at least one segment");
    // create_new closes the gap between choosing a free name and creating it.
    for attempt in 0..100 {
        let path = if attempt == 0 {
            unique_path(&folder, last)
        } else {
            unique_path(&folder, &format!("{attempt}-{last}"))
        };
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await
        {
            Ok(file) => {
                let location = path.to_string_lossy().into_owned();
                return Ok((Box::new(FsSink { file, path }), location));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("could not find a free file name"))
}

#[async_trait]
impl FileSink for FsSink {
    async fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.file.write_all(data).await
    }

    async fn finish(self: Box<Self>) -> io::Result<String> {
        let mut file = self.file;
        file.flush().await?;
        file.sync_all().await?;
        Ok(self.path.to_string_lossy().into_owned())
    }

    async fn abort(self: Box<Self>) {
        drop(self.file);
        let _ = fs::remove_file(&self.path).await;
    }

    /// Keeps what was written. The app records how much of it is safe to reuse.
    async fn suspend(self: Box<Self>, _chunks: u64) {
        let mut file = self.file;
        let _ = file.flush().await;
        let _ = file.sync_all().await;
    }
}

/// Reopens an incomplete file to continue after its first `keep` bytes. Anything after that point
/// (a half-written chunk) is cut off.
pub async fn open_partial_in(path: &str, keep: u64) -> io::Result<Box<dyn FileSink>> {
    let path = PathBuf::from(path);
    let mut file = OpenOptions::new().write(true).open(&path).await?;
    file.set_len(keep).await?;
    file.seek(io::SeekFrom::Start(keep)).await?;
    Ok(Box::new(FsSink { file, path }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_hostile_names() {
        assert_eq!(sanitize_name("a<b>c.txt"), "a_b_c.txt");
        assert_eq!(sanitize_name("con.txt"), "file_con.txt");
        assert_eq!(sanitize_name("LPT1"), "file_LPT1");
        assert_eq!(sanitize_name("name. . "), "name");
        assert_eq!(sanitize_name(".."), "file_");
        assert_eq!(sanitize_name(&"x".repeat(500)).len(), 200);
        assert_eq!(sanitize_name("evil/../x"), "x");
    }

    #[tokio::test]
    async fn sink_never_overwrites_and_aborts_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let (mut one, path_one) = open_sink_in(root, "a.txt").await.unwrap();
        one.write(b"1").await.unwrap();
        one.finish().await.unwrap();
        let (two, path_two) = open_sink_in(root, "a.txt").await.unwrap();
        assert_ne!(path_one, path_two);
        assert!(path_two.ends_with("a (2).txt"));
        two.abort().await;
        assert!(!Path::new(&path_two).exists());
        assert_eq!(std::fs::read(&path_one).unwrap(), b"1");
    }

    #[tokio::test]
    async fn sink_creates_folders_and_rejects_escapes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let (sink, path) = open_sink_in(root, "Trip/day1/a.txt").await.unwrap();
        sink.finish().await.unwrap();
        assert!(Path::new(&path).starts_with(dir.path()));
        for bad in ["../x", "/abs", "a/../../b", "C:\\x"] {
            assert!(open_sink_in(root, bad).await.is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn expands_folders_and_reads_ranges() {
        let dir = tempfile::tempdir().unwrap();
        let trip = dir.path().join("Trip");
        std::fs::create_dir_all(trip.join("day1")).unwrap();
        std::fs::write(trip.join("day1/a.txt"), b"0123456789").unwrap();
        std::fs::write(trip.join("b.txt"), b"xy").unwrap();
        std::fs::create_dir_all(dir.path().join("empty")).unwrap();

        let files = expand_paths(&[trip.to_string_lossy().into_owned()])
            .await
            .unwrap();
        let names: Vec<_> = files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Trip/b.txt", "Trip/day1/a.txt"]);
        assert!(
            expand_paths(&[dir.path().join("empty").to_string_lossy().into_owned()])
                .await
                .is_err()
        );

        let source = FsSource::open(&trip.join("day1/a.txt"), Some("Trip/day1/a.txt"))
            .await
            .unwrap();
        assert_eq!(source.read(3, 4).await.unwrap(), b"3456");
        assert_eq!(source.read(8, 100).await.unwrap(), b"89");
    }
}
