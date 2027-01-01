use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use sha2::{Digest, Sha256};
use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt};
use vshare_protocol::files::memory::{MemorySource, MemoryStore};
use vshare_protocol::*;

const CHUNK: usize = 64 * 1024;

fn device(id: &str, name: &str) -> DeviceInfo {
    DeviceInfo {
        id: id.into(),
        name: name.into(),
        platform: DevicePlatform::Windows,
    }
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

/// A receiver that keeps partial files and, if `resumable`, offers them back on a resume.
struct Delegate {
    store: MemoryStore,
    resumable: bool,
    /// When set, hand back this many extra (wrong) bytes as the stored prefix, to test tampering.
    corrupt_prefix: bool,
    resume_calls: Mutex<u32>,
}

impl Delegate {
    fn new(store: &MemoryStore, resumable: bool) -> Arc<Self> {
        Arc::new(Self {
            store: store.clone(),
            resumable,
            corrupt_prefix: false,
            resume_calls: Mutex::new(0),
        })
    }
}

#[async_trait]
impl ReceiverDelegate for Delegate {
    fn authorize(&self, _hello: &Hello) -> bool {
        true
    }
    async fn on_offer(&self, _offer: &Offer, _context: &OfferContext) -> bool {
        true
    }
    async fn resume(&self, offer: &Offer, sender: &DeviceInfo) -> HashMap<String, ResumePlan> {
        *self.resume_calls.lock().unwrap() += 1;
        let mut plans = HashMap::new();
        if !self.resumable || sender.id != "sender-device" {
            return plans;
        }
        for file in &offer.files {
            if let Some(content) = self.store.file(&file.name) {
                if content.len() as u64 == file.size {
                    plans.insert(
                        file.id.clone(),
                        ResumePlan::Done {
                            location: format!("mem://{}", file.name),
                        },
                    );
                }
                continue;
            }
            let taken = self.store.partials.lock().unwrap().remove(&file.name);
            let Some((mut data, chunks)) = taken else {
                continue;
            };
            let keep = (chunks as usize * file.chunk_size as usize).min(data.len());
            data.truncate(keep);
            if self.corrupt_prefix {
                data[0] ^= 0xff;
            }
            let mut hasher = Sha256::new();
            hasher.update(&data);
            plans.insert(
                file.id.clone(),
                ResumePlan::Partial {
                    chunks,
                    sink: self.store.sink_after(&file.name, data),
                    prefix_hash: hasher,
                },
            );
        }
        plans
    }
    async fn open_sink(&self, meta: &FileMeta, _id: &str) -> io::Result<Box<dyn FileSink>> {
        Ok(self.store.sink(&meta.name))
    }
}

/// Runs one attempt through a relay that cuts the connection once `cut_after` bytes went from
/// sender to receiver. `None` lets the attempt finish.
async fn attempt(
    files: Vec<(&str, Vec<u8>)>,
    delegate: Arc<Delegate>,
    resume_id: Option<String>,
    cut_after: Option<usize>,
    sender_id: &str,
) -> (SendResult, ReceiveResult, u64) {
    let (sender_io, relay_a) = duplex(64 * 1024);
    let (relay_b, receiver_io) = duplex(64 * 1024);
    let sources: Vec<Arc<dyn FileSource>> = files
        .into_iter()
        .map(|(n, d)| MemorySource::new(n, d) as Arc<dyn FileSource>)
        .collect();
    let mut options = SenderOptions::new(device(sender_id, "Phone"), sources);
    options.chunk_size = CHUNK;
    options.resume_transfer_id = resume_id;
    let send = tokio::spawn(Sender::new(options).run(sender_io));
    let recv =
        tokio::spawn(Receiver::new(device("receiver-device", "PC"), delegate).run(receiver_io));

    let (mut a_read, mut a_write) = tokio::io::split(relay_a);
    let (mut b_read, mut b_write) = tokio::io::split(relay_b);
    let sent = Arc::new(Mutex::new(0u64));
    let counter = sent.clone();
    let backward = tokio::spawn(async move {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match b_read.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if a_write.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
            }
        }
    });
    let forward = tokio::spawn(async move {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match a_read.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let over = {
                        let mut total = counter.lock().unwrap();
                        *total += n as u64;
                        cut_after.is_some_and(|limit| *total as usize > limit)
                    };
                    if over || b_write.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
            }
        }
    });
    let backward_abort = backward.abort_handle();
    // When the forward half ends, drop the backward half too: a duplex closes only when both
    // halves of an end are gone.
    let forward = tokio::spawn(async move {
        let _ = forward.await;
        backward_abort.abort();
    });
    let recv = tokio::time::timeout(Duration::from_secs(20), recv)
        .await
        .expect("receiver must finish")
        .unwrap();
    let send = tokio::time::timeout(Duration::from_secs(20), send)
        .await
        .expect("sender must finish")
        .unwrap();
    forward.abort();
    backward.abort();
    let bytes = *sent.lock().unwrap();
    (send, recv, bytes)
}

