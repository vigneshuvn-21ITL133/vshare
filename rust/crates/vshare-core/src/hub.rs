//! The transfer hub. Owns the TCP listener, the Bluetooth provider, the pairing token, active
//! transfers and incoming offers, and connects the protocol crate to the UI and the disk.

use std::io;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use vshare_protocol::{
    encode_pair_uri, random_hex, safe_relative_segments, DeviceInfo, FileMeta, FileSink,
    FileSource, Hello, Offer, OfferContext, PairInvite, ReceiveProgress, ReceiveResult,
    ReceiveState, Receiver, ReceiverDelegate, ReceiverHandle, SendProgress, SendResult, SendState,
    Sender, SenderHandle, SenderOptions, StateDetail, MAX_FILES_PER_OFFER, PAIR_TOKEN_TTL,
};

use crate::model::*;
use crate::network::{local_addresses, primary_address};
use crate::platform::{BluetoothProvider, BtStream, HubEvent, Platform};
use crate::store::{new_id, now_ms, Store};
use crate::target::parse_target;

const OFFER_TIMEOUT: Duration = Duration::from_secs(60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
/// Names kept in a transfer's view. A folder can hold thousands of files; snapshots must stay small.
const VIEW_NAME_LIMIT: usize = 50;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);

enum Control {
    None,
    Send(SenderHandle),
    Receive(ReceiverHandle),
}

struct Live {
    view: TransferView,
    /// Local destinations, filled in as files are created (receive side only).
    locations: Vec<String>,
    control: Control,
}

struct OfferWaiter {
    offer: PendingOffer,
    reply: Option<oneshot::Sender<bool>>,
}

struct PairToken {
    value: String,
    expires_at: u64,
}

struct Listener {
    cancel: CancellationToken,
    port: u16,
    task: JoinHandle<()>,
}

#[derive(Default)]
struct State {
    listener: Option<Listener>,
    token: Option<PairToken>,
    token_task: Option<JoinHandle<()>>,
    listen_error: Option<String>,
    live: Vec<Live>,
    offers: Vec<OfferWaiter>,
    qr_cache: Option<(String, String)>,
    last_emit: Option<std::time::Instant>,
    progress_timer_set: bool,
    bt_accepting: bool,
    bt_error: Option<String>,
}

struct Inner {
    store: Arc<Store>,
    platform: Arc<dyn Platform>,
    bluetooth: Option<Arc<dyn BluetoothProvider>>,
    on_change: Arc<dyn Fn(Snapshot) + Send + Sync>,
    state: Mutex<State>,
}

/// Cheap to clone; all clones share the same state.
#[derive(Clone)]
pub struct Hub {
    inner: Arc<Inner>,
}

