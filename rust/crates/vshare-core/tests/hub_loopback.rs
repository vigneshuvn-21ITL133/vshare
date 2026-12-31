use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tempfile::TempDir;
use vshare_core::*;
use vshare_protocol::DevicePlatform;

struct Node {
    hub: Hub,
    dir: TempDir,
    latest: Arc<Mutex<Option<Snapshot>>>,
}

fn node(name: &str, allow_manual: bool) -> Node {
    let dir = tempfile::tempdir().unwrap();
    let downloads = dir.path().join("downloads");
    let mut defaults = Settings::defaults(name, downloads.to_str().unwrap());
    defaults.port = 0;
    defaults.allow_manual_connections = allow_manual;
    let store = Store::open(dir.path().join("store.json"), defaults);
    let latest = Arc::new(Mutex::new(None));
    let sink = latest.clone();
    let hub = Hub::new(
        store,
        Arc::new(DesktopPlatform {
            platform: DevicePlatform::Windows,
        }),
        None,
        Arc::new(move |snapshot| *sink.lock().unwrap() = Some(snapshot)),
    );
    Node { hub, dir, latest }
}

async fn until<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    for _ in 0..400 {
        if let Some(value) = probe() {
            return value;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out waiting for {what}");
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

fn pattern(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| (i % 251) as u8 ^ (i >> 10) as u8)
        .collect()
}

async fn accept_first_offer(receiver: &Node, accept: bool) {
    let offer = until("an offer", || {
        receiver.hub.snapshot().offers.first().cloned()
    })
    .await;
    assert_eq!(offer.verification_code.len(), 6);
    receiver.hub.respond_offer(&offer.id, accept);
}

#[tokio::test]
async fn sends_files_and_folders_between_two_hubs() {
    let receiver = node("Receiver PC", true);
    let sender = node("Sender PC", true);
    receiver.hub.start_listening().await;
    let port = receiver.hub.snapshot().listen.port;
    assert_ne!(port, 0);

    let src = sender.dir.path().join("src");
    let big = pattern(3 * 1024 * 1024 + 99);
    let items = vec![
        write_file(&src, "hello.txt", b"hello"),
        write_file(&src, "Trip/day1/big.bin", &big),
        write_file(&src, "Trip/empty.bin", b""),
    ];
    let outcome = sender
        .hub
        .send_files(&format!("127.0.0.1:{port}"), items)
        .await;
    assert_eq!(outcome, Outcome::Ok);
    accept_first_offer(&receiver, true).await;

    until("both transfers to finish", || {
        let done = receiver.hub.snapshot().transfers.is_empty()
            && sender.hub.snapshot().transfers.is_empty();
        (done
            && receiver.hub.snapshot().history.len() == 3
            && sender.hub.snapshot().history.len() == 3)
            .then_some(())
    })
    .await;

    let downloads = receiver.dir.path().join("downloads");
    assert_eq!(
        std::fs::read(downloads.join("hello.txt")).unwrap(),
        b"hello"
    );
    assert_eq!(
        std::fs::read(downloads.join("Trip/day1/big.bin")).unwrap(),
        big
    );
    assert_eq!(
        std::fs::read(downloads.join("Trip/empty.bin")).unwrap(),
        b""
    );
    assert!(receiver
        .hub
        .snapshot()
        .history
        .iter()
        .all(|h| h.status == HistoryStatus::Done && h.location.is_some()));
    assert!(sender
        .hub
        .snapshot()
        .history
        .iter()
        .all(|h| h.direction == Direction::Send));
    assert!(receiver.latest.lock().unwrap().is_some());
}

#[tokio::test]
async fn a_declined_offer_is_recorded_on_both_sides() {
    let receiver = node("R", true);
    let sender = node("S", true);
    receiver.hub.start_listening().await;
    let port = receiver.hub.snapshot().listen.port;
    let file = write_file(&sender.dir.path().join("src"), "a.txt", b"abc");
    assert_eq!(
        sender
            .hub
            .send_files(&format!("127.0.0.1:{port}"), vec![file])
            .await,
        Outcome::Ok
    );
    accept_first_offer(&receiver, false).await;

    until("both sides to record the decline", || {
        let r = receiver.hub.snapshot();
        let s = sender.hub.snapshot();
        (r.transfers.is_empty()
            && s.transfers.is_empty()
            && !r.history.is_empty()
            && !s.history.is_empty())
        .then_some(())
    })
    .await;
    assert_eq!(
        receiver.hub.snapshot().history[0].status,
        HistoryStatus::Declined
    );
    assert_eq!(
        sender.hub.snapshot().history[0].status,
        HistoryStatus::Declined
    );
    assert!(!receiver.dir.path().join("downloads/a.txt").exists());
}

#[tokio::test]
async fn manual_connections_can_be_turned_off_and_the_qr_token_is_single_use() {
    let receiver = node("R", false);
    let sender = node("S", true);
    receiver.hub.start_listening().await;
    let port = receiver.hub.snapshot().listen.port;
    let src = sender.dir.path().join("src");
    let target = format!("127.0.0.1:{port}");

    // No token: refused.
    assert_eq!(
        sender
            .hub
            .send_files(&target, vec![write_file(&src, "a.txt", b"1")])
            .await,
        Outcome::Ok
    );
    until("the refusal", || {
        sender.hub.snapshot().history.first().cloned()
    })
    .await;
    let row = sender.hub.snapshot().history[0].clone();
    assert_eq!(row.status, HistoryStatus::Declined);
    assert!(row.name.contains("not authorized"), "{}", row.name);

    // With the QR token: accepted once.
    let token = receiver
        .hub
        .current_pair_token()
        .expect("a token is issued when listening starts");
    let link = vshare_protocol::encode_pair_uri(&vshare_protocol::PairInvite {
        host: "127.0.0.1".into(),
        port,
        token,
        name: "R".into(),
    });
    assert_eq!(
        sender
            .hub
            .send_files(&link, vec![write_file(&src, "b.txt", b"2")])
            .await,
        Outcome::Ok
    );
    accept_first_offer(&receiver, true).await;
    until("the file", || {
        receiver
            .dir
            .path()
            .join("downloads/b.txt")
            .exists()
            .then_some(())
    })
    .await;
    assert!(
        receiver.hub.current_pair_token().is_none(),
        "the token must be used up"
    );

    // The same link again: refused.
    assert_eq!(
        sender
            .hub
            .send_files(&link, vec![write_file(&src, "c.txt", b"3")])
            .await,
        Outcome::Ok
    );
    until("the second refusal", || {
        (sender
            .hub
            .snapshot()
            .history
            .iter()
            .filter(|h| h.status == HistoryStatus::Declined)
            .count()
            >= 2)
            .then_some(())
    })
    .await;
}

#[tokio::test]
async fn bad_targets_and_missing_files_fail_fast_with_a_message() {
    let sender = node("S", true);
    let missing = PickedFile {
        path: "/no/such/file".into(),
        name: "x".into(),
        size: 1,
    };
    assert!(matches!(
        sender.hub.send_files("???", vec![missing.clone()]).await,
        Outcome::Err(_)
    ));
    assert!(
        matches!(sender.hub.send_files("127.0.0.1:9", vec![]).await, Outcome::Err(e) if e.contains("at least one"))
    );
    assert!(matches!(
        sender.hub.send_files("127.0.0.1:9", vec![missing]).await,
        Outcome::Err(_)
    ));
    let unsafe_name = PickedFile {
        path: "/x".into(),
        name: "../x".into(),
        size: 1,
    };
    assert!(
        matches!(sender.hub.send_files("127.0.0.1:9", vec![unsafe_name]).await, Outcome::Err(e) if e.contains("cannot be sent"))
    );
    let file = write_file(&sender.dir.path().join("src"), "a", b"1");
    assert!(
        matches!(sender.hub.send_files("127.0.0.1:1", vec![file]).await, Outcome::Err(e) if e.contains("Could not reach"))
    );
}

#[tokio::test]
async fn cancelling_a_big_receive_leaves_no_partial_file() {
    let receiver = node("R", true);
    let sender = node("S", true);
    receiver.hub.start_listening().await;
    let port = receiver.hub.snapshot().listen.port;
    let file = write_file(
        &sender.dir.path().join("src"),
        "huge.bin",
        &pattern(40 * 1024 * 1024),
    );
    assert_eq!(
        sender
            .hub
            .send_files(&format!("127.0.0.1:{port}"), vec![file])
            .await,
        Outcome::Ok
    );
    accept_first_offer(&receiver, true).await;
    let id = until("the receive to start", || {
        receiver
            .hub
            .snapshot()
            .transfers
            .iter()
            .find(|t| t.bytes_done > 0)
            .map(|t| t.id.clone())
    })
    .await;
    receiver.hub.transfer_action(&id, TransferAction::Cancel);
    until("both sides to stop", || {
        (receiver.hub.snapshot().transfers.is_empty() && sender.hub.snapshot().transfers.is_empty())
            .then_some(())
    })
    .await;
    let downloads = receiver.dir.path().join("downloads");
    let leftovers = std::fs::read_dir(&downloads)
        .map(|d| d.count())
        .unwrap_or(0);
    assert_eq!(leftovers, 0, "partial file must be removed");
    assert_eq!(
        receiver.hub.snapshot().history[0].status,
        HistoryStatus::Cancelled
    );
}

#[tokio::test]
async fn snapshot_json_matches_the_ui_contract() {
    let n = node("PC", true);
    let json = serde_json::to_value(n.hub.snapshot()).unwrap();
    for key in [
        "settings",
        "listen",
        "localAddresses",
        "transfers",
        "history",
        "offers",
        "bluetooth",
    ] {
        assert!(json.get(key).is_some(), "missing {key}");
    }
    let settings = &json["settings"];
    for key in [
        "deviceId",
        "deviceName",
        "port",
        "downloadDir",
        "theme",
        "allowManualConnections",
    ] {
        assert!(settings.get(key).is_some(), "missing settings.{key}");
    }
    let listen = &json["listen"];
    for key in [
        "listening",
        "host",
        "port",
        "pairUri",
        "pairExpiresAt",
        "qrDataUrl",
        "error",
    ] {
        assert!(listen.get(key).is_some(), "missing listen.{key}");
    }
    assert_eq!(json["bluetooth"]["available"], false);
    assert_eq!(
        serde_json::to_value(Outcome::Ok).unwrap(),
        serde_json::json!({"ok": true})
    );
    assert_eq!(
        serde_json::to_value(Outcome::err("x")).unwrap(),
        serde_json::json!({"ok": false, "error": "x"})
    );
}
