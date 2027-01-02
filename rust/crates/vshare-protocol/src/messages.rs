//! Control messages and chunk headers. Field names and limits match the TypeScript (zod) schemas.

use serde::{Deserialize, Serialize};

use crate::constants::MAX_FILES_PER_OFFER;
use crate::error::{ProtocolError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DevicePlatform {
    Windows,
    Android,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub platform: DevicePlatform,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileMeta {
    pub id: String,
    pub index: u32,
    /// File name, or a relative path such as "photos/2026/a.jpg" when a folder was sent.
    pub name: String,
    pub size: u64,
    pub mime: String,
    pub sha256: String,
    pub chunk_size: u64,
    pub chunk_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hello {
    pub version: i64,
    pub device: DeviceInfo,
    /// X25519 public key, hex.
    pub pub_key: String,
    /// Random per-connection nonce, hex. Feeds the session key salt.
    pub nonce: String,
    /// Pairing token from the receiver's QR code, if the sender scanned one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    pub transfer_id: String,
    pub files: Vec<FileMeta>,
    pub total_bytes: u64,
    /// Set when this offer continues an interrupted transfer. `transfer_id` is then the id of the
    /// interrupted transfer. The receiver still asks its user for approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<bool>,
}

/// What the receiver already holds of one file of a resumed transfer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeEntry {
    pub file_id: String,
    /// Chunks already stored, counted from chunk 0 with no gaps.
    pub chunks: u64,
    /// The file was finished earlier. The sender skips it entirely.
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Accept {
    pub transfer_id: String,
    /// Present only in reply to an offer with `resume: true`. Files not listed start from zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Vec<ResumeEntry>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reject {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer_id: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChunkAck {
    pub transfer_id: String,
    pub file_id: String,
    pub index: u64,
}

/// Sent by the sender after the last chunk of a file. Lets the receiver verify.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEnd {
    pub transfer_id: String,
    pub file_id: String,
    pub chunk_count: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Complete {
    pub transfer_id: String,
    pub file_id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Body of PAUSE, RESUME and CANCEL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Control {
    pub transfer_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ControlMessage {
    #[serde(rename = "HELLO")]
    Hello(Hello),
    #[serde(rename = "OFFER")]
    Offer(Offer),
    #[serde(rename = "ACCEPT")]
    Accept(Accept),
    #[serde(rename = "REJECT")]
    Reject(Reject),
    #[serde(rename = "CHUNK_ACK")]
    ChunkAck(ChunkAck),
    #[serde(rename = "FILE_END")]
    FileEnd(FileEnd),
    #[serde(rename = "COMPLETE")]
    Complete(Complete),
    #[serde(rename = "PAUSE")]
    Pause(Control),
    #[serde(rename = "RESUME")]
    Resume(Control),
    #[serde(rename = "CANCEL")]
    Cancel(Control),
    #[serde(rename = "PING")]
    Ping,
    #[serde(rename = "PONG")]
    Pong,
}

/// Header carried in clear (and authenticated as AAD) in front of each chunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChunkHeader {
    pub transfer_id: String,
    pub file_id: String,
    pub file_index: u32,
    pub index: u64,
}

// ---------- validation ----------

/// Length in UTF-16 units, which is how the TypeScript schemas count.
fn len16(text: &str) -> usize {
    text.encode_utf16().count()
}

fn is_lower_hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn within(text: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&len16(text))
}

fn invalid<T>(what: &str) -> Result<T> {
    Err(ProtocolError::Invalid(what.to_owned()))
}

fn check_transfer_id(id: &str) -> Result<()> {
    if within(id, 8, 64) {
        Ok(())
    } else {
        invalid("transferId must be 8 to 64 characters")
    }
}

fn check_reason(reason: &Option<String>) -> Result<()> {
    match reason {
        Some(text) if len16(text) > 200 => invalid("reason is longer than 200 characters"),
        _ => Ok(()),
    }
}

impl DeviceInfo {
    pub fn validate(&self) -> Result<()> {
        if !within(&self.id, 8, 128) {
            return invalid("device id must be 8 to 128 characters");
        }
        if !within(&self.name, 1, 64) {
            return invalid("device name must be 1 to 64 characters");
        }
        Ok(())
    }
}

impl FileMeta {
    pub fn validate(&self) -> Result<()> {
        if !within(&self.id, 1, 64) {
            return invalid("file id must be 1 to 64 characters");
        }
        if !within(&self.name, 1, 512) {
            return invalid("file name must be 1 to 512 characters");
        }
        if len16(&self.mime) > 255 {
            return invalid("mime type is too long");
        }
        if !is_lower_hex(&self.sha256, 64) {
            return invalid("file sha256 must be 64 hex characters");
        }
        if self.chunk_size == 0 {
            return invalid("chunk size must be positive");
        }
        Ok(())
    }
}

impl ControlMessage {
    /// Applies the same limits as the TypeScript schemas. Call after deserializing untrusted input.
    pub fn validate(&self) -> Result<()> {
        match self {
            ControlMessage::Hello(hello) => {
                hello.device.validate()?;
                if !is_lower_hex(&hello.pub_key, 64) {
                    return invalid("pubKey must be 64 hex characters");
                }
                if !is_lower_hex(&hello.nonce, 32) {
                    return invalid("nonce must be 32 hex characters");
                }
                if let Some(token) = &hello.pair_token {
                    if !is_lower_hex(token, 32) {
                        return invalid("pairToken must be 32 hex characters");
                    }
                }
                Ok(())
            }
            ControlMessage::Offer(offer) => {
                check_transfer_id(&offer.transfer_id)?;
                if offer.files.is_empty() || offer.files.len() > MAX_FILES_PER_OFFER {
                    return invalid("an offer must carry 1 to 10000 files");
                }
                offer.files.iter().try_for_each(FileMeta::validate)
            }
            ControlMessage::Accept(accept) => {
                check_transfer_id(&accept.transfer_id)?;
                if let Some(entries) = &accept.resume {
                    if entries.len() > MAX_FILES_PER_OFFER {
                        return invalid("resume list is longer than 10000 entries");
                    }
                    for entry in entries {
                        if !within(&entry.file_id, 1, 64) {
                            return invalid("resume fileId must be 1 to 64 characters");
                        }
                    }
                }
                Ok(())
            }
            ControlMessage::Reject(reject) => {
                if let Some(id) = &reject.transfer_id {
                    check_transfer_id(id)?;
                }
                if len16(&reject.reason) > 200 {
                    return invalid("reason is longer than 200 characters");
                }
                Ok(())
            }
            ControlMessage::ChunkAck(ack) => check_transfer_id(&ack.transfer_id),
            ControlMessage::FileEnd(end) => {
                check_transfer_id(&end.transfer_id)?;
                if !is_lower_hex(&end.sha256, 64) {
                    return invalid("sha256 must be 64 hex characters");
                }
                Ok(())
            }
            ControlMessage::Complete(complete) => {
                check_transfer_id(&complete.transfer_id)?;
                check_reason(&complete.reason)
            }
            ControlMessage::Pause(control)
            | ControlMessage::Resume(control)
            | ControlMessage::Cancel(control) => {
                check_transfer_id(&control.transfer_id)?;
                check_reason(&control.reason)
            }
            ControlMessage::Ping | ControlMessage::Pong => Ok(()),
        }
    }
}

impl ChunkHeader {
    pub fn validate(&self) -> Result<()> {
        check_transfer_id(&self.transfer_id)
    }
}

/// Parses an untrusted JSON control message. Anything that does not match the schema is an error.
pub fn parse_control(bytes: &[u8]) -> Result<ControlMessage> {
    let message: ControlMessage =
        serde_json::from_slice(bytes).map_err(|_| ProtocolError::BadMessage)?;
    message.validate().map_err(|_| ProtocolError::BadMessage)?;
    Ok(message)
}

pub fn parse_chunk_header(bytes: &[u8]) -> Result<ChunkHeader> {
    let header: ChunkHeader =
        serde_json::from_slice(bytes).map_err(|_| ProtocolError::BadMessage)?;
    header.validate().map_err(|_| ProtocolError::BadMessage)?;
    Ok(header)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device() -> DeviceInfo {
        DeviceInfo {
            id: "device-id-0001".into(),
            name: "Laptop".into(),
            platform: DevicePlatform::Windows,
        }
    }

    #[test]
    fn hello_matches_the_typescript_wire_format() {
        let hello = ControlMessage::Hello(Hello {
            version: 1,
            device: device(),
            pub_key: "a".repeat(64),
            nonce: "b".repeat(32),
            pair_token: None,
        });
        let json = serde_json::to_value(&hello).unwrap();
        assert_eq!(json["type"], "HELLO");
        assert_eq!(json["pubKey"], "a".repeat(64));
        assert_eq!(json["device"]["platform"], "windows");
        assert!(
            json.get("pairToken").is_none(),
            "an absent token is omitted, not null"
        );
    }

    #[test]
    fn parses_what_the_typescript_side_sends() {
        let text =
            r#"{"type":"CHUNK_ACK","transferId":"0123456789abcdef","fileId":"f0","index":3}"#;
        match parse_control(text.as_bytes()).unwrap() {
            ControlMessage::ChunkAck(ack) => {
                assert_eq!((ack.file_id.as_str(), ack.index), ("f0", 3))
            }
            other => panic!("wrong message: {other:?}"),
        }
        assert!(matches!(
            parse_control(br#"{"type":"PING"}"#).unwrap(),
            ControlMessage::Ping
        ));
        assert!(matches!(
            parse_control(br#"{"type":"CANCEL","transferId":"0123456789abcdef","reason":"x"}"#)
                .unwrap(),
            ControlMessage::Cancel(_)
        ));
    }

    #[test]
    fn rejects_messages_that_break_the_schema() {
        let bad = [
            r#"{"type":"NOPE"}"#,
            r#"{"type":"ACCEPT"}"#,
            r#"{"type":"ACCEPT","transferId":"short"}"#,
            r#"{"type":"CHUNK_ACK","transferId":"0123456789abcdef","fileId":"f0","index":-1}"#,
            r#"{"type":"FILE_END","transferId":"0123456789abcdef","fileId":"f0","chunkCount":1,"sha256":"zz"}"#,
            r#"{"type":"REJECT","reason":"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"}"#,
            "not json",
        ];
        for text in bad {
            assert!(
                parse_control(text.as_bytes()).is_err(),
                "should reject {text}"
            );
        }
    }

    #[test]
    fn offer_limits_are_enforced() {
        let meta = |name: &str| FileMeta {
            id: "f0".into(),
            index: 0,
            name: name.into(),
            size: 1,
            mime: "text/plain".into(),
            sha256: "0".repeat(64),
            chunk_size: 1024,
            chunk_count: 1,
        };
        let ok = ControlMessage::Offer(Offer {
            transfer_id: "0123456789abcdef".into(),
            files: vec![meta("a.txt")],
            total_bytes: 1,
            resume: None,
        });
        assert!(ok.validate().is_ok());
        let empty = ControlMessage::Offer(Offer {
            transfer_id: "0123456789abcdef".into(),
            files: vec![],
            total_bytes: 0,
            resume: None,
        });
        assert!(empty.validate().is_err());
        let uppercase_hash = FileMeta {
            sha256: "A".repeat(64),
            ..meta("a.txt")
        };
        assert!(uppercase_hash.validate().is_err());
    }
}
