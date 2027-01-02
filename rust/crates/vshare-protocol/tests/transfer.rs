use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt};
use vshare_protocol::files::memory::{MemorySource, MemoryStore};
use vshare_protocol::*;

fn device(id: &str, name: &str) -> DeviceInfo {
    DeviceInfo {
        id: id.into(),
        name: name.into(),
        platform: DevicePlatform::Windows,
    }
}

struct Delegate {
    store: MemoryStore,
    accept: bool,
    authorized: bool,
    states: Mutex<Vec<ReceiveState>>,
    codes: Mutex<Vec<String>>,
    delay: Duration,
}

impl Delegate {
    fn new(store: &MemoryStore) -> Self {
        Self {
            store: store.clone(),
            accept: true,
            authorized: true,
            states: Mutex::default(),
            codes: Mutex::default(),
            delay: Duration::ZERO,
        }
    }
}

#[async_trait]
impl ReceiverDelegate for Delegate {
    fn authorize(&self, _hello: &Hello) -> bool {
        self.authorized
    }
    async fn on_offer(&self, _offer: &Offer, context: &OfferContext) -> bool {
        self.codes
            .lock()
            .unwrap()
            .push(context.verification_code.clone());
        tokio::time::sleep(self.delay).await;
        self.accept
    }
    async fn open_sink(&self, meta: &FileMeta, _id: &str) -> io::Result<Box<dyn FileSink>> {
        Ok(self.store.sink(&meta.name))
    }
    fn on_state(&self, state: ReceiveState, detail: StateDetail) {
        if let Some(code) = detail.verification_code {
            self.codes.lock().unwrap().push(code);
        }
        self.states.lock().unwrap().push(state);
    }
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

struct Run {
    send: SendResult,
    recv: ReceiveResult,
    sender_codes: Vec<String>,
}

async fn transfer(files: Vec<(&str, Vec<u8>)>, delegate: Arc<Delegate>, chunk: usize) -> Run {
    let (a, b) = duplex(256 * 1024);
    let sources: Vec<Arc<dyn FileSource>> = files
        .into_iter()
        .map(|(n, d)| MemorySource::new(n, d) as Arc<dyn FileSource>)
        .collect();
    let codes = Arc::new(Mutex::new(Vec::new()));
    let mut options = SenderOptions::new(device("sender-device", "Phone"), sources);
    options.chunk_size = chunk;
    let sink_codes = codes.clone();
    options.on_state = Some(Arc::new(move |_, detail| {
        if let Some(code) = detail.verification_code {
            sink_codes.lock().unwrap().push(code);
        }
    }));
    let receiver = Receiver::new(device("receiver-device", "PC"), delegate);
    let (send, recv) = tokio::join!(Sender::new(options).run(a), receiver.run(b));
    let sender_codes = codes.lock().unwrap().clone();
    Run {
        send,
        recv,
        sender_codes,
    }
}

#[tokio::test]
async fn delivers_multiple_files_including_empty_and_multi_chunk() {
    let store = MemoryStore::default();
    let delegate = Arc::new(Delegate::new(&store));
    let big = pattern(3 * 1024 * 1024 + 77, 7);
    let run = transfer(
        vec![
            ("a.txt", b"hello".to_vec()),
            ("empty.bin", vec![]),
            ("dir/big.bin", big.clone()),
        ],
        delegate.clone(),
        1024 * 1024,
    )
    .await;
    assert_eq!(run.send, SendResult::Done);
    assert!(matches!(run.recv, ReceiveResult::Done { ref files } if files.len() == 3));
    assert_eq!(store.file("a.txt").unwrap(), b"hello");
    assert_eq!(store.file("empty.bin").unwrap(), Vec::<u8>::new());
    assert_eq!(store.file("dir/big.bin").unwrap(), big);
}

#[tokio::test]
async fn both_sides_show_the_same_verification_code() {
    let store = MemoryStore::default();
    let delegate = Arc::new(Delegate::new(&store));
    let run = transfer(vec![("a", vec![1, 2, 3])], delegate.clone(), 1024).await;
    assert_eq!(run.send, SendResult::Done);
    let recv_code = delegate.codes.lock().unwrap()[0].clone();
    assert_eq!(recv_code.len(), 6);
    assert_eq!(run.sender_codes[0], recv_code);
}

#[tokio::test]
async fn a_declined_offer_ends_both_sides_without_files() {
    let store = MemoryStore::default();
    let mut delegate = Delegate::new(&store);
    delegate.accept = false;
    let run = transfer(vec![("a", vec![1])], Arc::new(delegate), 1024).await;
    assert!(matches!(run.send, SendResult::Declined { .. }));
    assert!(matches!(run.recv, ReceiveResult::Declined { .. }));
    assert!(store.file("a").is_none());
}

#[tokio::test]
async fn an_unauthorized_sender_is_rejected() {
    let store = MemoryStore::default();
    let mut delegate = Delegate::new(&store);
    delegate.authorized = false;
    let run = transfer(vec![("a", vec![1])], Arc::new(delegate), 1024).await;
    match run.send {
        SendResult::Declined { reason } => assert!(reason.contains("not authorized")),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn slow_approval_does_not_hit_the_hello_timeout() {
    let store = MemoryStore::default();
    let mut delegate = Delegate::new(&store);
    delegate.delay = Duration::from_millis(300);
    let run = transfer(vec![("a", pattern(5000, 1))], Arc::new(delegate), 1024).await;
    assert_eq!(run.send, SendResult::Done);
}

#[tokio::test]
async fn sender_says_hello_before_reading_any_file() {
    struct Slow;
    #[async_trait]
    impl FileSource for Slow {
        fn name(&self) -> &str {
            "slow"
        }
        fn size(&self) -> u64 {
            4
        }
        fn mime(&self) -> &str {
            "application/octet-stream"
        }
        async fn read(&self, _o: u64, _l: usize) -> io::Result<Vec<u8>> {
            tokio::time::sleep(Duration::from_millis(200)).await;
            Ok(vec![1, 2, 3, 4])
        }
    }
    let (a, mut b) = duplex(64 * 1024);
    let options = SenderOptions::new(device("sender-device", "Phone"), vec![Arc::new(Slow)]);
    let task = tokio::spawn(Sender::new(options).run(a));
    let started = std::time::Instant::now();
    let mut length = [0u8; 4];
    b.read_exact(&mut length).await.unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(150),
        "hello must not wait for hashing"
    );
    task.abort();
}

#[tokio::test]
async fn cancelling_mid_transfer_discards_the_partial_file() {
    let store = MemoryStore::default();
    let delegate = Arc::new(Delegate::new(&store));
    let (a, b) = duplex(64 * 1024);
    let source: Arc<dyn FileSource> = MemorySource::new("big", pattern(8 * 1024 * 1024, 3));
    let sender = Sender::new(SenderOptions::new(
        device("sender-device", "Phone"),
        vec![source],
    ));
    let receiver = Receiver::new(device("receiver-device", "PC"), delegate);
    let handle = receiver.handle();
    let recv = tokio::spawn(receiver.run(b));
    let send = tokio::spawn(sender.run(a));
    tokio::time::sleep(Duration::from_millis(50)).await;
    handle.cancel();
    assert_eq!(recv.await.unwrap(), ReceiveResult::Cancelled);
    assert!(matches!(
        send.await.unwrap(),
        SendResult::Cancelled | SendResult::Error { .. }
    ));
    assert!(store.file("big").is_none());
}

#[tokio::test]
async fn pause_and_resume_keep_the_data_intact() {
    let store = MemoryStore::default();
    let delegate = Arc::new(Delegate::new(&store));
    let (a, b) = duplex(64 * 1024);
    let data = pattern(6 * 1024 * 1024, 9);
    let source: Arc<dyn FileSource> = MemorySource::new("p", data.clone());
    let sender = Sender::new(SenderOptions::new(
        device("sender-device", "Phone"),
        vec![source],
    ));
    let handle = sender.handle();
    let receiver = Receiver::new(device("receiver-device", "PC"), delegate);
    let recv = tokio::spawn(receiver.run(b));
    let send = tokio::spawn(sender.run(a));
    tokio::time::sleep(Duration::from_millis(30)).await;
    handle.pause();
    tokio::time::sleep(Duration::from_millis(150)).await;
    handle.resume();
    assert_eq!(send.await.unwrap(), SendResult::Done);
    assert!(matches!(recv.await.unwrap(), ReceiveResult::Done { .. }));
    assert_eq!(store.file("p").unwrap(), data);
}

#[tokio::test]
async fn a_tampered_chunk_fails_the_transfer_and_saves_nothing() {
    let store = MemoryStore::default();
    let delegate = Arc::new(Delegate::new(&store));
    let (sender_io, mitm_a) = duplex(256 * 1024);
    let (mitm_b, receiver_io) = duplex(256 * 1024);
    let source: Arc<dyn FileSource> = MemorySource::new("t", pattern(200_000, 5));
    let send = tokio::spawn(
        Sender::new(SenderOptions::new(
            device("sender-device", "Phone"),
            vec![source],
        ))
        .run(sender_io),
    );
    let recv =
        tokio::spawn(Receiver::new(device("receiver-device", "PC"), delegate).run(receiver_io));

    // sender -> receiver: flip one ciphertext byte in every chunk frame.
    // receiver -> sender: copied untouched.
    let (mut a_read, mut a_write) = tokio::io::split(mitm_a);
    let (mut b_read, mut b_write) = tokio::io::split(mitm_b);
    let backward = tokio::spawn(async move {
        let _ = tokio::io::copy(&mut b_read, &mut a_write).await;
    });
    let forward = tokio::spawn(async move {
        loop {
            let mut length = [0u8; 4];
            if a_read.read_exact(&mut length).await.is_err() {
                break;
            }
            let n = u32::from_be_bytes(length) as usize;
            let mut body = vec![0u8; n];
            if a_read.read_exact(&mut body).await.is_err() {
                break;
            }
            if body[0] == 0x02 {
                let last = body.len() - 1;
                body[last] ^= 1;
            }
            if b_write.write_all(&length).await.is_err() || b_write.write_all(&body).await.is_err()
            {
                break;
            }
        }
    });
    let recv = tokio::time::timeout(Duration::from_secs(10), recv)
        .await
        .expect("receiver must stop")
        .unwrap();
    forward.abort();
    backward.abort();
    assert!(matches!(recv, ReceiveResult::Error { .. }), "{recv:?}");
    assert!(store.file("t").is_none());
    send.abort();
}

#[tokio::test]
async fn frames_split_across_one_byte_reads_still_parse() {
    let (mut a, b) = duplex(1);
    let frame = framing::encode_json_frame(&ControlMessage::Ping).unwrap();
    let writer = tokio::spawn(async move {
        a.write_all(&frame).await.unwrap();
    });
    let mut b = b;
    let parsed = framing::read_frame(&mut b).await.unwrap().unwrap();
    assert_eq!(parsed.kind, framing::KIND_JSON);
    writer.await.unwrap();
}

#[tokio::test]
async fn any_window_size_delivers_the_same_bytes() {
    for window in [0usize, 1, 2, 32, 1000] {
        let store = MemoryStore::default();
        let delegate = Arc::new(Delegate::new(&store));
        let data = pattern(9 * 1024 * 1024 + 3, 11);
        let (a, b) = duplex(256 * 1024);
        let source: Arc<dyn FileSource> = MemorySource::new("w", data.clone());
        let mut options = SenderOptions::new(device("sender-device", "Phone"), vec![source]);
        options.chunk_size = 256 * 1024;
        options.window = window;
        let receiver = Receiver::new(device("receiver-device", "PC"), delegate);
        let (send, recv) = tokio::join!(Sender::new(options).run(a), receiver.run(b));
        assert_eq!(send, SendResult::Done, "window {window}");
        assert!(
            matches!(recv, ReceiveResult::Done { .. }),
            "window {window}"
        );
        assert_eq!(store.file("w").unwrap(), data, "window {window}");
    }
}

/// Throughput of the protocol alone (crypto + hashing + framing, no disk or network).
/// Run with: cargo test --release -p vshare-protocol --test transfer throughput -- --ignored --nocapture
#[tokio::test]
#[ignore]
async fn throughput() {
    let size = 256 * 1024 * 1024;
    let store = MemoryStore::default();
    let delegate = Arc::new(Delegate::new(&store));
    let started = std::time::Instant::now();
    let run = transfer(vec![("big", pattern(size, 9))], delegate, 1024 * 1024).await;
    let secs = started.elapsed().as_secs_f64();
    assert_eq!(run.send, SendResult::Done);
    println!(
        "protocol throughput: {:.0} MB/s ({:.1}s for {} MiB)",
        size as f64 / 1e6 / secs,
        secs,
        size >> 20
    );
}
