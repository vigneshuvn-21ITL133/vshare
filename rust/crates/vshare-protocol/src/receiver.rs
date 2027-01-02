//! Receives files from one connection.
//!
//! Frames are handled strictly in arrival order by a single task, so hashing and file writes
//! never interleave. The reader task feeds it through a small bounded queue, which also gives
//! the sender back-pressure while a slow disk catches up.

use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::constants::{HELLO_TIMEOUT, MAX_FRAME_BYTES, PROTOCOL_VERSION};
use crate::crypto::{derive_session, random_hex, Keypair, SessionKeys};
use crate::files::{chunk_count_for, FileSink};
use crate::framing::{read_frame, split_chunk_body, Frame, KIND_CHUNK, KIND_JSON};
use crate::messages::*;
use crate::paths::safe_relative_segments;
use crate::transport::{join_writer, outbox, writer_task, Outbox, Outgoing, StateDetail};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReceiveState {
    Waiting,
    Verifying,
    Offer,
    Receiving,
    Paused,
    Done,
    Declined,
    Cancelled,
    /// The connection dropped mid-transfer. Partial data was kept if the sink supports it.
    Interrupted,
    Error,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiveProgress {
    pub transfer_id: String,
    pub file_index: usize,
    pub file_count: usize,
    pub file_name: String,
    pub file_bytes: u64,
    pub file_size: u64,
    pub bytes_received: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedFile {
    pub meta: FileMeta,
    pub location: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceiveResult {
    Done {
        files: Vec<ReceivedFile>,
    },
    Declined {
        reason: String,
    },
    Cancelled,
    /// The connection dropped after the offer was accepted. Chunks that already arrived were written
    /// and the partial file was handed to [`FileSink::suspend`].
    Interrupted {
        transfer_id: String,
        error: String,
    },
    Error {
        error: String,
    },
}

/// A file of an interrupted transfer that the app kept, as handed back by
/// [`ReceiverDelegate::resume`].
pub enum ResumePlan {
    /// Finished earlier and saved at `location`. The sender skips it.
    Done { location: String },
    Partial {
        /// Whole chunks already stored, counted from the start.
        chunks: u64,
        /// Opened for appending after the stored chunks.
        sink: Box<dyn FileSink>,
        /// SHA-256 state after hashing exactly those stored chunks. Feeds the final check.
        prefix_hash: Sha256,
    },
}

/// What the user needs to see when deciding on an offer.
#[derive(Debug, Clone)]
pub struct OfferContext {
    pub sender: DeviceInfo,
    pub verification_code: String,
}

/// The receiver's connection to the rest of the app: policy decisions, disk, and UI updates.
#[async_trait]
pub trait ReceiverDelegate: Send + Sync {
    /// Called once per connection after HELLO. Typically checks a pairing token.
    fn authorize(&self, hello: &Hello) -> bool;
    /// Asks the user whether to accept. May take a long time.
    async fn on_offer(&self, offer: &Offer, context: &OfferContext) -> bool;
    /// Looks up what was kept of an interrupted transfer. Called only for an offer with
    /// `resume: true`, and only after the user accepted it. Return an entry only for data you can
    /// vouch for: the offer's file must match what was stored (name, size, hash, chunk size) and the
    /// sender must be the same device. Files left out start from zero. Anything returned that the
    /// protocol cannot use is aborted. The default keeps nothing, so every resume restarts from zero.
    async fn resume(&self, _offer: &Offer, _sender: &DeviceInfo) -> HashMap<String, ResumePlan> {
        HashMap::new()
    }
    /// Creates the destination for one file, after the offer was accepted.
    async fn open_sink(&self, meta: &FileMeta, transfer_id: &str) -> io::Result<Box<dyn FileSink>>;
    fn on_state(&self, _state: ReceiveState, _detail: StateDetail) {}
    fn on_progress(&self, _progress: ReceiveProgress) {}
    fn on_file_complete(&self, _meta: &FileMeta, _location: &str) {}
}

struct RecvShared {
    cancel: CancellationToken,
    finished: AtomicBool,
    paused: AtomicBool,
    transfer_id: Mutex<Option<String>>,
    delegate: Arc<dyn ReceiverDelegate>,
}

impl RecvShared {
    fn emit(&self, state: ReceiveState, detail: StateDetail) {
        self.delegate.on_state(state, detail);
    }

    fn current_transfer(&self) -> Option<String> {
        self.transfer_id.lock().expect("transfer id lock").clone()
    }
}

/// Controls for a running receive. Cheap to clone and safe to use from any thread.
#[derive(Clone)]
pub struct ReceiverHandle {
    outbox: Outbox,
    shared: Arc<RecvShared>,
}

impl ReceiverHandle {
    /// Asks the sender to pause, for example from a Pause button on this device.
    pub fn pause(&self) {
        let Some(id) = self.shared.current_transfer() else {
            return;
        };
        if self.shared.finished.load(Ordering::SeqCst)
            || self.shared.paused.swap(true, Ordering::SeqCst)
        {
            return;
        }
        self.outbox.control_nowait(&ControlMessage::Pause(Control {
            transfer_id: id,
            reason: None,
        }));
        self.shared
            .emit(ReceiveState::Paused, StateDetail::default());
    }

    pub fn resume(&self) {
        let Some(id) = self.shared.current_transfer() else {
            return;
        };
        if self.shared.finished.load(Ordering::SeqCst)
            || !self.shared.paused.swap(false, Ordering::SeqCst)
        {
            return;
        }
        self.outbox.control_nowait(&ControlMessage::Resume(Control {
            transfer_id: id,
            reason: None,
        }));
        self.shared
            .emit(ReceiveState::Receiving, StateDetail::default());
    }

    /// Cancels the transfer, discards the partial file and closes the connection.
    pub fn cancel(&self) {
        if self.shared.finished.load(Ordering::SeqCst) {
            return;
        }
        if let Some(id) = self.shared.current_transfer() {
            self.outbox.control_nowait(&ControlMessage::Cancel(Control {
                transfer_id: id,
                reason: Some("cancelled by receiver".into()),
            }));
        }
        self.shared.cancel.cancel();
    }
}

enum ReadEvent {
    Frame(Frame),
    Closed(Option<String>),
}

enum Stop {
    Cancelled,
    /// Our own check failed. The sender is told with CANCEL.
    Failed(String),
    /// The peer broke the protocol or sent something unreadable.
    Lost(String),
    /// The connection is gone.
    Disconnected(String),
}

enum Step {
    Continue,
    Finish(ReceiveResult),
}

struct ActiveFile {
    meta: FileMeta,
    sink: Box<dyn FileSink>,
    hasher: Sha256,
    expected_index: u64,
    bytes: u64,
}

struct ActiveTransfer {
    transfer_id: String,
    files: HashMap<String, FileMeta>,
    total_bytes: u64,
    received_bytes: u64,
    current: Option<ActiveFile>,
    completed: Vec<ReceivedFile>,
    /// Partial files carried over from an earlier attempt, by file id. Used when the file is opened.
    resumed: HashMap<String, ResumedFile>,
}

struct ResumedFile {
    chunks: u64,
    sink: Box<dyn FileSink>,
    hasher: Sha256,
}

pub struct Receiver {
    device: DeviceInfo,
    outbox: Outbox,
    out_rx: Option<mpsc::Receiver<Outgoing>>,
    shared: Arc<RecvShared>,
}

impl Receiver {
    pub fn new(device: DeviceInfo, delegate: Arc<dyn ReceiverDelegate>) -> Self {
        let (outbox, out_rx) = outbox();
        let shared = Arc::new(RecvShared {
            cancel: CancellationToken::new(),
            finished: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            transfer_id: Mutex::new(None),
            delegate,
        });
        Self {
            device,
            outbox,
            out_rx: Some(out_rx),
            shared,
        }
    }

    pub fn handle(&self) -> ReceiverHandle {
        ReceiverHandle {
            outbox: self.outbox.clone(),
            shared: self.shared.clone(),
        }
    }

    /// Runs until the transfer ends and returns how it went.
    pub async fn run<S>(mut self, stream: S) -> ReceiveResult
    where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        self.shared
            .emit(ReceiveState::Waiting, StateDetail::default());

        let (read_half, write_half) = tokio::io::split(stream);
        let out_rx = self
            .out_rx
            .take()
            .expect("run consumes the receiver, so it runs once");
        let writer = tokio::spawn(writer_task(write_half, out_rx));
        let (frames_tx, frames_rx) = mpsc::channel(4);
        let reader = tokio::spawn(read_loop(read_half, frames_tx));

        let mut machine = Machine {
            device: self.device.clone(),
            outbox: self.outbox.clone(),
            shared: self.shared.clone(),
            keypair: Keypair::generate(),
            local_nonce: random_hex(16),
            session: None,
            peer: None,
            transfer: None,
        };
        let result = machine.run_loop(frames_rx).await;

        self.shared.finished.store(true, Ordering::SeqCst);
        if let Some(transfer) = machine.transfer.as_mut() {
            match &result {
                ReceiveResult::Done { .. } => {}
                // Keep what arrived so a later resume can continue from it.
                ReceiveResult::Interrupted { .. } => {
                    if let Some(active) = transfer.current.take() {
                        active.sink.suspend(active.expected_index).await;
                    }
                    for (_, kept) in transfer.resumed.drain() {
                        kept.sink.suspend(kept.chunks).await;
                    }
                }
                // Anything else discards the partial file, so stale data is never trusted later.
                _ => {
                    if let Some(active) = transfer.current.take() {
                        active.sink.abort().await;
                    }
                    for (_, kept) in transfer.resumed.drain() {
                        kept.sink.abort().await;
                    }
                }
            }
        }
        match &result {
            ReceiveResult::Done { .. } => {
                self.shared.emit(ReceiveState::Done, StateDetail::default())
            }
            ReceiveResult::Declined { reason } => self
                .shared
                .emit(ReceiveState::Declined, StateDetail::reason(reason)),
            ReceiveResult::Cancelled => self
                .shared
                .emit(ReceiveState::Cancelled, StateDetail::default()),
            ReceiveResult::Interrupted { error, .. } => self
                .shared
                .emit(ReceiveState::Interrupted, StateDetail::error(error)),
            ReceiveResult::Error { error } => self
                .shared
                .emit(ReceiveState::Error, StateDetail::error(error)),
        }

        self.outbox.close().await;
        join_writer(writer).await;
        reader.abort();
        result
    }
}

async fn read_loop<R: AsyncRead + Unpin>(mut reader: R, frames: mpsc::Sender<ReadEvent>) {
    loop {
        let event = match read_frame(&mut reader).await {
            Ok(Some(frame)) => ReadEvent::Frame(frame),
            Ok(None) => ReadEvent::Closed(None),
            Err(error) => ReadEvent::Closed(Some(error.to_string())),
        };
        let last = matches!(event, ReadEvent::Closed(_));
        if frames.send(event).await.is_err() || last {
            return;
        }
    }
}

struct Machine {
    device: DeviceInfo,
    outbox: Outbox,
    shared: Arc<RecvShared>,
    keypair: Keypair,
    local_nonce: String,
    session: Option<SessionKeys>,
    peer: Option<DeviceInfo>,
    transfer: Option<ActiveTransfer>,
}

const CLOSED_EARLY: &str = "connection closed before the transfer finished";

/// A failed write means the connection is gone.
fn lost(error: crate::error::ProtocolError) -> Stop {
    Stop::Disconnected(error.to_string())
}

impl Machine {
    /// A lost connection after the offer was accepted is resumable. Before that it is just an error.
    fn disconnected(&self, error: String) -> ReceiveResult {
        match &self.transfer {
            Some(transfer) => ReceiveResult::Interrupted {
                transfer_id: transfer.transfer_id.clone(),
                error,
            },
            None => ReceiveResult::Error { error },
        }
    }

    async fn run_loop(&mut self, mut frames: mpsc::Receiver<ReadEvent>) -> ReceiveResult {
        let hello_deadline = tokio::time::Instant::now() + HELLO_TIMEOUT;
        loop {
            let event = tokio::select! {
                biased;
                _ = self.shared.cancel.cancelled() => return ReceiveResult::Cancelled,
                _ = tokio::time::sleep_until(hello_deadline), if self.session.is_none() => {
                    return ReceiveResult::Error { error: "sender did not say hello in time".into() };
                }
                event = frames.recv() => event,
            };
            let frame = match event {
                Some(ReadEvent::Frame(frame)) => frame,
                Some(ReadEvent::Closed(Some(error))) => return self.disconnected(error),
                Some(ReadEvent::Closed(None)) | None => {
                    return self.disconnected(CLOSED_EARLY.into())
                }
            };

            match self.handle_frame(frame, &mut frames).await {
                Ok(Step::Continue) => {}
                Ok(Step::Finish(result)) => return result,
                Err(Stop::Cancelled) => return ReceiveResult::Cancelled,
                Err(Stop::Lost(error)) => return ReceiveResult::Error { error },
                Err(Stop::Disconnected(error)) => return self.disconnected(error),
                Err(Stop::Failed(error)) => {
                    if let Some(transfer) = &self.transfer {
                        let reason: String = error.chars().take(200).collect();
                        self.outbox.control_nowait(&ControlMessage::Cancel(Control {
                            transfer_id: transfer.transfer_id.clone(),
                            reason: Some(reason),
                        }));
                    }
                    return ReceiveResult::Error { error };
                }
            }
        }
    }

    async fn handle_frame(
        &mut self,
        frame: Frame,
        frames: &mut mpsc::Receiver<ReadEvent>,
    ) -> Result<Step, Stop> {
        match frame.kind {
            KIND_JSON => {
                let message = parse_control(&frame.body).map_err(|e| Stop::Lost(e.to_string()))?;
                self.handle_message(message, frames).await
            }
            KIND_CHUNK => {
                let (header_bytes, ciphertext) =
                    split_chunk_body(&frame.body).map_err(|e| Stop::Lost(e.to_string()))?;
                let header =
                    parse_chunk_header(header_bytes).map_err(|e| Stop::Lost(e.to_string()))?;
                self.handle_chunk(header, header_bytes, ciphertext).await?;
                Ok(Step::Continue)
            }
            other => Err(Stop::Lost(format!("unknown frame kind {other}"))),
        }
    }

    async fn handle_message(
        &mut self,
        message: ControlMessage,
        frames: &mut mpsc::Receiver<ReadEvent>,
    ) -> Result<Step, Stop> {
        match message {
            ControlMessage::Hello(hello) => self.on_hello(hello).await,
            ControlMessage::Offer(offer) => self.on_offer(offer, frames).await,
            ControlMessage::FileEnd(end) => self.on_file_end(end).await,
            ControlMessage::Cancel(control) => {
                let ours = self.transfer.as_ref().map(|t| t.transfer_id.as_str());
                if ours.is_none() || ours == Some(control.transfer_id.as_str()) {
                    return Ok(Step::Finish(ReceiveResult::Cancelled));
                }
                Ok(Step::Continue)
            }
            ControlMessage::Pause(_) => {
                self.shared
                    .emit(ReceiveState::Paused, StateDetail::default());
                Ok(Step::Continue)
            }
            ControlMessage::Resume(_) => {
                self.shared
                    .emit(ReceiveState::Receiving, StateDetail::default());
                Ok(Step::Continue)
            }
            ControlMessage::Ping => {
                self.outbox
                    .control(&ControlMessage::Pong)
                    .await
                    .map_err(lost)?;
                Ok(Step::Continue)
            }
            // ACCEPT, REJECT, CHUNK_ACK, COMPLETE and PONG are sender-bound.
            _ => Ok(Step::Continue),
        }
    }

    async fn reject(&self, reason: &str) -> Result<Step, Stop> {
        self.outbox
            .control(&ControlMessage::Reject(Reject {
                transfer_id: None,
                reason: reason.to_owned(),
            }))
            .await
            .map_err(lost)?;
        Ok(Step::Finish(ReceiveResult::Declined {
            reason: reason.to_owned(),
        }))
    }

    async fn on_hello(&mut self, hello: Hello) -> Result<Step, Stop> {
        if self.session.is_some() || self.peer.is_some() {
            return Ok(Step::Continue);
        }
        if hello.version != PROTOCOL_VERSION {
            return self
                .reject(&format!("unsupported protocol version {}", hello.version))
                .await;
        }
        if !self.shared.delegate.authorize(&hello) {
            return self
                .reject("not authorized: check the pairing code or trust this device first")
                .await;
        }

        let reply = ControlMessage::Hello(Hello {
            version: PROTOCOL_VERSION,
            device: self.device.clone(),
            pub_key: self.keypair.public_key_hex().to_owned(),
            nonce: self.local_nonce.clone(),
            pair_token: None,
        });
        self.outbox.control(&reply).await.map_err(lost)?;

        let session = derive_session(
            &self.keypair,
            &hello.pub_key,
            &self.local_nonce,
            &hello.nonce,
        )
        .map_err(|e| Stop::Failed(e.to_string()))?;
        let detail = StateDetail {
            verification_code: Some(session.verification_code.clone()),
            sender: Some(hello.device.clone()),
            ..StateDetail::default()
        };
        self.peer = Some(hello.device);
        self.session = Some(session);
        self.shared.emit(ReceiveState::Verifying, detail);
        Ok(Step::Continue)
    }

    async fn on_offer(
        &mut self,
        offer: Offer,
        frames: &mut mpsc::Receiver<ReadEvent>,
    ) -> Result<Step, Stop> {
        let (Some(session), Some(peer)) = (&self.session, &self.peer) else {
            return Err(Stop::Failed("offer before handshake".into()));
        };
        if self.transfer.is_some() {
            return Err(Stop::Failed("a transfer is already in progress".into()));
        }
        validate_offer(&offer)?;

        let context = OfferContext {
            sender: peer.clone(),
            verification_code: session.verification_code.clone(),
        };
        self.shared.emit(
            ReceiveState::Offer,
            StateDetail {
                verification_code: Some(context.verification_code.clone()),
                sender: Some(peer.clone()),
                ..StateDetail::default()
            },
        );

        let accepted = self.ask(&offer, &context, frames).await?;
        if !accepted {
            self.outbox
                .control(&ControlMessage::Reject(Reject {
                    transfer_id: Some(offer.transfer_id.clone()),
                    reason: "declined by receiver".into(),
                }))
                .await
                .map_err(lost)?;
            return Ok(Step::Finish(ReceiveResult::Declined {
                reason: "declined by receiver".into(),
            }));
        }

        *self.shared.transfer_id.lock().expect("transfer id lock") =
            Some(offer.transfer_id.clone());
        let mut transfer = ActiveTransfer {
            transfer_id: offer.transfer_id.clone(),
            files: offer
                .files
                .iter()
                .map(|file| (file.id.clone(), file.clone()))
                .collect(),
            total_bytes: offer.total_bytes,
            received_bytes: 0,
            current: None,
            completed: Vec::new(),
            resumed: HashMap::new(),
        };
        let wants_resume = offer.resume == Some(true);
        let entries = if wants_resume {
            Some(
                self.collect_resume(&offer, peer.clone(), &mut transfer)
                    .await,
            )
        } else {
            None
        };
        let all_done = wants_resume && transfer.completed.len() == transfer.files.len();
        self.transfer = Some(transfer);
        self.outbox
            .control(&ControlMessage::Accept(Accept {
                transfer_id: offer.transfer_id,
                resume: entries,
            }))
            .await
            .map_err(lost)?;
        self.shared
            .emit(ReceiveState::Receiving, StateDetail::default());
        if all_done {
            let files = self
                .transfer
                .as_mut()
                .map(|t| std::mem::take(&mut t.completed))
                .unwrap_or_default();
            return Ok(Step::Finish(ReceiveResult::Done { files }));
        }
        Ok(Step::Continue)
    }

    /// Asks the app what it kept of an earlier attempt and keeps only what the protocol can use.
    /// Anything unusable is aborted, so it restarts from zero.
    async fn collect_resume(
        &self,
        offer: &Offer,
        sender: DeviceInfo,
        transfer: &mut ActiveTransfer,
    ) -> Vec<ResumeEntry> {
        let plans = self.shared.delegate.resume(offer, &sender).await;
        let mut entries = Vec::new();
        for (file_id, plan) in plans {
            let Some(meta) = transfer.files.get(&file_id).cloned() else {
                if let ResumePlan::Partial { sink, .. } = plan {
                    sink.abort().await;
                }
                continue;
            };
            match plan {
                ResumePlan::Done { location } => {
                    transfer.received_bytes += meta.size;
                    transfer.completed.push(ReceivedFile {
                        meta: meta.clone(),
                        location,
                    });
                    entries.push(ResumeEntry {
                        file_id,
                        chunks: meta.chunk_count,
                        done: true,
                    });
                }
                ResumePlan::Partial {
                    chunks,
                    sink,
                    prefix_hash,
                } => {
                    if chunks == 0 || chunks >= meta.chunk_count {
                        sink.abort().await;
                        continue;
                    }
                    transfer.received_bytes += (chunks * meta.chunk_size).min(meta.size);
                    transfer.resumed.insert(
                        file_id.clone(),
                        ResumedFile {
                            chunks,
                            sink,
                            hasher: prefix_hash,
                        },
                    );
                    entries.push(ResumeEntry {
                        file_id,
                        chunks,
                        done: false,
                    });
                }
            }
        }
        entries.sort_by(|a, b| a.file_id.cmp(&b.file_id));
        entries
    }

    /// Waits for the user's decision while still watching the connection and the local cancel.
    async fn ask(
        &self,
        offer: &Offer,
        context: &OfferContext,
        frames: &mut mpsc::Receiver<ReadEvent>,
    ) -> Result<bool, Stop> {
        let delegate = self.shared.delegate.clone();
        let decision = delegate.on_offer(offer, context);
        tokio::pin!(decision);
        loop {
            tokio::select! {
                biased;
                _ = self.shared.cancel.cancelled() => return Err(Stop::Cancelled),
                event = frames.recv() => match event {
                    Some(ReadEvent::Frame(frame)) if frame.kind == KIND_JSON => {
                        match parse_control(&frame.body).map_err(|e| Stop::Lost(e.to_string()))? {
                            ControlMessage::Cancel(_) => return Err(Stop::Cancelled),
                            ControlMessage::Ping => self.outbox.control(&ControlMessage::Pong).await.map_err(lost)?,
                            ControlMessage::Pause(_) | ControlMessage::Resume(_) => {}
                            _ => return Err(Stop::Failed("unexpected message while waiting for approval".into())),
                        }
                    }
                    Some(ReadEvent::Frame(_)) => return Err(Stop::Failed("unexpected data while waiting for approval".into())),
                    Some(ReadEvent::Closed(Some(error))) => return Err(Stop::Disconnected(error)),
                    Some(ReadEvent::Closed(None)) | None => return Err(Stop::Disconnected(CLOSED_EARLY.into())),
                },
                accepted = &mut decision => return Ok(accepted),
            }
        }
    }

    async fn open_active(&mut self, meta: &FileMeta) -> Result<(), Stop> {
        let transfer_id = self
            .transfer
            .as_ref()
            .map(|t| t.transfer_id.clone())
            .unwrap_or_default();
        let kept = self
            .transfer
            .as_mut()
            .and_then(|t| t.resumed.remove(&meta.id));
        let active = match kept {
            Some(kept) => ActiveFile {
                meta: meta.clone(),
                sink: kept.sink,
                hasher: kept.hasher,
                expected_index: kept.chunks,
                bytes: (kept.chunks * meta.chunk_size).min(meta.size),
            },
            None => {
                let sink = self
                    .shared
                    .delegate
                    .open_sink(meta, &transfer_id)
                    .await
                    .map_err(|e| Stop::Failed(format!("could not create {}: {e}", meta.name)))?;
                ActiveFile {
                    meta: meta.clone(),
                    sink,
                    hasher: Sha256::new(),
                    expected_index: 0,
                    bytes: 0,
                }
            }
        };
        if let Some(transfer) = &mut self.transfer {
            transfer.current = Some(active);
        }
        Ok(())
    }

    async fn handle_chunk(
        &mut self,
        header: ChunkHeader,
        header_bytes: &[u8],
        ciphertext: &[u8],
    ) -> Result<(), Stop> {
        let Some(session) = &self.session else {
            return Err(Stop::Failed("chunk without an accepted offer".into()));
        };
        let Some(transfer) = &self.transfer else {
            return Err(Stop::Failed("chunk without an accepted offer".into()));
        };
        if header.transfer_id != transfer.transfer_id {
            return Err(Stop::Failed("chunk for an unknown transfer".into()));
        }
        let meta = match transfer.files.get(&header.file_id) {
            Some(meta) if meta.index == header.file_index => meta.clone(),
            _ => return Err(Stop::Failed("chunk for an unknown file".into())),
        };
        if header.index >= meta.chunk_count {
            return Err(Stop::Failed("chunk index out of range".into()));
        }
        if let Some(active) = &transfer.current {
            if active.meta.id != meta.id {
                return Err(Stop::Failed("file ended without FILE_END".into()));
            }
        }

        // Decrypt before touching disk, so a forged chunk never creates a file.
        let plaintext = session
            .decrypt_chunk(&header, header_bytes, ciphertext)
            .map_err(|e| Stop::Failed(e.to_string()))?;
        if plaintext.len() as u64 > meta.chunk_size {
            return Err(Stop::Failed("chunk larger than declared size".into()));
        }

        if self.transfer.as_ref().is_some_and(|t| t.current.is_none()) {
            self.open_active(&meta).await?;
        }
        let transfer = self.transfer.as_mut().expect("checked above");
        let active = transfer.current.as_mut().expect("opened above");
        if header.index != active.expected_index {
            return Err(Stop::Failed("chunk arrived out of order".into()));
        }

        active
            .sink
            .write(&plaintext)
            .await
            .map_err(|e| Stop::Failed(format!("could not write {}: {e}", meta.name)))?;
        active.hasher.update(&plaintext);
        active.expected_index += 1;
        active.bytes += plaintext.len() as u64;
        transfer.received_bytes += plaintext.len() as u64;

        let progress = ReceiveProgress {
            transfer_id: transfer.transfer_id.clone(),
            file_index: active.meta.index as usize,
            file_count: transfer.files.len(),
            file_name: active.meta.name.clone(),
            file_bytes: active.bytes,
            file_size: active.meta.size,
            bytes_received: transfer.received_bytes,
            total_bytes: transfer.total_bytes,
        };
        let ack = ControlMessage::ChunkAck(ChunkAck {
            transfer_id: transfer.transfer_id.clone(),
            file_id: meta.id.clone(),
            index: header.index,
        });
        self.outbox.control(&ack).await.map_err(lost)?;
        self.shared.delegate.on_progress(progress);
        Ok(())
    }

    async fn on_file_end(&mut self, end: FileEnd) -> Result<Step, Stop> {
        let Some(transfer) = &self.transfer else {
            return Err(Stop::Failed("FILE_END without a transfer".into()));
        };
        let Some(meta) = transfer.files.get(&end.file_id).cloned() else {
            return Err(Stop::Failed("FILE_END for an unknown file".into()));
        };
        if let Some(active) = &transfer.current {
            if active.meta.id != meta.id {
                return Err(Stop::Failed("FILE_END for the wrong file".into()));
            }
        }
        if transfer.current.is_none() {
            // A file with no chunks (an empty file) is created here.
            self.open_active(&meta).await?;
        }

        let transfer = self.transfer.as_mut().expect("checked above");
        let active = transfer.current.take().expect("opened above");
        let digest = hex::encode(active.hasher.clone().finalize());
        let complete =
            active.expected_index == end.chunk_count && end.chunk_count == meta.chunk_count;
        let hash_matches = digest == meta.sha256 && end.sha256 == meta.sha256;

        if !complete || !hash_matches {
            active.sink.abort().await;
            let reason = if !complete {
                "missing chunks"
            } else {
                "hash mismatch"
            };
            let _ = self
                .outbox
                .control(&ControlMessage::Complete(Complete {
                    transfer_id: transfer.transfer_id.clone(),
                    file_id: meta.id.clone(),
                    ok: false,
                    reason: Some(reason.into()),
                }))
                .await;
            return Ok(Step::Finish(ReceiveResult::Error {
                error: format!("{}: {reason}", meta.name),
            }));
        }

        let location = active
            .sink
            .finish()
            .await
            .map_err(|e| Stop::Failed(format!("could not save {}: {e}", meta.name)))?;
        transfer.completed.push(ReceivedFile {
            meta: meta.clone(),
            location: location.clone(),
        });
        self.shared.delegate.on_file_complete(&meta, &location);
        self.outbox
            .control(&ControlMessage::Complete(Complete {
                transfer_id: transfer.transfer_id.clone(),
                file_id: meta.id.clone(),
                ok: true,
                reason: None,
            }))
            .await
            .map_err(lost)?;

        if transfer.completed.len() == transfer.files.len() {
            let files = std::mem::take(&mut transfer.completed);
            return Ok(Step::Finish(ReceiveResult::Done { files }));
        }
        Ok(Step::Continue)
    }
}

fn validate_offer(offer: &Offer) -> Result<(), Stop> {
    let fail = |text: String| Err(Stop::Failed(text));
    let mut total: u64 = 0;
    for file in &offer.files {
        total = total
            .checked_add(file.size)
            .ok_or_else(|| Stop::Failed("offer size overflows".into()))?;
    }
    if total != offer.total_bytes {
        return fail("offer totalBytes does not match its files".into());
    }
    for file in &offer.files {
        if safe_relative_segments(&file.name).is_none() {
            return fail(format!("unsafe file name in offer: {}", file.name));
        }
        if file.chunk_size > (MAX_FRAME_BYTES / 2) as u64 {
            return fail("chunk size too large".into());
        }
        if file.chunk_count != chunk_count_for(file.size, file.chunk_size) {
            return fail(format!("chunk count for {} is inconsistent", file.name));
        }
    }
    let ids: HashSet<&str> = offer.files.iter().map(|file| file.id.as_str()).collect();
    if ids.len() != offer.files.len() {
        return fail("duplicate file ids in offer".into());
    }
    let indexes: HashSet<u32> = offer.files.iter().map(|file| file.index).collect();
    if indexes.len() != offer.files.len() {
        return fail("duplicate file indexes in offer".into());
    }
    Ok(())
}
