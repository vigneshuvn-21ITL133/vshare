//! Runs the real protocol over the byte pump, with a Unix socket pair standing in for the
//! Bluetooth socket. This covers everything except the Windows calls themselves.

#![cfg(unix)]

use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use tokio::runtime::Handle;
use vshare_bluetooth::pump::bridge;
use vshare_core::BtStream;
use vshare_protocol::files::memory::{MemorySource, MemoryStore};
use vshare_protocol::*;

fn wrap(socket: UnixStream, ended: Arc<AtomicBool>) -> BtStream {
    let mut reader = socket.try_clone().unwrap();
    let mut writer = socket.try_clone().unwrap();
    bridge(
        Handle::current(),
        move |buffer| reader.read(buffer),
        move |data| writer.write_all(data),
        move || {
            let _ = socket.shutdown(Shutdown::Both);
        },
        move || ended.store(true, Ordering::SeqCst),
    )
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

fn device(id: &str) -> DeviceInfo {
    DeviceInfo {
        id: id.into(),
        name: id.into(),
        platform: DevicePlatform::Android,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_transfer_runs_over_the_pump_and_both_ends_clean_up() {
    let (a, b) = UnixStream::pair().unwrap();
    let (a_ended, b_ended) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let sender_stream = wrap(a, a_ended.clone());
    let receiver_stream = wrap(b, b_ended.clone());

    let data: Vec<u8> = (0..12 * 1024 * 1024 + 321)
        .map(|i| (i * 7 % 253) as u8)
        .collect();
    let store = MemoryStore::default();
    let sources: Vec<Arc<dyn FileSource>> = vec![
        MemorySource::new("big.bin", data.clone()),
        MemorySource::new("note.txt", b"hi".to_vec()),
    ];

    let receiver = Receiver::new(device("receiver-phone"), Arc::new(AcceptAll(store.clone())));
    let sender = Sender::new(SenderOptions::new(device("sender-pc-001"), sources));
    let (send, recv) = tokio::join!(sender.run(sender_stream), receiver.run(receiver_stream));

    assert_eq!(send, SendResult::Done);
    assert!(matches!(recv, ReceiveResult::Done { .. }), "{recv:?}");
    assert_eq!(store.file("big.bin").unwrap(), data);
    assert_eq!(store.file("note.txt").unwrap(), b"hi");

    for _ in 0..100 {
        if a_ended.load(Ordering::SeqCst) && b_ended.load(Ordering::SeqCst) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the socket threads did not stop after the transfer");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_peer_that_vanishes_ends_the_stream_instead_of_hanging() {
    let (a, b) = UnixStream::pair().unwrap();
    let ended = Arc::new(AtomicBool::new(false));
    let mut stream = wrap(a, ended.clone());
    drop(b); // the other phone walks out of range
    let mut buffer = [0u8; 16];
    let n = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::io::AsyncReadExt::read(&mut stream, &mut buffer),
    )
    .await
    .expect("read must not hang")
    .unwrap();
    assert_eq!(n, 0);
    drop(stream);
    for _ in 0..100 {
        if ended.load(Ordering::SeqCst) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("cleanup did not run");
}
