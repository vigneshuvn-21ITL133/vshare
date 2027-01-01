//! Sends one or more files to a receiver over an established stream.
//!
//! Flow: HELLO both ways, derive the session key, hash the files, OFFER, wait for ACCEPT, then
//! stream encrypted chunks with a sliding window of unacknowledged chunks, then FILE_END per file.
//!
//! HELLO goes out before the files are hashed. A receiver drops a connection that stays silent
//! for [`HELLO_TIMEOUT`], and hashing a large file takes longer than that.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, watch, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::constants::{CHUNK_SIZE, HELLO_TIMEOUT, MAX_WINDOW, PROTOCOL_VERSION, WINDOW_SIZE};
use crate::crypto::{derive_session, random_hex, Keypair, SessionKeys};
use crate::files::{chunk_count_for, hash_source, FileSource};
use crate::framing::{read_frame, KIND_JSON};
use crate::messages::*;
use crate::transport::{join_writer, outbox, writer_task, Outbox, StateDetail};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SendState {
    Preparing,
    Connecting,
    Verifying,
    Waiting,
    Sending,
    Paused,
    Done,
    Declined,
    Cancelled,
    /// The connection dropped after the receiver accepted. The transfer can be resumed.
    Interrupted,
    Error,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendProgress {
    pub transfer_id: String,
    pub file_index: usize,
    pub file_count: usize,
    pub file_name: String,
    pub file_bytes: u64,
    pub file_size: u64,
    pub bytes_sent: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendResult {
    Done,
    Declined {
        reason: String,
    },
    Cancelled,
    /// The connection dropped after the receiver accepted. Pass `transfer_id` (and the same chunk
    /// size and files) to [`SenderOptions::resume`] to continue.
    Interrupted {
        transfer_id: String,
        error: String,
    },
    Error {
        error: String,
    },
}

pub type StateFn = Arc<dyn Fn(SendState, StateDetail) + Send + Sync>;
pub type ProgressFn = Arc<dyn Fn(SendProgress) + Send + Sync>;

pub struct SenderOptions {
    pub device: DeviceInfo,
    pub files: Vec<Arc<dyn FileSource>>,
    /// Token from the receiver's QR code. `None` for manual IP connections.
    pub pair_token: Option<String>,
    pub chunk_size: usize,
    /// Chunks allowed in flight before the sender waits for acknowledgements. Clamped to
    /// `1..=MAX_WINDOW`, so memory stays bounded.
    pub window: usize,
    /// Continue an interrupted transfer: the `transfer_id` and `chunk_size` of the earlier attempt.
    /// The files must be the same. A changed file is detected by its hash and restarts from zero.
    pub resume_transfer_id: Option<String>,
    pub on_state: Option<StateFn>,
    pub on_progress: Option<ProgressFn>,
}

impl SenderOptions {
    pub fn new(device: DeviceInfo, files: Vec<Arc<dyn FileSource>>) -> Self {
        Self {
            device,
            files,
            pair_token: None,
            chunk_size: CHUNK_SIZE,
            window: WINDOW_SIZE,
            resume_transfer_id: None,
            on_state: None,
            on_progress: None,
        }
    }
}

struct SenderShared {
    cancel: CancellationToken,
    pause: watch::Sender<bool>,
    finished: AtomicBool,
    /// True once the receiver accepted. A lost connection after that point is resumable.
    accepted: AtomicBool,
    on_state: Option<StateFn>,
}

impl SenderShared {
    fn emit(&self, state: SendState, detail: StateDetail) {
        if let Some(callback) = &self.on_state {
            callback(state, detail);
        }
    }

    fn set_paused(&self, paused: bool, outbox: &Outbox, transfer_id: &str, from_peer: bool) {
        if self.finished.load(Ordering::SeqCst) {
            return;
        }
        let changed = self.pause.send_if_modified(|current| {
            if *current == paused {
                false
            } else {
                *current = paused;
                true
            }
        });
        if !changed {
            return;
        }
        self.emit(
            if paused {
                SendState::Paused
            } else {
                SendState::Sending
            },
            StateDetail::default(),
        );
        if !from_peer {
            let body = Control {
                transfer_id: transfer_id.to_owned(),
                reason: None,
            };
            outbox.control_nowait(&if paused {
                ControlMessage::Pause(body)
            } else {
                ControlMessage::Resume(body)
            });
        }
    }
}

/// Controls for a running transfer. Cheap to clone and safe to use from any thread.
#[derive(Clone)]
pub struct SenderHandle {
    transfer_id: String,
    outbox: Outbox,
    shared: Arc<SenderShared>,
}

impl SenderHandle {
    pub fn transfer_id(&self) -> &str {
        &self.transfer_id
    }

    /// Pauses sending. The receiver is told, so its screen can show it.
    pub fn pause(&self) {
        self.shared
            .set_paused(true, &self.outbox, &self.transfer_id, false);
    }

    pub fn resume(&self) {
        self.shared
            .set_paused(false, &self.outbox, &self.transfer_id, false);
    }

    pub fn cancel(&self) {
        if self.shared.finished.load(Ordering::SeqCst) {
            return;
        }
        self.outbox.control_nowait(&ControlMessage::Cancel(Control {
            transfer_id: self.transfer_id.clone(),
            reason: Some("cancelled by sender".into()),
        }));
        self.shared.cancel.cancel();
    }
}

enum Inbound {
    Message(ControlMessage),
    PeerCancelled,
    Closed(Option<String>),
}

/// Why the protocol run stopped before finishing.
enum Stop {
    Declined(String),
    Cancelled,
    /// Our own failure. The receiver is told with CANCEL.
    Failed(String),
    /// The connection is already gone.
    Lost(String),
}

/// Messages from the receiver, in order, with a small backlog for ones that arrive early.
struct Mailbox {
    rx: mpsc::UnboundedReceiver<Inbound>,
    pending: VecDeque<ControlMessage>,
    cancel: CancellationToken,
}

const PENDING_LIMIT: usize = 64;

impl Mailbox {
    fn absorb(&mut self, event: Option<Inbound>) -> Result<(), Stop> {
        match event {
            None => Err(Stop::Lost("connection closed".into())),
            Some(Inbound::Message(message)) => {
                if self.pending.len() >= PENDING_LIMIT {
                    self.pending.pop_front();
                }
                self.pending.push_back(message);
                Ok(())
            }
            Some(Inbound::PeerCancelled) => Err(Stop::Cancelled),
            Some(Inbound::Closed(error)) => Err(Stop::Lost(
                error.unwrap_or_else(|| "connection closed".into()),
            )),
        }
    }

    /// Runs `future` while watching for a cancel, a closed connection or a CANCEL from the peer.
    async fn guard<T>(&mut self, future: impl Future<Output = T>) -> Result<T, Stop> {
        tokio::pin!(future);
        loop {
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => return Err(Stop::Cancelled),
                event = self.rx.recv() => self.absorb(event)?,
                output = &mut future => return Ok(output),
            }
        }
    }

    /// Waits for a message that satisfies `matches`. Other messages are discarded.
    async fn wait(
        &mut self,
        matches: impl Fn(&ControlMessage) -> bool,
        timeout: Option<Duration>,
    ) -> Result<ControlMessage, Stop> {
        let deadline = timeout.map(|limit| tokio::time::Instant::now() + limit);
        loop {
            if let Some(position) = self.pending.iter().position(&matches) {
                return Ok(self.pending.remove(position).expect("position is in range"));
            }
            self.pending.clear();
            let sleep = async {
                match deadline {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => return Err(Stop::Cancelled),
                event = self.rx.recv() => self.absorb(event)?,
                _ = sleep => return Err(Stop::Failed("timed out waiting for the receiver".into())),
            }
        }
    }
}

pub struct Sender {
    options: SenderOptions,
    transfer_id: String,
    outbox: Outbox,
    out_rx: Option<mpsc::Receiver<crate::transport::Outgoing>>,
    shared: Arc<SenderShared>,
}

impl Sender {
    pub fn new(options: SenderOptions) -> Self {
        let (outbox, out_rx) = outbox();
        let (pause, _) = watch::channel(false);
        let shared = Arc::new(SenderShared {
            cancel: CancellationToken::new(),
            pause,
            finished: AtomicBool::new(false),
            accepted: AtomicBool::new(false),
            on_state: options.on_state.clone(),
        });
        let transfer_id = options
            .resume_transfer_id
            .clone()
            .unwrap_or_else(|| random_hex(16));
        Self {
            options,
            transfer_id,
            outbox,
            out_rx: Some(out_rx),
            shared,
        }
    }

    pub fn transfer_id(&self) -> &str {
        &self.transfer_id
    }

    pub fn handle(&self) -> SenderHandle {
        SenderHandle {
            transfer_id: self.transfer_id.clone(),
            outbox: self.outbox.clone(),
            shared: self.shared.clone(),
        }
    }

    /// Runs the transfer to the end and returns how it went. Never panics on peer input.
    pub async fn run<S>(mut self, stream: S) -> SendResult
    where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        let (read_half, write_half) = tokio::io::split(stream);
        let out_rx = self
            .out_rx
            .take()
            .expect("run consumes the sender, so it runs once");
        let writer = tokio::spawn(writer_task(write_half, out_rx));

        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let window_size = self.options.window.clamp(1, MAX_WINDOW);
        let window = Arc::new(Semaphore::new(window_size));
        let reader = tokio::spawn(read_loop(
            read_half,
            in_tx,
            window.clone(),
            window_size,
            self.transfer_id.clone(),
            self.outbox.clone(),
            self.shared.clone(),
        ));

        let mut mailbox = Mailbox {
            rx: in_rx,
            pending: VecDeque::new(),
            cancel: self.shared.cancel.clone(),
        };
        let result = match self.protocol(&mut mailbox, &window).await {
            Ok(()) => SendResult::Done,
            Err(Stop::Declined(reason)) => SendResult::Declined { reason },
            Err(Stop::Cancelled) => SendResult::Cancelled,
            Err(Stop::Lost(error)) => {
                if self.shared.accepted.load(Ordering::SeqCst) {
                    SendResult::Interrupted {
                        transfer_id: self.transfer_id.clone(),
                        error,
                    }
                } else {
                    SendResult::Error { error }
                }
            }
            Err(Stop::Failed(error)) => {
                let reason: String = error.chars().take(200).collect();
                self.outbox.control_nowait(&ControlMessage::Cancel(Control {
                    transfer_id: self.transfer_id.clone(),
                    reason: Some(reason),
                }));
                SendResult::Error { error }
            }
        };

        self.shared.finished.store(true, Ordering::SeqCst);
        match &result {
            SendResult::Done => self.shared.emit(SendState::Done, StateDetail::default()),
            SendResult::Declined { reason } => self
                .shared
                .emit(SendState::Declined, StateDetail::reason(reason)),
            SendResult::Cancelled => self
                .shared
                .emit(SendState::Cancelled, StateDetail::default()),
            SendResult::Interrupted { error, .. } => self
                .shared
                .emit(SendState::Interrupted, StateDetail::error(error)),
            SendResult::Error { error } => self
                .shared
                .emit(SendState::Error, StateDetail::error(error)),
        }

        self.outbox.close().await;
        join_writer(writer).await;
        reader.abort();
        result
    }

    async fn protocol(&self, mailbox: &mut Mailbox, window: &Arc<Semaphore>) -> Result<(), Stop> {
        let files = &self.options.files;
        if files.is_empty() {
            return Err(Stop::Failed("no files selected".into()));
        }
        let chunk_size = self.options.chunk_size;
        let keypair = Keypair::generate();
        let local_nonce = random_hex(16);

        // Say hello first, so the receiver's hello timer is satisfied right away.
        self.shared
            .emit(SendState::Connecting, StateDetail::default());
        let hello = ControlMessage::Hello(Hello {
            version: PROTOCOL_VERSION,
            device: self.options.device.clone(),
            pub_key: keypair.public_key_hex().to_owned(),
            nonce: local_nonce.clone(),
            pair_token: self.options.pair_token.clone(),
        });
        mailbox
            .guard(self.outbox.control(&hello))
            .await?
            .map_err(lost)?;

        let reply = mailbox
            .wait(
                |m| matches!(m, ControlMessage::Hello(_) | ControlMessage::Reject(_)),
                Some(HELLO_TIMEOUT),
            )
            .await?;
        let remote = match reply {
            ControlMessage::Reject(reject) => return Err(Stop::Declined(reject.reason)),
            ControlMessage::Hello(hello) => hello,
            _ => unreachable!("wait only returns messages that matched"),
        };

        let session = derive_session(&keypair, &remote.pub_key, &local_nonce, &remote.nonce)
            .map_err(|e| Stop::Failed(e.to_string()))?;
        self.shared.emit(
            SendState::Verifying,
            StateDetail::code(&session.verification_code),
        );

        // The receiver waits for the OFFER with no time limit, so hashing can take as long as it needs.
        let mut metas = Vec::with_capacity(files.len());
        for (index, file) in files.iter().enumerate() {
            let sha256 = mailbox
                .guard(hash_source(file.as_ref(), chunk_size))
                .await?
                .map_err(|e| Stop::Failed(format!("could not read {}: {e}", file.name())))?;
            metas.push(FileMeta {
                id: format!("f{index}"),
                index: index as u32,
                name: file.name().to_owned(),
                size: file.size(),
                mime: file.mime().to_owned(),
                sha256,
                chunk_size: chunk_size as u64,
                chunk_count: chunk_count_for(file.size(), chunk_size as u64),
            });
        }

        let total_bytes: u64 = metas.iter().map(|meta| meta.size).sum();
        let offer = ControlMessage::Offer(Offer {
            transfer_id: self.transfer_id.clone(),
            files: metas.clone(),
            total_bytes,
            resume: self.options.resume_transfer_id.is_some().then_some(true),
        });
        mailbox
            .guard(self.outbox.control(&offer))
            .await?
            .map_err(lost)?;

        self.shared.emit(SendState::Waiting, StateDetail::default());
        let decision = mailbox
            .wait(
                |m| matches!(m, ControlMessage::Accept(_) | ControlMessage::Reject(_)),
                None,
            )
            .await?;
        let accept = match decision {
            ControlMessage::Reject(reject) => return Err(Stop::Declined(reject.reason)),
            ControlMessage::Accept(accept) => accept,
            _ => return Err(Stop::Failed("unexpected reply to the offer".into())),
        };
        let held = read_resume(&accept, self.options.resume_transfer_id.is_some(), &metas)?;
        self.shared.accepted.store(true, Ordering::SeqCst);

        self.shared.emit(SendState::Sending, StateDetail::default());
        self.send_all_files(mailbox, window, &session, &metas, &held, total_bytes)
            .await
    }

    fn report_progress(
        &self,
        file_index: usize,
        file_count: usize,
        file: &Arc<dyn FileSource>,
        file_bytes: u64,
        bytes_before: u64,
        total_bytes: u64,
    ) {
        if let Some(callback) = &self.options.on_progress {
            callback(SendProgress {
                transfer_id: self.transfer_id.clone(),
                file_index,
                file_count,
                file_name: file.name().to_owned(),
                file_bytes,
                file_size: file.size(),
                bytes_sent: bytes_before + file_bytes,
                total_bytes,
            });
        }
    }

    async fn send_all_files(
        &self,
        mailbox: &mut Mailbox,
        window: &Arc<Semaphore>,
        session: &SessionKeys,
        metas: &[FileMeta],
        held: &HashMap<String, ResumeEntry>,
        total_bytes: u64,
    ) -> Result<(), Stop> {
        let chunk_size = self.options.chunk_size as u64;
        let window_size = self.options.window.clamp(1, MAX_WINDOW);
        let mut pause_rx = self.shared.pause.subscribe();
        let mut bytes_before = 0u64;

        for (file_index, file) in self.options.files.iter().enumerate() {
            let meta = &metas[file_index];
            let entry = held.get(&meta.id);
            if entry.is_some_and(|entry| entry.done) {
                // Finished in an earlier attempt: nothing to send for this file.
                bytes_before += meta.size;
                continue;
            }
            let first_chunk = entry.map_or(0, |entry| entry.chunks);
            let mut file_bytes = (first_chunk * chunk_size).min(meta.size);
            if first_chunk > 0 {
                self.report_progress(
                    file_index,
                    metas.len(),
                    file,
                    file_bytes,
                    bytes_before,
                    total_bytes,
                );
            }

            for index in first_chunk..meta.chunk_count {
                while *pause_rx.borrow_and_update() {
                    let _ = mailbox.guard(pause_rx.changed()).await?;
                }
                mailbox
                    .guard(window.acquire())
                    .await?
                    .map_err(|_| Stop::Lost("connection closed".into()))?
                    .forget();

                let offset = index * chunk_size;
                let length = chunk_size.min(meta.size - offset) as usize;
                let plaintext = mailbox
                    .guard(file.read(offset, length))
                    .await?
                    .map_err(|e| Stop::Failed(format!("could not read {}: {e}", file.name())))?;
                if plaintext.len() != length {
                    return Err(Stop::Failed(format!("short read on {}", file.name())));
                }

                let header = ChunkHeader {
                    transfer_id: self.transfer_id.clone(),
                    file_id: meta.id.clone(),
                    file_index: file_index as u32,
                    index,
                };
                let header_bytes =
                    serde_json::to_vec(&header).map_err(|e| Stop::Failed(e.to_string()))?;
                let ciphertext = session
                    .encrypt_chunk(&header, &header_bytes, &plaintext)
                    .map_err(|e| Stop::Failed(e.to_string()))?;
                mailbox
                    .guard(self.outbox.chunk(&header_bytes, &ciphertext))
                    .await?
                    .map_err(lost)?;

                file_bytes += length as u64;
                self.report_progress(
                    file_index,
                    metas.len(),
                    file,
                    file_bytes,
                    bytes_before,
                    total_bytes,
                );
            }
            bytes_before += meta.size;

            // Wait until every chunk in flight is acknowledged, then close the file.
            let drained = mailbox
                .guard(window.acquire_many(window_size as u32))
                .await?
                .map_err(|_| Stop::Lost("connection closed".into()))?;
            drop(drained);

            let end = ControlMessage::FileEnd(FileEnd {
                transfer_id: self.transfer_id.clone(),
                file_id: meta.id.clone(),
                chunk_count: meta.chunk_count,
                sha256: meta.sha256.clone(),
            });
            mailbox
                .guard(self.outbox.control(&end))
                .await?
                .map_err(lost)?;

            let file_id = meta.id.clone();
            let complete = mailbox
                .wait(
                    move |m| matches!(m, ControlMessage::Complete(c) if c.file_id == file_id),
                    None,
                )
                .await?;
            if let ControlMessage::Complete(complete) = complete {
                if !complete.ok {
                    return Err(Stop::Failed(complete.reason.unwrap_or_else(|| {
                        format!("receiver could not save {}", file.name())
                    })));
                }
            }
        }
        Ok(())
    }
}

/// Checks what the receiver says it already holds. A wrong answer is a protocol error.
fn read_resume(
    accept: &Accept,
    asked: bool,
    metas: &[FileMeta],
) -> Result<HashMap<String, ResumeEntry>, Stop> {
    let mut held = HashMap::new();
    let Some(entries) = &accept.resume else {
        return Ok(held);
    };
    if !asked {
        return Err(Stop::Failed(
            "receiver sent resume data for a new transfer".into(),
        ));
    }
    for entry in entries {
        let Some(meta) = metas.iter().find(|meta| meta.id == entry.file_id) else {
            return Err(Stop::Failed(
                "receiver sent resume data for an unknown file".into(),
            ));
        };
        if held.contains_key(&entry.file_id) {
            return Err(Stop::Failed(
                "receiver sent resume data twice for one file".into(),
            ));
        }
        if entry.chunks > meta.chunk_count || (entry.done && entry.chunks != meta.chunk_count) {
            return Err(Stop::Failed("receiver sent invalid resume data".into()));
        }
        held.insert(entry.file_id.clone(), entry.clone());
    }
    Ok(held)
}

fn lost(error: crate::error::ProtocolError) -> Stop {
    Stop::Lost(error.to_string())
}

/// Reads frames from the receiver. Acknowledgements free window slots right here; everything
/// else is passed to the protocol task in order.
async fn read_loop<R: AsyncRead + Unpin>(
    mut reader: R,
    to_protocol: mpsc::UnboundedSender<Inbound>,
    window: Arc<Semaphore>,
    window_size: usize,
    transfer_id: String,
    outbox: Outbox,
    shared: Arc<SenderShared>,
) {
    loop {
        let frame = match read_frame(&mut reader).await {
            Ok(Some(frame)) => frame,
            Ok(None) => {
                let _ = to_protocol.send(Inbound::Closed(None));
                return;
            }
            Err(error) => {
                let _ = to_protocol.send(Inbound::Closed(Some(error.to_string())));
                return;
            }
        };
        if frame.kind != KIND_JSON {
            let _ = to_protocol.send(Inbound::Closed(Some(
                "unexpected frame from the receiver".into(),
            )));
            return;
        }
        let message = match parse_control(&frame.body) {
            Ok(message) => message,
            Err(error) => {
                let _ = to_protocol.send(Inbound::Closed(Some(error.to_string())));
                return;
            }
        };

        match message {
            ControlMessage::ChunkAck(ack) => {
                // Never let a misbehaving peer grow the window past its size.
                if ack.transfer_id == transfer_id && window.available_permits() < window_size {
                    window.add_permits(1);
                }
            }
            ControlMessage::Cancel(control) => {
                if control.transfer_id == transfer_id {
                    let _ = to_protocol.send(Inbound::PeerCancelled);
                    return;
                }
            }
            ControlMessage::Pause(_) => shared.set_paused(true, &outbox, &transfer_id, true),
            ControlMessage::Resume(_) => shared.set_paused(false, &outbox, &transfer_id, true),
            ControlMessage::Ping => outbox.control_nowait(&ControlMessage::Pong),
            other => {
                if to_protocol.send(Inbound::Message(other)).is_err() {
                    return;
                }
            }
        }
    }
}