impl Hub {
    pub fn new(
        store: Arc<Store>,
        platform: Arc<dyn Platform>,
        bluetooth: Option<Arc<dyn BluetoothProvider>>,
        on_change: Arc<dyn Fn(Snapshot) + Send + Sync>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                platform,
                bluetooth,
                on_change,
                state: Mutex::new(State::default()),
            }),
        }
    }

    pub fn store(&self) -> &Arc<Store> {
        &self.inner.store
    }

    pub fn is_listening(&self) -> bool {
        self.state().listener.is_some()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().expect("hub state lock")
    }

    fn device(&self) -> DeviceInfo {
        let settings = self.inner.store.settings();
        DeviceInfo {
            id: settings.device_id,
            name: settings.device_name,
            platform: self.inner.platform.device_platform(),
        }
    }

    // ---------- listening and pairing ----------

    pub async fn start_listening(&self) {
        if self.is_listening() {
            return;
        }
        let port = self.inner.store.settings().port;
        match TcpListener::bind(("0.0.0.0", port)).await {
            Ok(listener) => {
                let bound = listener.local_addr().map(|a| a.port()).unwrap_or(port);
                let cancel = CancellationToken::new();
                let task = tokio::spawn(accept_loop(self.clone(), listener, cancel.clone()));
                {
                    let mut state = self.state();
                    state.listener = Some(Listener {
                        cancel,
                        port: bound,
                        task,
                    });
                    state.listen_error = None;
                }
                self.issue_pair_token();
            }
            Err(error) => {
                let text = match error.kind() {
                    io::ErrorKind::AddrInUse => {
                        format!("Port {port} is already in use. Pick another port in Settings.")
                    }
                    _ => error.to_string(),
                };
                let mut state = self.state();
                state.listen_error = Some(text);
                state.listener = None;
            }
        }
        self.emit_now();
    }

    pub async fn stop_listening(&self) {
        let listener = self.state().listener.take();
        self.clear_pair_token();
        if let Some(listener) = listener {
            listener.cancel.cancel();
            let _ = listener.task.await;
        }
        self.emit_now();
    }

    /// Issues a new single-use pairing token. Any previous QR code stops working.
    pub fn refresh_pair_code(&self) {
        if !self.is_listening() {
            return;
        }
        self.issue_pair_token();
        self.emit_now();
    }

    fn issue_pair_token(&self) {
        self.clear_pair_token();
        let value = random_hex(16);
        let ttl = PAIR_TOKEN_TTL;
        let expires_at = now_ms() + ttl.as_millis() as u64;
        let hub = self.clone();
        let expected = value.clone();
        let task = tokio::spawn(async move {
            tokio::time::sleep(ttl).await;
            {
                let mut state = hub.state();
                if state.token.as_ref().is_some_and(|t| t.value == expected) {
                    state.token = None;
                }
            }
            hub.emit_now();
        });
        let mut state = self.state();
        state.token = Some(PairToken { value, expires_at });
        state.token_task = Some(task);
    }

    fn clear_pair_token(&self) {
        let mut state = self.state();
        if let Some(task) = state.token_task.take() {
            task.abort();
        }
        state.token = None;
    }

    /// The current pairing token, if any. Exposed so tests and the mobile UI can read it.
    #[doc(hidden)]
    pub fn current_pair_token(&self) -> Option<String> {
        let state = self.state();
        state
            .token
            .as_ref()
            .filter(|t| now_ms() < t.expires_at)
            .map(|t| t.value.clone())
    }

    fn authorize(&self, hello: &Hello) -> bool {
        let used = {
            let mut state = self.state();
            let valid = match (&hello.pair_token, &state.token) {
                (Some(given), Some(token)) => now_ms() < token.expires_at && given == &token.value,
                _ => false,
            };
            if valid {
                state.token = None; // single use: a scanned QR code cannot be reused
                if let Some(task) = state.token_task.take() {
                    task.abort();
                }
            }
            valid
        };
        if used {
            self.emit_now();
            return true;
        }
        self.inner.store.settings().allow_manual_connections
    }

    fn listen_info(&self, state: &mut State) -> ListenInfo {
        let host = primary_address();
        let settings = self.inner.store.settings();
        let port = state
            .listener
            .as_ref()
            .map(|l| l.port)
            .unwrap_or(settings.port);
        let active = state.token.as_ref().filter(|t| now_ms() < t.expires_at);
        let pair_uri = match (&state.listener, &host, active) {
            (Some(_), Some(host), Some(token)) => Some(encode_pair_uri(&PairInvite {
                host: host.clone(),
                port,
                token: token.value.clone(),
                name: settings.device_name.clone(),
            })),
            _ => None,
        };
        let qr_data_url = pair_uri.as_ref().and_then(|uri| {
            if state.qr_cache.as_ref().map(|(cached, _)| cached) != Some(uri) {
                state.qr_cache = qr_data_url(uri).map(|url| (uri.clone(), url));
            }
            state.qr_cache.as_ref().map(|(_, url)| url.clone())
        });
        ListenInfo {
            listening: state.listener.is_some(),
            host,
            port,
            pair_uri,
            pair_expires_at: active.map(|t| t.expires_at),
            qr_data_url,
            error: state.listen_error.clone(),
        }
    }

    // ---------- receiving ----------

    /// `bluetooth_peer` is set when the connection came over Bluetooth. The phone is already paired
    /// with this computer, so no QR code is needed. The six-digit check and per-transfer approval
    /// still apply.
    fn handle_incoming(&self, stream: BtOrTcp, bluetooth_peer: Option<String>) {
        let id = new_id();
        let via_bluetooth = bluetooth_peer.is_some();
        self.register(
            &id,
            Direction::Receive,
            bluetooth_peer.unwrap_or_else(|| "Connecting...".into()),
            &[],
        );

        let delegate = Arc::new(HubDelegate {
            hub: self.clone(),
            id: id.clone(),
            via_bluetooth,
        });
        let receiver = Receiver::new(self.device(), delegate);
        self.set_control(&id, Control::Receive(receiver.handle()));

        let hub = self.clone();
        tokio::spawn(async move {
            let result = match stream {
                BtOrTcp::Tcp(stream) => receiver.run(stream).await,
                BtOrTcp::Bt(stream) => receiver.run(stream).await,
            };
            match result {
                ReceiveResult::Done { .. } => hub.finish(&id, TransferState::Done, None),
                ReceiveResult::Declined { reason } => {
                    hub.record_failure(&id, HistoryStatus::Declined, Some(&reason));
                    hub.finish(&id, TransferState::Declined, Some(reason));
                }
                ReceiveResult::Cancelled => {
                    hub.record_failure(&id, HistoryStatus::Cancelled, None);
                    hub.finish(&id, TransferState::Cancelled, None);
                }
                ReceiveResult::Error { error } | ReceiveResult::Interrupted { error, .. } => {
                    hub.record_failure(&id, HistoryStatus::Error, Some(&error));
                    hub.finish(&id, TransferState::Error, Some(error));
                }
            }
        });
    }

    async fn ask_user(&self, id: &str, offer: &Offer, peer: &str, code: &str) -> bool {
        let names: Vec<String> = offer
            .files
            .iter()
            .take(VIEW_NAME_LIMIT)
            .map(|f| f.name.clone())
            .collect();
        let offer_id = new_id();
        let (tx, rx) = oneshot::channel();
        {
            let mut state = self.state();
            if let Some(live) = state.live.iter_mut().find(|l| l.view.id == id) {
                live.view.file_names = names.clone();
                live.view.file_count = offer.files.len();
                live.view.total_bytes = offer.total_bytes;
            }
            state.offers.push(OfferWaiter {
                offer: PendingOffer {
                    id: offer_id.clone(),
                    peer: peer.to_owned(),
                    file_names: names,
                    file_count: offer.files.len(),
                    total_bytes: offer.total_bytes,
                    verification_code: code.to_owned(),
                    expires_at: now_ms() + OFFER_TIMEOUT.as_millis() as u64,
                },
                reply: Some(tx),
            });
        }
        self.inner.platform.notify(HubEvent::Offer {
            peer: peer.to_owned(),
            file_count: offer.files.len(),
        });
        self.emit_now();

        let accepted = matches!(tokio::time::timeout(OFFER_TIMEOUT, rx).await, Ok(Ok(true)));
        self.state()
            .offers
            .retain(|waiter| waiter.offer.id != offer_id);
        self.emit_now();
        accepted
    }

    pub fn respond_offer(&self, offer_id: &str, accept: bool) {
        let reply = {
            let mut state = self.state();
            state
                .offers
                .iter_mut()
                .find(|w| w.offer.id == offer_id)
                .and_then(|w| w.reply.take())
        };
        if let Some(reply) = reply {
            let _ = reply.send(accept);
        }
    }

    // ---------- sending ----------

    pub async fn send_files(&self, target: &str, items: Vec<PickedFile>) -> Outcome {
        let parsed = match parse_target(target) {
            Ok(parsed) => parsed,
            Err(error) => return Outcome::Err(error),
        };
        let files = match self.prepare_files(&items).await {
            Ok(files) => files,
            Err(error) => return Outcome::Err(error),
        };
        let address = format!("{}:{}", parsed.host, parsed.port);
        let stream = match tokio::time::timeout(
            CONNECT_TIMEOUT,
            TcpStream::connect((parsed.host.as_str(), parsed.port)),
        )
        .await
        {
            Ok(Ok(stream)) => stream,
            Ok(Err(error)) => return Outcome::Err(format!("Could not reach {address}. {error}")),
            Err(_) => {
                return Outcome::Err(format!(
                    "Could not reach {address} within {} seconds.",
                    CONNECT_TIMEOUT.as_secs()
                ))
            }
        };
        let _ = stream.set_nodelay(true);
        self.start_outgoing(BtOrTcp::Tcp(stream), address, files, parsed.token);
        Outcome::Ok
    }

    async fn prepare_files(
        &self,
        items: &[PickedFile],
    ) -> Result<Vec<Arc<dyn FileSource>>, String> {
        if items.is_empty() {
            return Err("Choose at least one file to send.".into());
        }
        if items.len() > MAX_FILES_PER_OFFER {
            return Err(format!(
                "Send at most {MAX_FILES_PER_OFFER} files at a time."
            ));
        }
        if items
            .iter()
            .any(|item| safe_relative_segments(&item.name).is_none())
        {
            return Err("A file has a name that cannot be sent. Rename it and try again.".into());
        }
        let mut files = Vec::with_capacity(items.len());
        for item in items {
            files.push(
                self.inner
                    .platform
                    .open_source(item)
                    .await
                    .map_err(|e| format!("{}: {e}", item.name))?,
            );
        }
        Ok(files)
    }

    /// Runs one outgoing transfer over an open stream. Wi-Fi and Bluetooth both end up here.
    fn start_outgoing(
        &self,
        stream: BtOrTcp,
        peer: String,
        files: Vec<Arc<dyn FileSource>>,
        pair_token: Option<String>,
    ) {
        let id = new_id();
        let names: Vec<String> = files.iter().map(|f| f.name().to_owned()).collect();
        self.register(&id, Direction::Send, peer, &names);
        let total: u64 = files.iter().map(|f| f.size()).sum();
        let sizes: Vec<(String, u64)> = files
            .iter()
            .map(|f| (f.name().to_owned(), f.size()))
            .collect();
        self.with_live(&id, |live| live.view.total_bytes = total);

        let mut options = SenderOptions::new(self.device(), files);
        options.pair_token = pair_token;
        let hub = self.clone();
        let state_id = id.clone();
        options.on_state = Some(Arc::new(move |state: SendState, detail: StateDetail| {
            hub.with_live(&state_id, |live| {
                if let Some(code) = detail.verification_code {
                    live.view.verification_code = Some(code);
                }
                live.view.state = map_send_state(state);
            });
            hub.emit_now();
        }));
        let hub = self.clone();
        let progress_id = id.clone();
        options.on_progress = Some(Arc::new(move |progress: SendProgress| {
            hub.with_live(&progress_id, |live| {
                live.view.current_file = Some(progress.file_name);
                live.view.bytes_done = progress.bytes_sent;
            });
            hub.emit_progress();
        }));

        let sender = Sender::new(options);
        self.set_control(&id, Control::Send(sender.handle()));
        let hub = self.clone();
        tokio::spawn(async move {
            let result = match stream {
                BtOrTcp::Tcp(stream) => sender.run(stream).await,
                BtOrTcp::Bt(stream) => sender.run(stream).await,
            };
            match result {
                SendResult::Done => {
                    let peer = hub
                        .with_live(&id, |live| live.view.peer.clone())
                        .unwrap_or_default();
                    for (name, size) in sizes {
                        hub.inner.store.add_history(HistoryEntry {
                            id: new_id(),
                            direction: Direction::Send,
                            name,
                            size,
                            peer: peer.clone(),
                            status: HistoryStatus::Done,
                            when: now_ms(),
                            location: None,
                        });
                    }
                    hub.finish(&id, TransferState::Done, None);
                }
                SendResult::Declined { reason } => {
                    hub.record_failure(&id, HistoryStatus::Declined, Some(&reason));
                    hub.finish(&id, TransferState::Declined, Some(reason));
                }
                SendResult::Cancelled => {
                    hub.record_failure(&id, HistoryStatus::Cancelled, None);
                    hub.finish(&id, TransferState::Cancelled, None);
                }
                SendResult::Error { error } | SendResult::Interrupted { error, .. } => {
                    hub.record_failure(&id, HistoryStatus::Error, Some(&error));
                    hub.finish(&id, TransferState::Error, Some(error));
                }
            }
        });
    }

    pub fn transfer_action(&self, id: &str, action: TransferAction) {
        let mut state = self.state();
        let Some(live) = state.live.iter_mut().find(|l| l.view.id == id) else {
            return;
        };
        match action {
            TransferAction::Pause => {
                live.view.paused = true;
                match &live.control {
                    Control::Send(handle) => handle.pause(),
                    Control::Receive(handle) => handle.pause(),
                    Control::None => {}
                }
            }
            TransferAction::Resume => {
                live.view.paused = false;
                match &live.control {
                    Control::Send(handle) => handle.resume(),
                    Control::Receive(handle) => handle.resume(),
                    Control::None => {}
                }
            }
            TransferAction::Cancel => match &live.control {
                Control::Send(handle) => handle.cancel(),
                Control::Receive(handle) => handle.cancel(),
                Control::None => {}
            },
        }
        drop(state);
        self.emit_now();
    }

    // ---------- Bluetooth ----------

    /// Starts accepting phones over Bluetooth. The phone must already be paired in the OS.
    pub async fn start_bluetooth(&self) {
        let Some(provider) = self.inner.bluetooth.clone() else {
            return;
        };
        if self.state().bt_accepting {
            return;
        }
        let hub = self.clone();
        let on_connection: crate::platform::BtConnectionHandler =
            Arc::new(move |stream: BtStream, peer: BluetoothDeviceInfo| {
                let label = if !peer.name.is_empty() {
                    peer.name
                } else if !peer.address.is_empty() {
                    peer.address
                } else {
                    "Bluetooth phone".into()
                };
                hub.handle_incoming(BtOrTcp::Bt(stream), Some(label));
            });
        let hub = self.clone();
        let on_failure: crate::platform::BtFailureHandler = Arc::new(move |message: String| {
            {
                let mut state = hub.state();
                state.bt_accepting = false;
                state.bt_error = Some(message);
            }
            hub.emit_now();
        });
        let result = provider.listen(on_connection, on_failure).await;
        {
            let mut state = self.state();
            match result {
                Ok(()) => {
                    state.bt_accepting = true;
                    state.bt_error = None;
                }
                Err(error) => {
                    state.bt_accepting = false;
                    state.bt_error = Some(error);
                }
            }
        }
        self.emit_now();
    }

    pub async fn stop_bluetooth(&self) {
        let Some(provider) = self.inner.bluetooth.clone() else {
            return;
        };
        self.state().bt_accepting = false;
        let _ = provider.stop_listen().await; // the provider may already be gone; nothing listens either way
        self.emit_now();
    }

    pub async fn bluetooth_paired(&self) -> BluetoothPairedResult {
        let Some(provider) = &self.inner.bluetooth else {
            return BluetoothPairedResult::Err {
                error: "Bluetooth is not available on this device.".into(),
            };
        };
        match provider.paired().await {
            Ok(devices) => BluetoothPairedResult::Ok { devices },
            Err(error) => BluetoothPairedResult::Err { error },
        }
    }

    pub async fn send_bluetooth(&self, address: &str, items: Vec<PickedFile>) -> Outcome {
        let files = match self.prepare_files(&items).await {
            Ok(files) => files,
            Err(error) => return Outcome::Err(error),
        };
        let Some(provider) = self.inner.bluetooth.clone() else {
            return Outcome::err("Bluetooth is not available on this device.");
        };
        match provider.connect(address).await {
            Ok(stream) => {
                self.start_outgoing(BtOrTcp::Bt(stream), address.to_owned(), files, None);
                Outcome::Ok
            }
            Err(error) => Outcome::Err(format!(
                "Could not reach the device over Bluetooth. {error}"
            )),
        }
    }

    // ---------- snapshots ----------

    pub fn snapshot(&self) -> Snapshot {
        let settings = self.inner.store.settings();
        let history = self.inner.store.history();
        let mut state = self.state();
        let listen = self.listen_info(&mut state);
        Snapshot {
            settings,
            listen,
            local_addresses: local_addresses()
                .into_iter()
                .map(|entry| entry.address)
                .collect(),
            transfers: state.live.iter().map(|live| live.view.clone()).collect(),
            history,
            offers: state.offers.iter().map(|w| w.offer.clone()).collect(),
            bluetooth: BluetoothInfo {
                available: self.inner.bluetooth.is_some(),
                accepting: state.bt_accepting,
                error: state.bt_error.clone(),
            },
        }
    }

    pub fn emit_now(&self) {
        self.state().last_emit = Some(std::time::Instant::now());
        (self.inner.on_change)(self.snapshot());
    }

    /// Coalesces progress updates so the UI is not flooded during fast transfers.
    fn emit_progress(&self) {
        let wait = {
            let mut state = self.state();
            let since = state
                .last_emit
                .map(|t| t.elapsed())
                .unwrap_or(PROGRESS_INTERVAL);
            if since >= PROGRESS_INTERVAL {
                None
            } else if state.progress_timer_set {
                return;
            } else {
                state.progress_timer_set = true;
                Some(PROGRESS_INTERVAL - since)
            }
        };
        match wait {
            None => self.emit_now(),
            Some(wait) => {
                let hub = self.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(wait).await;
                    hub.state().progress_timer_set = false;
                    hub.emit_now();
                });
            }
        }
    }

    // ---------- bookkeeping ----------

    fn register(&self, id: &str, direction: Direction, peer: String, names: &[String]) {
        let view = TransferView {
            id: id.to_owned(),
            direction,
            peer,
            file_names: names.iter().take(VIEW_NAME_LIMIT).cloned().collect(),
            file_count: names.len(),
            total_bytes: 0,
            bytes_done: 0,
            current_file: None,
            state: if direction == Direction::Send {
                TransferState::Connecting
            } else {
                TransferState::Waiting
            },
            paused: false,
            verification_code: None,
            error: None,
            started_at: now_ms(),
        };
        self.state().live.push(Live {
            view,
            locations: Vec::new(),
            control: Control::None,
        });
        self.emit_now();
    }

    fn with_live<T>(&self, id: &str, change: impl FnOnce(&mut Live) -> T) -> Option<T> {
        let mut state = self.state();
        state.live.iter_mut().find(|l| l.view.id == id).map(change)
    }

    fn set_control(&self, id: &str, control: Control) {
        self.with_live(id, |live| live.control = control);
    }

    /// One history row for a transfer that did not complete, so failures are visible.
    fn record_failure(&self, id: &str, status: HistoryStatus, reason: Option<&str>) {
        let Some(row) = self.with_live(id, |live| {
            let shown = live
                .view
                .file_names
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            let more = if live.view.file_count > 3 {
                format!(" and {} more", live.view.file_count - 3)
            } else {
                String::new()
            };
            let names = if live.view.file_names.is_empty() {
                "(no files)".to_owned()
            } else {
                format!("{shown}{more}")
            };
            HistoryEntry {
                id: new_id(),
                direction: live.view.direction,
                name: match reason {
                    Some(reason) => format!("{names} ({reason})"),
                    None => names,
                },
                size: live.view.total_bytes,
                peer: live.view.peer.clone(),
                status,
                when: now_ms(),
                location: live.locations.first().cloned(),
            }
        }) else {
            return;
        };
        self.inner.store.add_history(row);
    }

    fn finish(&self, id: &str, terminal: TransferState, reason: Option<String>) {
        let removed = {
            let mut state = self.state();
            state
                .live
                .iter()
                .position(|l| l.view.id == id)
                .map(|index| state.live.remove(index))
        };
        let Some(mut live) = removed else { return };
        live.view.state = terminal;
        live.view.error = matches!(terminal, TransferState::Error | TransferState::Declined)
            .then_some(reason)
            .flatten();
        if terminal == TransferState::Done {
            self.inner.platform.notify(HubEvent::Done {
                send: live.view.direction == Direction::Send,
                peer: live.view.peer,
                file_count: live.view.file_count,
            });
        }
        self.emit_now();
    }

    /// Stops listening and Bluetooth, and writes the store. Call when the app quits.
    pub async fn shutdown(&self) {
        self.stop_listening().await;
        self.stop_bluetooth().await;
        self.inner.store.flush();
    }
}

