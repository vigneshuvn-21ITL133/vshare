//! File access, kept behind traits so the protocol never touches a file system directly.
//! The desktop uses `std::fs`; Android hands over file descriptors for content URIs.

use std::io;

use async_trait::async_trait;
use sha2::{Digest, Sha256};

/// A file the sender can read from.
#[async_trait]
pub trait FileSource: Send + Sync {
    fn name(&self) -> &str;
    fn size(&self) -> u64;
    fn mime(&self) -> &str;
    /// Returns exactly `length` bytes starting at `offset` (fewer only at the end of the file).
    async fn read(&self, offset: u64, length: usize) -> io::Result<Vec<u8>>;
}

/// A file the receiver writes to. `finish` makes the content final and returns a human-readable
/// location (a path or URI). `abort` discards partial content.
#[async_trait]
pub trait FileSink: Send + Sync {
    async fn write(&mut self, data: &[u8]) -> io::Result<()>;
    async fn finish(self: Box<Self>) -> io::Result<String>;
    async fn abort(self: Box<Self>);
    /// Called instead of `abort` when the connection is lost mid-file. `chunks` is how many whole
    /// chunks, counted from the start, were written. A sink that can continue later keeps the
    /// partial data and remembers `chunks`. The default discards it, as `abort` does.
    async fn suspend(self: Box<Self>, _chunks: u64) {
        self.abort().await;
    }
}

pub fn chunk_count_for(size: u64, chunk_size: u64) -> u64 {
    if chunk_size == 0 {
        return 0;
    }
    size.div_ceil(chunk_size)
}

/// Streams the whole source through SHA-256 without holding it in memory.
pub async fn hash_source(source: &dyn FileSource, chunk_size: usize) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut offset = 0u64;
    while offset < source.size() {
        let length = chunk_size.min((source.size() - offset) as usize);
        let bytes = source.read(offset, length).await?;
        if bytes.len() != length {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("short read while hashing {}", source.name()),
            ));
        }
        hasher.update(&bytes);
        offset += length as u64;
    }
    Ok(hex::encode(hasher.finalize()))
}

/// In-memory source and sink. Used by tests in this crate and in the crates that build on it.
pub mod memory {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use super::*;

    pub struct MemorySource {
        pub name: String,
        pub mime: String,
        pub bytes: Vec<u8>,
    }

    impl MemorySource {
        pub fn new(name: &str, bytes: Vec<u8>) -> Arc<Self> {
            Arc::new(Self {
                name: name.into(),
                mime: "application/octet-stream".into(),
                bytes,
            })
        }
    }

    #[async_trait]
    impl FileSource for MemorySource {
        fn name(&self) -> &str {
            &self.name
        }
        fn size(&self) -> u64 {
            self.bytes.len() as u64
        }
        fn mime(&self) -> &str {
            &self.mime
        }
        async fn read(&self, offset: u64, length: usize) -> io::Result<Vec<u8>> {
            let start = (offset as usize).min(self.bytes.len());
            let end = (start + length).min(self.bytes.len());
            Ok(self.bytes[start..end].to_vec())
        }
    }

    /// Bytes written so far and the number of whole chunks among them.
    pub type Partial = (Vec<u8>, u64);

    /// Collects finished files by name and records the names of aborted ones.
    #[derive(Default, Clone)]
    pub struct MemoryStore {
        pub files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
        pub aborted: Arc<Mutex<Vec<String>>>,
        /// Partial files kept by `suspend`: name -> (bytes written, whole chunks).
        pub partials: Arc<Mutex<HashMap<String, Partial>>>,
    }

    impl MemoryStore {
        pub fn sink(&self, name: &str) -> Box<dyn FileSink> {
            Box::new(MemorySink {
                name: name.into(),
                data: Vec::new(),
                store: self.clone(),
                chunks: 0,
            })
        }
        /// A sink that continues after bytes kept by an earlier `suspend`.
        pub fn sink_after(&self, name: &str, data: Vec<u8>) -> Box<dyn FileSink> {
            Box::new(MemorySink {
                name: name.into(),
                data,
                store: self.clone(),
                chunks: 0,
            })
        }
        pub fn file(&self, name: &str) -> Option<Vec<u8>> {
            self.files.lock().unwrap().get(name).cloned()
        }
    }

    struct MemorySink {
        name: String,
        data: Vec<u8>,
        store: MemoryStore,
        chunks: u64,
    }

    #[async_trait]
    impl FileSink for MemorySink {
        async fn write(&mut self, data: &[u8]) -> io::Result<()> {
            self.data.extend_from_slice(data);
            Ok(())
        }
        async fn finish(self: Box<Self>) -> io::Result<String> {
            self.store
                .files
                .lock()
                .unwrap()
                .insert(self.name.clone(), self.data);
            Ok(format!("mem://{}", self.name))
        }
        async fn abort(self: Box<Self>) {
            self.store.aborted.lock().unwrap().push(self.name);
        }
        async fn suspend(self: Box<Self>, chunks: u64) {
            let _ = self.chunks;
            self.store
                .partials
                .lock()
                .unwrap()
                .insert(self.name, (self.data, chunks));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::memory::MemorySource;
    use super::*;

    #[test]
    fn counts_chunks() {
        assert_eq!(chunk_count_for(0, 10), 0);
        assert_eq!(chunk_count_for(1, 10), 1);
        assert_eq!(chunk_count_for(10, 10), 1);
        assert_eq!(chunk_count_for(11, 10), 2);
    }

    #[tokio::test]
    async fn hash_does_not_depend_on_read_size() {
        let bytes: Vec<u8> = (0..10_000u32).map(|n| (n % 251) as u8).collect();
        let source = MemorySource::new("x", bytes.clone());
        let expected = hex::encode(Sha256::digest(&bytes));
        for size in [1usize, 7, 4096, 10_000, 65_536] {
            assert_eq!(
                hash_source(source.as_ref(), size).await.unwrap(),
                expected,
                "read size {size}"
            );
        }
    }
}
