use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use vshare_core::*;
use vshare_protocol::DevicePlatform;

struct Node {
    hub: Hub,
    dir: TempDir,
}

fn node(name: &str) -> Node {
    let dir = tempfile::tempdir().unwrap();
    let downloads = dir.path().join("downloads");
    let mut defaults = Settings::defaults(name, downloads.to_str().unwrap());
    defaults.port = 0;
    defaults.allow_manual_connections = true;
    let store = Store::open(dir.path().join("store.json"), defaults);
    let latest = Arc::new(Mutex::new(None::<Snapshot>));
    let hub = Hub::new(
        store,
        Arc::new(DesktopPlatform {
            platform: DevicePlatform::Windows,
        }),
        None,
        Arc::new(move |snapshot| *latest.lock().unwrap() = Some(snapshot)),
    );
    Node { hub, dir }
}

async fn until<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    for _ in 0..600 {
        if let Some(value) = probe() {
            return value;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out waiting for {what}");
}

fn pattern(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| (i % 251) as u8 ^ (i >> 10) as u8)
        .collect()
}

fn write_file(dir: &Path, name: &str, data: &[u8]) -> PickedFile {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, data).unwrap();
    PickedFile {
        path: path.to_string_lossy().into_owned(),
        name: name.to_owned(),
        size: data.len() as u64,
    }
}

/// A TCP relay for one connection. Counts bytes going to the receiver and, if `cut_after` is set,
/// drops both sockets once that many bytes went through.
async fn relay(to: u16, cut_after: Option<u64>) -> (u16, Arc<AtomicU64>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let counted = Arc::new(AtomicU64::new(0));
    let counter = counted.clone();
    tokio::spawn(async move {
        let (mut client, _) = listener.accept().await.unwrap();
        let mut server = TcpStream::connect(("127.0.0.1", to)).await.unwrap();
        let (mut client_read, mut client_write) = client.split();
        let (mut server_read, mut server_write) = server.split();
        let forward = async {
            let mut buffer = vec![0u8; 16 * 1024];
            while let Ok(n) = client_read.read(&mut buffer).await {
                if n == 0 {
                    break;
                }
                let total = counter.fetch_add(n as u64, Ordering::SeqCst) + n as u64;
                if cut_after.is_some_and(|limit| total > limit) {
                    break;
                }
                if server_write.write_all(&buffer[..n]).await.is_err() {
                    break;
                }
            }
        };
        let backward = async {
            let mut buffer = vec![0u8; 16 * 1024];
            while let Ok(n) = server_read.read(&mut buffer).await {
                if n == 0 || client_write.write_all(&buffer[..n]).await.is_err() {
                    break;
                }
            }
        };
        tokio::select! { _ = forward => {}, _ = backward => {} }
    });
    (port, counted)
}

async fn accept_next_offer(receiver: &Node) {
    let offer = until("an offer", || {
        receiver.hub.snapshot().offers.first().cloned()
    })
    .await;
    receiver.hub.respond_offer(&offer.id, true);
}

fn partial_records(node: &Node) -> usize {
    std::fs::read_dir(node.dir.path().join("partials"))
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                .count()
        })
        .unwrap_or(0)
}

async fn interrupt_a_big_send(
    receiver: &Node,
    sender: &Node,
    data: &[u8],
    cut_after: u64,
) -> PickedFile {
    receiver.hub.start_listening().await;
    let port = receiver.hub.snapshot().listen.port;
    let item = write_file(&sender.dir.path().join("src"), "big.bin", data);
    let (relay_port, _) = relay(port, Some(cut_after)).await;
    let outcome = sender
        .hub
        .send_files(&format!("127.0.0.1:{relay_port}"), vec![item.clone()])
        .await;
    assert_eq!(outcome, Outcome::Ok);
    accept_next_offer(receiver).await;
    until("the send to be offered for resume", || {
        (!sender.hub.snapshot().resumable.is_empty()
            && sender.hub.snapshot().transfers.is_empty()
            && receiver.hub.snapshot().transfers.is_empty()
            && partial_records(receiver) == 1)
            .then_some(())
    })
    .await;
    item
}