enum BtOrTcp {
    Tcp(TcpStream),
    Bt(BtStream),
}

async fn accept_loop(hub: Hub, listener: TcpListener, cancel: CancellationToken) {
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    let _ = stream.set_nodelay(true);
                    hub.handle_incoming(BtOrTcp::Tcp(stream), None);
                }
                // A failed accept (for example too many open files) must not end the listener.
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    }
}

struct HubDelegate {
    hub: Hub,
    id: String,
    via_bluetooth: bool,
}

#[async_trait]
impl ReceiverDelegate for HubDelegate {
    fn authorize(&self, hello: &Hello) -> bool {
        self.via_bluetooth || self.hub.authorize(hello)
    }

    async fn on_offer(&self, offer: &Offer, context: &OfferContext) -> bool {
        self.hub
            .ask_user(
                &self.id,
                offer,
                &context.sender.name,
                &context.verification_code,
            )
            .await
    }

    async fn open_sink(
        &self,
        meta: &FileMeta,
        _transfer_id: &str,
    ) -> io::Result<Box<dyn FileSink>> {
        let dir = self.hub.inner.store.settings().download_dir;
        let opened = self.hub.inner.platform.open_sink(&dir, &meta.name).await?;
        self.hub
            .with_live(&self.id, |live| live.locations.push(opened.location));
        Ok(opened.sink)
    }

