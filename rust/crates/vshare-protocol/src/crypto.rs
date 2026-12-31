//! Session key agreement and chunk encryption.
//!
//! X25519 + HKDF-SHA256 derive one AES-256-GCM key per connection. The two nonces and the two
//! public keys are sorted before use, so both sides compute the same salt and the same code.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

use crate::constants::{KDF_INFO_SESSION, KDF_INFO_VERIFY};
use crate::error::{ProtocolError, Result};
use crate::messages::ChunkHeader;

/// Fresh ephemeral X25519 keypair. One per connection.
pub struct Keypair {
    secret: StaticSecret,
    public_key_hex: String,
}

impl Keypair {
    pub fn generate() -> Self {
        let mut bytes = Zeroizing::new([0u8; 32]);
        fill_random(&mut *bytes);
        Self::from_secret_bytes(*bytes)
    }

    /// Builds a keypair from fixed bytes. For tests and known-answer checks.
    pub fn from_secret_bytes(bytes: [u8; 32]) -> Self {
        let secret = StaticSecret::from(bytes);
        let public_key_hex = hex::encode(PublicKey::from(&secret).as_bytes());
        Self {
            secret,
            public_key_hex,
        }
    }

    pub fn public_key_hex(&self) -> &str {
        &self.public_key_hex
    }
}

fn fill_random(buf: &mut [u8]) {
    // The operating system's random source is always present on the platforms V_share supports.
    getrandom::fill(buf).expect("the operating system random source failed");
}

/// Random lowercase hex string of `byte_length` bytes. Used for ids, nonces and tokens.
pub fn random_hex(byte_length: usize) -> String {
    let mut bytes = vec![0u8; byte_length];
    fill_random(&mut bytes);
    hex::encode(bytes)
}

fn sorted_concat(a: &str, b: &str) -> Result<Vec<u8>> {
    let (first, second) = if a < b { (a, b) } else { (b, a) };
    let mut out = hex::decode(first).map_err(|_| ProtocolError::Crypto("bad hex".into()))?;
    out.extend(hex::decode(second).map_err(|_| ProtocolError::Crypto("bad hex".into()))?);
    Ok(out)
}

pub struct SessionKeys {
    key: Zeroizing<[u8; 32]>,
    cipher: Aes256Gcm,
    /// Six-digit code both users compare on screen to detect a man-in-the-middle.
    pub verification_code: String,
}

/// Derives the per-connection session key with X25519 + HKDF-SHA256.
/// The nonces and public keys bind the key to this exact handshake.
pub fn derive_session(
    local: &Keypair,
    remote_public_key_hex: &str,
    local_nonce: &str,
    remote_nonce: &str,
) -> Result<SessionKeys> {
    let remote_bytes: [u8; 32] = hex::decode(remote_public_key_hex)
        .ok()
        .and_then(|v| v.try_into().ok())
        .ok_or_else(|| ProtocolError::Crypto("invalid public key".into()))?;
    let shared = local.secret.diffie_hellman(&PublicKey::from(remote_bytes));
    // A low-order remote key would make the shared secret all zeros. Refuse it.
    if !shared.was_contributory() {
        return Err(ProtocolError::Crypto(
            "invalid private or public key received".into(),
        ));
    }

    let salt = sorted_concat(local_nonce, remote_nonce)?;
    let mut key = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(Some(&salt), shared.as_bytes())
        .expand(KDF_INFO_SESSION.as_bytes(), &mut *key)
        .map_err(|_| ProtocolError::Crypto("key derivation failed".into()))?;

    let mut verify_input = Vec::new();
    verify_input.extend_from_slice(KDF_INFO_VERIFY.as_bytes());
    verify_input.extend(sorted_concat(
        local.public_key_hex(),
        remote_public_key_hex,
    )?);
    verify_input.extend_from_slice(shared.as_bytes());
    let digest = Sha256::digest(&verify_input);
    let number = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 1_000_000;

    let cipher = Aes256Gcm::new_from_slice(&*key)
        .map_err(|_| ProtocolError::Crypto("bad key length".into()))?;
    Ok(SessionKeys {
        key,
        cipher,
        verification_code: format!("{number:06}"),
    })
}

/// 12-byte GCM nonce: file index (u32 BE) followed by chunk index (u64 BE).
/// Unique per (key, file, chunk), which is what GCM requires.
pub fn chunk_nonce(file_index: u32, index: u64) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[..4].copy_from_slice(&file_index.to_be_bytes());
    nonce[4..].copy_from_slice(&index.to_be_bytes());
    nonce
}

