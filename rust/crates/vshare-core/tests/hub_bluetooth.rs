//! The hub's Bluetooth paths, with an in-memory link instead of a radio.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use vshare_core::platform::{BtConnectionHandler, BtFailureHandler};
use vshare_core::*;
use vshare_protocol::DevicePlatform;

/// Two providers wired back to back: `connect` on one calls the listener of the other.
struct Link {
    peer_listener: Mutex<Option<BtConnectionHandler>>,
    me: BluetoothDeviceInfo,
    peer: Mutex<Option<Arc<Link>>>,
    on_failure: Mutex<Option<BtFailureHandler>>,
}

impl Link {
    fn new(name: &str, address: &str) -> Arc<Self> {
        Arc::new(Self {
            peer_listener: Mutex::new(None),
            me: BluetoothDeviceInfo {
                name: name.into(),
                address: address.into(),
            },
            peer: Mutex::new(None),
            on_failure: Mutex::new(None),
        })
    }
}

#[async_trait]
impl BluetoothProvider for Link {
    async fn paired(&self) -> Result<Vec<BluetoothDeviceInfo>, String> {
        let peer = self.peer.lock().unwrap().clone().ok_or("no peer")?;
        Ok(vec![peer.me.clone()])
    }
    async fn listen(
        &self,
        on_connection: BtConnectionHandler,
        on_failure: BtFailureHandler,
    ) -> Result<(), String> {
        *self.peer_listener.lock().unwrap() = Some(on_connection);
        *self.on_failure.lock().unwrap() = Some(on_failure);
        Ok(())
    }
    async fn stop_listen(&self) -> Result<(), String> {
        *self.peer_listener.lock().unwrap() = None;
        Ok(())
    }
    async fn connect(&self, address: &str) -> Result<BtStream, String> {
        let peer = self.peer.lock().unwrap().clone().ok_or("no peer")?;
        if peer.me.address != address {
            return Err("That phone was not found.".into());
        }
        let listener = peer
            .peer_listener
            .lock()
            .unwrap()
            .clone()
            .ok_or("The phone is not offering V_share.")?;
        let (ours, theirs) = tokio::io::duplex(256 * 1024);
        listener(Box::pin(theirs), self.me.clone());
        Ok(Box::pin(ours))
    }
}

fn hub(name: &str, provider: Arc<Link>) -> (Hub, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut defaults = Settings::defaults(name, dir.path().join("dl").to_str().unwrap());
    defaults.allow_manual_connections = false; // Bluetooth must not need the QR token
    let store = Store::open(dir.path().join("s.json"), defaults);
    let hub = Hub::new(
        store,
        Arc::new(DesktopPlatform {
            platform: DevicePlatform::Android,
        }),
        Some(provider),
        Arc::new(|_| {}),
    );
    (hub, dir)
}

async fn until(what: &str, mut probe: impl FnMut() -> bool) {
    for _ in 0..400 {
        if probe() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test]
async fn a_paired_phone_can_send_without_a_qr_code_and_the_pc_must_approve() {
    let pc_link = Link::new("My PC", "AA:AA:AA:AA:AA:AA");
    let phone_link = Link::new("My Phone", "BB:BB:BB:BB:BB:BB");
    *pc_link.peer.lock().unwrap() = Some(phone_link.clone());
    *phone_link.peer.lock().unwrap() = Some(pc_link.clone());
    let (pc, pc_dir) = hub("PC", pc_link);
    let (phone, phone_dir) = hub("Phone", phone_link);

    pc.start_bluetooth().await;
    assert!(pc.snapshot().bluetooth.accepting);
    assert!(pc.snapshot().bluetooth.available);

    match phone.bluetooth_paired().await {
        BluetoothPairedResult::Ok { devices } => {
            assert_eq!(devices[0].address, "AA:AA:AA:AA:AA:AA")
        }
        other => panic!("{other:?}"),
    }

    let src = phone_dir.path().join("photo.bin");
    let data: Vec<u8> = (0..2_500_000u32).map(|i| (i % 249) as u8).collect();
    std::fs::write(&src, &data).unwrap();
    let file = PickedFile {
        path: src.to_string_lossy().into_owned(),
        name: "photo.bin".into(),
        size: data.len() as u64,
    };
    assert_eq!(
        phone.send_bluetooth("AA:AA:AA:AA:AA:AA", vec![file]).await,
        Outcome::Ok
    );

    until("an offer on the PC", || !pc.snapshot().offers.is_empty()).await;
    let offer = pc.snapshot().offers[0].clone();
    assert_eq!(offer.peer, "Phone"); // the name the phone announces in HELLO
    pc.respond_offer(&offer.id, true);

    until("the transfer to finish", || {
        pc.snapshot().transfers.is_empty()
            && phone.snapshot().transfers.is_empty()
            && !pc.snapshot().history.is_empty()
    })
    .await;
    assert_eq!(
        std::fs::read(pc_dir.path().join("dl/photo.bin")).unwrap(),
        data
    );
    assert_eq!(phone.snapshot().history[0].status, HistoryStatus::Done);
}

#[tokio::test]
async fn bluetooth_errors_reach_the_user_in_plain_words() {
    let pc_link = Link::new("My PC", "AA:AA:AA:AA:AA:AA");
    let phone_link = Link::new("My Phone", "BB:BB:BB:BB:BB:BB");
    *phone_link.peer.lock().unwrap() = Some(pc_link.clone());
    let (phone, dir) = hub("Phone", phone_link.clone());
    let src = dir.path().join("a.txt");
    std::fs::write(&src, b"x").unwrap();
    let file = PickedFile {
        path: src.to_string_lossy().into_owned(),
        name: "a.txt".into(),
        size: 1,
    };

    // Peer is not listening.
    let outcome = phone
        .send_bluetooth("AA:AA:AA:AA:AA:AA", vec![file.clone()])
        .await;
    assert!(
        matches!(&outcome, Outcome::Err(e) if e.contains("not offering V_share")),
        "{outcome:?}"
    );
    // Unknown address.
    let outcome = phone.send_bluetooth("CC:CC:CC:CC:CC:CC", vec![file]).await;
    assert!(
        matches!(&outcome, Outcome::Err(e) if e.contains("not found")),
        "{outcome:?}"
    );

    // A listener that breaks later is shown as an error and stops "accepting".
    phone.start_bluetooth().await;
    let failure = phone_link
        .on_failure
        .lock()
        .unwrap()
        .clone()
        .expect("listen registered a failure handler");
    failure("The Bluetooth adapter was turned off.".into());
    assert!(!phone.snapshot().bluetooth.accepting);
    assert_eq!(
        phone.snapshot().bluetooth.error.as_deref(),
        Some("The Bluetooth adapter was turned off.")
    );
}
