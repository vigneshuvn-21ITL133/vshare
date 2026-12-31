//! Wire framing.
//!
//! ```text
//! frame := length(u32 BE) kind(u8) body
//! length counts kind + body.
//!
//! kind 0x01 JSON  : body is a UTF-8 JSON control message.
//! kind 0x02 CHUNK : body := headerLength(u32 BE) header(UTF-8 JSON) ciphertext
//! ```
//!
//! TCP and Bluetooth both deliver bytes in arbitrary pieces. [`read_frame`] reads exactly one
//! frame, however the bytes are split, so no separate buffering layer is needed.

use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::constants::MAX_FRAME_BYTES;
use crate::error::{ProtocolError, Result};

pub const KIND_JSON: u8 = 0x01;
pub const KIND_CHUNK: u8 = 0x02;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: u8,
    pub body: Vec<u8>,
}

pub fn encode_frame(kind: u8, body: &[u8]) -> Result<Vec<u8>> {
    let length = body.len() + 1;
    if length > MAX_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge(length));
    }
    let mut out = Vec::with_capacity(4 + length);
    out.extend_from_slice(&(length as u32).to_be_bytes());
    out.push(kind);
    out.extend_from_slice(body);
    Ok(out)
}

pub fn encode_json_frame<T: Serialize>(message: &T) -> Result<Vec<u8>> {
    let body = serde_json::to_vec(message).map_err(|e| ProtocolError::Invalid(e.to_string()))?;
    encode_frame(KIND_JSON, &body)
}

/// `header_bytes` must be the exact bytes that were authenticated as AAD when the ciphertext
/// was produced, so the sender serializes the header only once.
pub fn encode_chunk_frame(header_bytes: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>> {
    let body_len = 4 + header_bytes.len() + ciphertext.len();
    let length = body_len + 1;
    if length > MAX_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge(length));
    }
    let mut out = Vec::with_capacity(4 + length);
    out.extend_from_slice(&(length as u32).to_be_bytes());
    out.push(KIND_CHUNK);
    out.extend_from_slice(&(header_bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(header_bytes);
    out.extend_from_slice(ciphertext);
    Ok(out)
}

/// Splits a chunk frame body into its header bytes and ciphertext.
pub fn split_chunk_body(body: &[u8]) -> Result<(&[u8], &[u8])> {
    if body.len() < 4 {
        return Err(ProtocolError::ChunkBodyTooShort);
    }
    let header_length = u32::from_be_bytes([body[0], body[1], body[2], body[3]]) as usize;
    let end = 4usize
        .checked_add(header_length)
        .ok_or(ProtocolError::ChunkHeaderOverrun)?;
    if end > body.len() {
        return Err(ProtocolError::ChunkHeaderOverrun);
    }
    Ok((&body[4..end], &body[end..]))
}

/// Reads the next frame. Returns `Ok(None)` when the peer closed the connection cleanly
/// between frames, and an error when it closed in the middle of one.
pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Option<Frame>> {
    let mut length_bytes = [0u8; 4];
    let mut filled = 0;
    while filled < 4 {
        let n = reader.read(&mut length_bytes[filled..]).await?;
        if n == 0 {
            return if filled == 0 {
                Ok(None)
            } else {
                Err(ProtocolError::TruncatedFrame)
            };
        }
        filled += n;
    }

    let length = u32::from_be_bytes(length_bytes);
    if length < 1 || length as usize > MAX_FRAME_BYTES {
        return Err(ProtocolError::InvalidFrameLength(length));
    }

    let mut kind = [0u8; 1];
    read_exact_or_truncated(reader, &mut kind).await?;
    let mut body = vec![0u8; length as usize - 1];
    read_exact_or_truncated(reader, &mut body).await?;
    Ok(Some(Frame {
        kind: kind[0],
        body,
    }))
}

async fn read_exact_or_truncated<R: AsyncRead + Unpin>(
    reader: &mut R,
    buf: &mut [u8],
) -> Result<()> {
    match reader.read_exact(buf).await {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            Err(ProtocolError::TruncatedFrame)
        }
        Err(e) => Err(e.into()),
    }
}