impl SessionKeys {
    pub fn key(&self) -> &[u8; 32] {
        &self.key
    }

    /// Encrypts one chunk. The serialized header is authenticated as AAD.
    pub fn encrypt_chunk(
        &self,
        header: &ChunkHeader,
        header_bytes: &[u8],
        plaintext: &[u8],
    ) -> Result<Vec<u8>> {
        let nonce = chunk_nonce(header.file_index, header.index);
        self.cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: header_bytes,
                },
            )
            .map_err(|_| ProtocolError::Crypto("encryption failed".into()))
    }

    /// Decrypts one chunk. Fails if the ciphertext or header was tampered with.
    pub fn decrypt_chunk(
        &self,
        header: &ChunkHeader,
        header_bytes: &[u8],
        ciphertext: &[u8],
    ) -> Result<Vec<u8>> {
        let nonce = chunk_nonce(header.file_index, header.index);
        self.cipher
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: ciphertext,
                    aad: header_bytes,
                },
            )
            .map_err(|_| ProtocolError::Crypto("chunk failed authentication".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> ChunkHeader {
        ChunkHeader {
            transfer_id: "0123456789abcdef".into(),
            file_id: "f0".into(),
            file_index: 0,
            index: 5,
        }
    }

    #[test]
    fn both_ends_derive_the_same_key_and_code() {
        let a = Keypair::generate();
        let b = Keypair::generate();
        let (na, nb) = (random_hex(16), random_hex(16));
        let one = derive_session(&a, b.public_key_hex(), &na, &nb).unwrap();
        let two = derive_session(&b, a.public_key_hex(), &nb, &na).unwrap();
        assert_eq!(one.key(), two.key());
        assert_eq!(one.verification_code, two.verification_code);
        assert_eq!(one.verification_code.len(), 6);
        assert!(one.verification_code.bytes().all(|c| c.is_ascii_digit()));
    }

    #[test]
    fn different_nonces_give_different_keys() {
        let a = Keypair::generate();
        let b = Keypair::generate();
        let one = derive_session(&a, b.public_key_hex(), &random_hex(16), &random_hex(16)).unwrap();
        let two = derive_session(&a, b.public_key_hex(), &random_hex(16), &random_hex(16)).unwrap();
        assert_ne!(one.key(), two.key());
    }

    #[test]
    fn chunk_round_trips_and_any_tampering_is_rejected() {
        let a = Keypair::generate();
        let b = Keypair::generate();
        let (na, nb) = (random_hex(16), random_hex(16));
        let sender = derive_session(&a, b.public_key_hex(), &na, &nb).unwrap();
        let receiver = derive_session(&b, a.public_key_hex(), &nb, &na).unwrap();

        let header = header();
        let header_bytes = serde_json::to_vec(&header).unwrap();
        let plaintext = b"hello chunk".to_vec();
        let ciphertext = sender
            .encrypt_chunk(&header, &header_bytes, &plaintext)
            .unwrap();
        assert_eq!(
            receiver
                .decrypt_chunk(&header, &header_bytes, &ciphertext)
                .unwrap(),
            plaintext
        );

        let mut flipped = ciphertext.clone();
        flipped[0] ^= 1;
        assert!(receiver
            .decrypt_chunk(&header, &header_bytes, &flipped)
            .is_err());

        let mut other_header = header.clone();
        other_header.index = 6;
        let other_bytes = serde_json::to_vec(&other_header).unwrap();
        assert!(receiver
            .decrypt_chunk(&other_header, &other_bytes, &ciphertext)
            .is_err());
        assert!(receiver
            .decrypt_chunk(&header, &other_bytes, &ciphertext)
            .is_err());
    }

    #[test]
    fn nonce_layout_is_file_index_then_chunk_index() {
        assert_eq!(chunk_nonce(1, 2), [0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 2]);
        assert_eq!(chunk_nonce(0, u64::MAX)[4..], [0xff; 8]);
    }

    #[test]
    fn an_all_zero_shared_secret_is_refused() {
        let a = Keypair::generate();
        let zero_key = "0".repeat(64);
        assert!(derive_session(&a, &zero_key, &random_hex(16), &random_hex(16)).is_err());
    }
}
