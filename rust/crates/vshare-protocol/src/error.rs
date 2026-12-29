use thiserror::Error;

/// Everything that can go wrong while framing, parsing or decrypting protocol data.
#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("frame too large: {0} bytes")]
    FrameTooLarge(usize),
    #[error("invalid frame length {0}")]
    InvalidFrameLength(u32),
    #[error("unknown frame kind {0}")]
    UnknownFrameKind(u8),
    #[error("chunk body too short")]
    ChunkBodyTooShort,
    #[error("chunk header overruns body")]
    ChunkHeaderOverrun,
    #[error("unrecognized control message")]
    BadMessage,
    #[error("invalid message: {0}")]
    Invalid(String),
    #[error("{0}")]
    Crypto(String),
    #[error("connection closed mid-frame")]
    TruncatedFrame,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, ProtocolError>;