#[tokio::test]
async fn an_interrupted_transfer_resumes_and_only_sends_the_rest() {
    let data = pattern(40 * CHUNK + 123, 1);
    let store = MemoryStore::default();

    let (send, recv, first_bytes) = attempt(
        vec![("big.bin", data.clone())],
        Delegate::new(&store, true),
        None,
        Some(15 * CHUNK),
        "sender-device",
    )
    .await;
    let transfer_id = match send {
        SendResult::Interrupted { transfer_id, .. } => transfer_id,
        other => panic!("sender should be interrupted, got {other:?}"),
    };
    assert!(
        matches!(recv, ReceiveResult::Interrupted { .. }),
        "{recv:?}"
    );
    assert!(store.file("big.bin").is_none());
    assert!(store.partials.lock().unwrap().contains_key("big.bin"));

    let (send, recv, second_bytes) = attempt(
        vec![("big.bin", data.clone())],
        Delegate::new(&store, true),
        Some(transfer_id),
        None,
        "sender-device",
    )
    .await;
    assert_eq!(send, SendResult::Done);
    assert!(matches!(recv, ReceiveResult::Done { .. }), "{recv:?}");
    assert_eq!(store.file("big.bin").unwrap(), data);
    assert!(first_bytes > 0);
    assert!(
        second_bytes < (data.len() as u64) * 3 / 4,
        "resume must skip stored chunks: sent {second_bytes} of {}",
        data.len()
    );
}

#[tokio::test]
async fn a_receiver_that_keeps_nothing_restarts_from_zero_and_still_finishes() {
    let data = pattern(20 * CHUNK, 2);
    let store = MemoryStore::default();
    let (send, _, _) = attempt(
        vec![("f.bin", data.clone())],
        Delegate::new(&store, true),
        None,
        Some(8 * CHUNK),
        "sender-device",
    )
    .await;
    let SendResult::Interrupted { transfer_id, .. } = send else {
        panic!("expected interrupted")
    };
    store.partials.lock().unwrap().clear();
    let (send, recv, bytes) = attempt(
        vec![("f.bin", data.clone())],
        Delegate::new(&store, true),
        Some(transfer_id),
        None,
        "sender-device",
    )
    .await;
    assert_eq!(send, SendResult::Done);
    assert!(matches!(recv, ReceiveResult::Done { .. }));
    assert_eq!(store.file("f.bin").unwrap(), data);
    assert!(bytes as usize >= data.len());
}

