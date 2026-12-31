//! Shared plumbing for the sender and receiver: an ordered outgoing queue drained by one
//! writer task, plus the state types both sides report.

use std::io;
use std::time::Duration;

use serde::Serialize;
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::error::{ProtocolError, Result};
use crate::framing::{encode_chunk_frame, encode_json_frame};
use crate::messages::{ControlMessage, DeviceInfo};

/// Frames waiting to be written. Data frames are limited by the send window, so this stays small.
const OUTBOX_CAPACITY: usize = 64;

/// How long to wait for queued frames to flush when a transfer ends.
const FLUSH_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) enum Outgoing {
    Frame(Vec<u8>),
    Close,
}

/// A cloneable handle for queueing frames on a connection.
#[derive(Clone)]
pub(crate) struct Outbox {
    tx: mpsc::Sender<Outgoing>,
}

pub(crate) fn outbox() -> (Outbox, mpsc::Receiver<Outgoing>) {
    let (tx, rx) = mpsc::channel(OUTBOX_CAPACITY);
    (Outbox { tx }, rx)
}

fn closed() -> ProtocolError {
    ProtocolError::Io(io::Error::new(
        io::ErrorKind::BrokenPipe,
        "connection closed",
    ))
}

impl Outbox {
    pub async fn control(&self, message: &ControlMessage) -> Result<()> {
        let frame = encode_json_frame(message)?;
        self.tx
            .send(Outgoing::Frame(frame))
            .await
            .map_err(|_| closed())
    }

    /// Queues a small control frame without waiting. Dropped if the queue is full or closed,
    /// which only happens when the peer has stopped reading.
    pub fn control_nowait(&self, message: &ControlMessage) {
        if let Ok(frame) = encode_json_frame(message) {
            let _ = self.tx.try_send(Outgoing::Frame(frame));
        }
    }

    pub async fn chunk(&self, header_bytes: &[u8], ciphertext: &[u8]) -> Result<()> {
        let frame = encode_chunk_frame(header_bytes, ciphertext)?;
        self.tx
            .send(Outgoing::Frame(frame))
            .await
            .map_err(|_| closed())
    }

    /// Asks the writer to flush what is queued and close the connection.
    pub async fn close(&self) {
        let _ = self.tx.send(Outgoing::Close).await;
    }
}

pub(crate) async fn writer_task<W: AsyncWrite + Unpin>(
    mut writer: W,
    mut rx: mpsc::Receiver<Outgoing>,
) {
    while let Some(item) = rx.recv().await {
        match item {
            Outgoing::Frame(frame) => {
                if writer.write_all(&frame).await.is_err() {
                    break;
                }
            }
            Outgoing::Close => break,
        }
    }
    let _ = writer.flush().await;
    let _ = writer.shutdown().await;
}

/// Waits for the writer to flush, but not forever if the peer has stopped reading.
pub(crate) async fn join_writer(handle: tokio::task::JoinHandle<()>) {
    let _ = tokio::time::timeout(FLUSH_TIMEOUT, handle).await;
}

/// Extra facts that go with a state change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StateDetail {
    pub verification_code: Option<String>,
    pub sender: Option<DeviceInfo>,
    pub reason: Option<String>,
    pub error: Option<String>,
}

impl StateDetail {
    pub fn code(code: &str) -> Self {
        Self {
            verification_code: Some(code.to_owned()),
            ..Self::default()
        }
    }
    pub fn reason(reason: &str) -> Self {
        Self {
            reason: Some(reason.to_owned()),
            ..Self::default()
        }
    }
    pub fn error(error: &str) -> Self {
        Self {
            error: Some(error.to_owned()),
            ..Self::default()
        }
    }
}