#[tokio::test]
async fn an_interrupted_transfer_continues_and_sends_only_the_rest() {
    let receiver = node("Receiver PC");
    let sender = node("Sender PC");
    let data = pattern(10 * 1024 * 1024 + 321);
    interrupt_a_big_send(&receiver, &sender, &data, 6 * 1024 * 1024).await;

    let kept = std::fs::metadata(receiver.dir.path().join("downloads/big.bin"))
        .unwrap()
        .len();
    assert!(kept > 0 && kept < data.len() as u64, "kept {kept} bytes");

    let resumable = sender.hub.snapshot().resumable;
    assert_eq!(resumable.len(), 1);
    assert_eq!(resumable[0].file_names, vec!["big.bin".to_string()]);

    let port = receiver.hub.snapshot().listen.port;
    let (relay_port, sent) = relay(port, None).await;
    let outcome = sender
        .hub
        .resume_send(&resumable[0].id, Some(format!("127.0.0.1:{relay_port}")))
        .await;
    assert_eq!(outcome, Outcome::Ok);
    accept_next_offer(&receiver).await;
    until("the resumed transfer to finish", || {
        (receiver.hub.snapshot().transfers.is_empty()
            && receiver
                .hub
                .snapshot()
                .history
                .iter()
                .any(|h| h.status == HistoryStatus::Done))
        .then_some(())
    })
    .await;

    let saved = std::fs::read(receiver.dir.path().join("downloads/big.bin")).unwrap();
    assert!(saved == data, "the resumed file must match byte for byte");
    let second = sent.load(Ordering::SeqCst);
    assert!(
        second < data.len() as u64 * 7 / 10,
        "the second attempt sent {second} of {} bytes",
        data.len()
    );
    assert!(sender.hub.snapshot().resumable.is_empty());
    // Only the finished-file marker is left; it is swept with the other old records.
    assert_eq!(
        std::fs::read_dir(receiver.dir.path().join("downloads"))
            .unwrap()
            .count(),
        1
    );
}

#[tokio::test]
async fn a_partial_file_that_was_changed_on_disk_is_rejected_and_removed() {
    let receiver = node("Receiver PC");
    let sender = node("Sender PC");
    let data = pattern(8 * 1024 * 1024 + 7);
    interrupt_a_big_send(&receiver, &sender, &data, 3 * 1024 * 1024).await;

    let partial = receiver.dir.path().join("downloads/big.bin");
    let mut bytes = std::fs::read(&partial).unwrap();
    bytes[10] ^= 0xff;
    std::fs::write(&partial, bytes).unwrap();

    let id = sender.hub.snapshot().resumable[0].id.clone();
    let port = receiver.hub.snapshot().listen.port;
    let (relay_port, _) = relay(port, None).await;
    let outcome = sender
        .hub
        .resume_send(&id, Some(format!("127.0.0.1:{relay_port}")))
        .await;
    assert_eq!(outcome, Outcome::Ok);
    accept_next_offer(&receiver).await;
    until("the receiver to reject the file", || {
        (receiver.hub.snapshot().transfers.is_empty()
            && receiver
                .hub
                .snapshot()
                .history
                .iter()
                .any(|h| h.status == HistoryStatus::Error))
        .then_some(())
    })
    .await;
    assert!(
        !partial.exists(),
        "a file that failed its checksum must not be kept"
    );
}

#[tokio::test]
async fn resume_is_refused_for_a_different_sender_and_restarts_cleanly() {
    let receiver = node("Receiver PC");
    let sender = node("Sender PC");
    let data = pattern(6 * 1024 * 1024 + 11);
    interrupt_a_big_send(&receiver, &sender, &data, 3 * 1024 * 1024).await;

    // Another device sends the same bytes under the same transfer id: nothing may be reused.
    let records = std::fs::read_dir(receiver.dir.path().join("partials"))
        .unwrap()
        .flatten()
        .find(|e| e.path().extension().is_some_and(|x| x == "json"))
        .unwrap()
        .path();
    let text = std::fs::read_to_string(&records).unwrap();
    let forged = text.replace("\"senderId\":\"", "\"senderId\":\"someone-else-");
    assert_ne!(text, forged);
    std::fs::write(&records, forged).unwrap();

    let id = sender.hub.snapshot().resumable[0].id.clone();
    let port = receiver.hub.snapshot().listen.port;
    let (relay_port, sent) = relay(port, None).await;
    assert_eq!(
        sender
            .hub
            .resume_send(&id, Some(format!("127.0.0.1:{relay_port}")))
            .await,
        Outcome::Ok
    );
    accept_next_offer(&receiver).await;
    until("a full restart to finish", || {
        (receiver.hub.snapshot().transfers.is_empty()
            && receiver
                .hub
                .snapshot()
                .history
                .iter()
                .any(|h| h.status == HistoryStatus::Done))
        .then_some(())
    })
    .await;
    assert!(sent.load(Ordering::SeqCst) >= data.len() as u64);
}