#[tokio::test]
async fn a_receiver_without_resume_support_gets_a_full_transfer() {
    let data = pattern(12 * CHUNK + 5, 3);
    let store = MemoryStore::default();
    let (send, _, _) = attempt(
        vec![("old.bin", data.clone())],
        Delegate::new(&store, false),
        None,
        Some(5 * CHUNK),
        "sender-device",
    )
    .await;
    let SendResult::Interrupted { transfer_id, .. } = send else {
        panic!("expected interrupted")
    };
    store.partials.lock().unwrap().clear();
    let (send, recv, _) = attempt(
        vec![("old.bin", data.clone())],
        Delegate::new(&store, false),
        Some(transfer_id),
        None,
        "sender-device",
    )
    .await;
    assert_eq!(send, SendResult::Done);
    assert!(matches!(recv, ReceiveResult::Done { .. }));
    assert_eq!(store.file("old.bin").unwrap(), data);
}

#[tokio::test]
async fn files_that_already_arrived_are_skipped_and_an_all_done_transfer_ends_at_once() {
    let one = pattern(3 * CHUNK, 4);
    let two = pattern(2 * CHUNK + 9, 5);
    let store = MemoryStore::default();
    let files = vec![("one.bin", one.clone()), ("two.bin", two.clone())];
    let (send, recv, _) = attempt(
        files.clone(),
        Delegate::new(&store, true),
        None,
        None,
        "sender-device",
    )
    .await;
    assert_eq!(send, SendResult::Done);
    assert!(matches!(recv, ReceiveResult::Done { .. }));

    // Same transfer offered again as a resume: everything is already stored.
    let (send, recv, bytes) = attempt(
        files,
        Delegate::new(&store, true),
        Some("earlier-transfer".into()),
        None,
        "sender-device",
    )
    .await;
    assert_eq!(send, SendResult::Done, "{send:?}");
    match recv {
        ReceiveResult::Done { files } => assert_eq!(files.len(), 2),
        other => panic!("{other:?}"),
    }
    assert!(
        (bytes as usize) < one.len(),
        "no file data should be sent again, sent {bytes}"
    );
}

#[tokio::test]
async fn a_stored_prefix_that_no_longer_matches_fails_the_hash_and_saves_nothing() {
    let data = pattern(20 * CHUNK, 6);
    let store = MemoryStore::default();
    let (send, _, _) = attempt(
        vec![("c.bin", data.clone())],
        Delegate::new(&store, true),
        None,
        Some(9 * CHUNK),
        "sender-device",
    )
    .await;
    let SendResult::Interrupted { transfer_id, .. } = send else {
        panic!("expected interrupted")
    };
    // The disk content changed after the interruption: the prefix hash no longer matches the file.
    {
        let mut partials = store.partials.lock().unwrap();
        let entry = partials.get_mut("c.bin").unwrap();
        entry.0[5] ^= 0xff;
    }
    let delegate = Delegate::new(&store, true);
    let (_, recv, _) = attempt(
        vec![("c.bin", data)],
        delegate,
        Some(transfer_id),
        None,
        "sender-device",
    )
    .await;
    assert!(matches!(recv, ReceiveResult::Error { .. }), "{recv:?}");
    assert!(store.file("c.bin").is_none());
}

#[tokio::test]
async fn a_different_sender_device_cannot_continue_someone_elses_partial_file() {
    let data = pattern(16 * CHUNK, 7);
    let store = MemoryStore::default();
    let (send, _, _) = attempt(
        vec![("s.bin", data.clone())],
        Delegate::new(&store, true),
        None,
        Some(6 * CHUNK),
        "sender-device",
    )
    .await;
    let SendResult::Interrupted { transfer_id, .. } = send else {
        panic!("expected interrupted")
    };
    let (send, recv, bytes) = attempt(
        vec![("s.bin", data.clone())],
        Delegate::new(&store, true),
        Some(transfer_id),
        None,
        "another-device",
    )
    .await;
    assert_eq!(send, SendResult::Done);
    assert!(matches!(recv, ReceiveResult::Done { .. }));
    assert_eq!(store.file("s.bin").unwrap(), data);
    assert!(bytes as usize >= data.len(), "must restart from zero");
}
