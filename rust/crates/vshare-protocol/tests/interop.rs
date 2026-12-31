//! Proves the Rust protocol and the TypeScript protocol speak the same wire format, in both
//! directions, by running the real TypeScript implementation (`packages/protocol/dist`) as the
//! other peer. Skipped with a message when node or the TypeScript build is not available.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use vshare_protocol::files::memory::{MemorySource, MemoryStore};
use vshare_protocol::*;

fn ts_dist() -> Option<PathBuf> {
    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../packages/protocol/dist");
    dist.join("index.js")
        .exists()
        .then(|| dist.canonicalize().unwrap())
}

fn node_available() -> bool {
    std::process::Command::new("node")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn peer_script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/peer.mjs")
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| {
            (i as u8)
                .wrapping_mul(131)
                .wrapping_add(seed ^ (i >> 9) as u8)
        })
        .collect()
}

fn device(id: &str) -> DeviceInfo {
    DeviceInfo {
        id: id.into(),
        name: "Rust".into(),
        platform: DevicePlatform::Windows,
    }
}

struct AcceptAll(MemoryStore);

#[async_trait]
impl ReceiverDelegate for AcceptAll {
    fn authorize(&self, _hello: &Hello) -> bool {
        true
    }
    async fn on_offer(&self, _offer: &Offer, _context: &OfferContext) -> bool {
        true
    }
    async fn open_sink(&self, meta: &FileMeta, _id: &str) -> std::io::Result<Box<dyn FileSink>> {
        Ok(self.0.sink(&meta.name))
    }
}

fn test_files() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("small.txt", b"interop works".to_vec()),
        ("empty.bin", vec![]),
        ("multi.bin", pattern(2 * 1024 * 1024 + 4321, 11)),
    ]
}

fn peer(dist: &Path) -> Command {
    let mut command = Command::new("node");
    command
        .arg(peer_script())
        .env("VSHARE_TS_DIST", dist)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    command
}

#[tokio::test]
async fn rust_sends_to_the_typescript_receiver() {
    let Some(dist) = ts_dist().filter(|_| node_available()) else {
        eprintln!("skipped: node or packages/protocol/dist is missing (run `pnpm build:protocol`)");
        return;
    };
    let out = tempfile::tempdir().unwrap();
    let mut child = peer(&dist).arg("receive").arg(out.path()).spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let port: u16 = lines
        .next_line()
        .await
        .unwrap()
        .unwrap()
        .strip_prefix("PORT ")
        .unwrap()
        .parse()
        .unwrap();

    let files = test_files();
    let sources: Vec<Arc<dyn FileSource>> = files
        .iter()
        .map(|(n, d)| MemorySource::new(n, d.clone()) as Arc<dyn FileSource>)
        .collect();
    let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let result = Sender::new(SenderOptions::new(device("rust-sender-01"), sources))
        .run(stream)
        .await;
    assert_eq!(result, SendResult::Done);

    let report = tokio::time::timeout(Duration::from_secs(20), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(report.contains("\"state\":\"done\""), "{report}");
    for (name, data) in files {
        assert_eq!(
            std::fs::read(out.path().join(name)).unwrap(),
            data,
            "{name}"
        );
    }
    let _ = child.wait().await;
}

#[tokio::test]
async fn typescript_sends_to_the_rust_receiver() {
    let Some(dist) = ts_dist().filter(|_| node_available()) else {
        eprintln!("skipped: node or packages/protocol/dist is missing (run `pnpm build:protocol`)");
        return;
    };
    let input = tempfile::tempdir().unwrap();
    let files = test_files();
    for (name, data) in &files {
        std::fs::write(input.path().join(name), data).unwrap();
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut child = peer(&dist)
        .arg("send")
        .arg(port.to_string())
        .arg(input.path())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();

    let store = MemoryStore::default();
    let (stream, _) = listener.accept().await.unwrap();
    let result = Receiver::new(device("rust-receiver1"), Arc::new(AcceptAll(store.clone())))
        .run(stream)
        .await;
    assert!(
        matches!(result, ReceiveResult::Done { ref files } if files.len() == 3),
        "{result:?}"
    );

    let report = tokio::time::timeout(Duration::from_secs(20), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(report.contains("\"state\":\"done\""), "{report}");
    for (name, data) in files {
        assert_eq!(store.file(name).unwrap(), data, "{name}");
    }
    let _ = child.wait().await;
}