    fn on_state(&self, state: ReceiveState, detail: StateDetail) {
        self.hub.with_live(&self.id, |live| {
            if let Some(sender) = detail.sender {
                live.view.peer = sender.name;
            }
            if let Some(code) = detail.verification_code {
                live.view.verification_code = Some(code);
            }
            live.view.state = match state {
                ReceiveState::Waiting | ReceiveState::Offer => TransferState::Waiting,
                ReceiveState::Verifying => TransferState::Verifying,
                ReceiveState::Receiving => TransferState::Receiving,
                ReceiveState::Paused => TransferState::Paused,
                ReceiveState::Done => TransferState::Done,
                ReceiveState::Declined => TransferState::Declined,
                ReceiveState::Cancelled => TransferState::Cancelled,
                ReceiveState::Error | ReceiveState::Interrupted => TransferState::Error,
            };
        });
        self.hub.emit_now();
    }

    fn on_progress(&self, progress: ReceiveProgress) {
        self.hub.with_live(&self.id, |live| {
            live.view.current_file = Some(progress.file_name);
            live.view.bytes_done = progress.bytes_received;
            live.view.total_bytes = progress.total_bytes;
        });
        self.hub.emit_progress();
    }

    fn on_file_complete(&self, meta: &FileMeta, location: &str) {
        let peer = self
            .hub
            .with_live(&self.id, |live| live.view.peer.clone())
            .unwrap_or_default();
        self.hub.inner.store.add_history(HistoryEntry {
            id: new_id(),
            direction: Direction::Receive,
            name: meta.name.clone(),
            size: meta.size,
            peer,
            status: HistoryStatus::Done,
            when: now_ms(),
            location: Some(location.to_owned()),
        });
        self.hub.emit_now();
    }
}

fn map_send_state(state: SendState) -> TransferState {
    match state {
        SendState::Preparing => TransferState::Preparing,
        SendState::Connecting => TransferState::Connecting,
        SendState::Verifying => TransferState::Verifying,
        SendState::Waiting => TransferState::Waiting,
        SendState::Sending => TransferState::Sending,
        SendState::Paused => TransferState::Paused,
        SendState::Done => TransferState::Done,
        SendState::Declined => TransferState::Declined,
        SendState::Cancelled => TransferState::Cancelled,
        SendState::Error | SendState::Interrupted => TransferState::Error,
    }
}

/// A QR code as an SVG data URL. SVG stays sharp at any size and needs no image decoder.
fn qr_data_url(text: &str) -> Option<String> {
    use qrcode::render::svg;
    let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::M).ok()?;
    let svg = code
        .render::<svg::Color>()
        .min_dimensions(240, 240)
        .quiet_zone(true)
        .dark_color(svg::Color("#111111"))
        .light_color(svg::Color("#ffffff"))
        .build();
    Some(format!(
        "data:image/svg+xml;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(svg)
    ))
}
