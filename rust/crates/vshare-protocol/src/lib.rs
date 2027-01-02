//! V_share transfer protocol.
//!
//! Wire-compatible with the TypeScript implementation in `packages/protocol`. The crate does no
//! file or network I/O of its own: it works on any `AsyncRead + AsyncWrite` stream (TCP,
//! Bluetooth RFCOMM) and on the [`files::FileSource`] / [`files::FileSink`] traits.

pub mod constants;
pub mod crypto;
pub mod error;
pub mod files;
pub mod framing;
pub mod messages;
pub mod paths;
pub mod qr;
pub mod receiver;
pub mod sender;
pub mod transport;

pub use constants::*;
pub use crypto::{derive_session, random_hex, Keypair, SessionKeys};
pub use error::{ProtocolError, Result};
pub use files::{FileSink, FileSource};
pub use messages::*;
pub use paths::safe_relative_segments;
pub use qr::{decode_pair_uri, encode_pair_uri, PairInvite};
pub use receiver::{
    OfferContext, ReceiveProgress, ReceiveResult, ReceiveState, ReceivedFile, Receiver,
    ReceiverDelegate, ReceiverHandle, ResumePlan,
};
pub use sender::{SendProgress, SendResult, SendState, Sender, SenderHandle, SenderOptions};
pub use transport::StateDetail;
