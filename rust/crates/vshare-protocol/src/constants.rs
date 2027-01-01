//! Protocol constants. These values are part of the wire format and match the TypeScript protocol.

use std::time::Duration;

/// Wire protocol version. Bumped only for incompatible changes.
pub const PROTOCOL_VERSION: i64 = 1;

/// Default TCP port a V_share device listens on.
pub const DEFAULT_PORT: u16 = 47800;

/// Plaintext bytes per encrypted chunk (1 MiB).
pub const CHUNK_SIZE: usize = 1024 * 1024;

/// Maximum chunks awaiting acknowledgement at once.
pub const WINDOW_SIZE: usize = 4;

/// Largest chunk window a sender may use. Bounds memory to `MAX_WINDOW * chunk size` per transfer.
pub const MAX_WINDOW: usize = 32;

/// Largest frame body accepted from a peer. Guards against memory exhaustion.
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Time a peer has to answer HELLO before the connection is dropped.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// Lifetime of a pairing token shown in a QR code.
pub const PAIR_TOKEN_TTL: Duration = Duration::from_secs(2 * 60);

/// Most files one offer may carry.
pub const MAX_FILES_PER_OFFER: usize = 10_000;

pub const KDF_INFO_SESSION: &str = "vshare/v1 session key";
pub const KDF_INFO_VERIFY: &str = "vshare/v1 verification code";
