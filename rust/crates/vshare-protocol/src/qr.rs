//! Pairing invite carried in the receiver's QR code.
//!
//! ```text
//! vshare://pair?v=1&h=<host>&p=<port>&t=<token>&n=<device name>
//! ```
//!
//! Parsed by hand, the same way as the TypeScript version, so both ends agree on what is valid.

use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairInvite {
    pub host: String,
    pub port: u16,
    pub token: String,
    pub name: String,
}

const SCHEME: &str = "vshare://pair?";

/// JavaScript's `encodeURIComponent`: everything except letters, digits and `-_.!~*'()` is escaped.
fn encode_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// JavaScript's `decodeURIComponent`. Returns `None` for a malformed escape or invalid UTF-8.
fn decode_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let pair = bytes.get(i + 1..i + 3)?;
            let value = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
            out.push(value);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub fn encode_pair_uri(invite: &PairInvite) -> String {
    format!(
        "{SCHEME}v=1&h={}&p={}&t={}&n={}",
        encode_component(&invite.host),
        invite.port,
        invite.token,
        encode_component(&invite.name)
    )
}

fn valid_host(host: &str) -> bool {
    (1..=253).contains(&host.len())
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

fn valid_token(token: &str) -> bool {
    token.len() == 32
        && token
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Returns `None` for anything that is not a valid V_share pairing URI.
pub fn decode_pair_uri(uri: &str) -> Option<PairInvite> {
    let trimmed = uri.trim();
    let query = trimmed.strip_prefix(SCHEME)?;

    let mut fields: HashMap<String, String> = HashMap::new();
    for pair in query.split('&') {
        let Some(eq) = pair.find('=') else { continue };
        if eq == 0 {
            continue;
        }
        fields.insert(pair[..eq].to_owned(), decode_component(&pair[eq + 1..])?);
    }

    if fields.get("v").map(String::as_str) != Some("1") {
        return None;
    }
    let host = fields.get("h").cloned().unwrap_or_default();
    let port: u32 = fields.get("p")?.parse().ok()?;
    let token = fields.get("t").cloned().unwrap_or_default();
    let name: String = fields
        .get("n")
        .cloned()
        .unwrap_or_default()
        .chars()
        .take(64)
        .collect();
    let name = if name.is_empty() {
        "Device".to_owned()
    } else {
        name
    };

    if !valid_host(&host) || !(1..=65535).contains(&port) || !valid_token(&token) {
        return None;
    }
    Some(PairInvite {
        host,
        port: port as u16,
        token,
        name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invite() -> PairInvite {
        PairInvite {
            host: "192.168.1.23".into(),
            port: 47800,
            token: "0123456789abcdef0123456789abcdef".into(),
            name: "Vicky's PC & more".into(),
        }
    }

    #[test]
    fn round_trips_an_invite() {
        let uri = encode_pair_uri(&invite());
        assert!(uri.starts_with("vshare://pair?v=1&h=192.168.1.23&p=47800&t="));
        assert_eq!(decode_pair_uri(&uri), Some(invite()));
        assert_eq!(decode_pair_uri(&format!("  {uri}\n")), Some(invite()));
    }

    #[test]
    fn matches_what_javascript_produces() {
        // encodeURIComponent("Vicky's PC & more") === "Vicky's%20PC%20%26%20more"
        let uri = encode_pair_uri(&invite());
        assert!(uri.ends_with("&n=Vicky's%20PC%20%26%20more"), "{uri}");
        let uri = encode_pair_uri(&PairInvite {
            name: "Café ☕".into(),
            ..invite()
        });
        assert!(uri.ends_with("&n=Caf%C3%A9%20%E2%98%95"), "{uri}");
    }

    #[test]
    fn rejects_malformed_uris() {
        let good = encode_pair_uri(&invite());
        for bad in [
            "http://example.com",
            "vshare://pair?v=2&h=a&p=1&t=0123456789abcdef0123456789abcdef",
            &good.replace("p=47800", "p=0"),
            &good.replace("p=47800", "p=70000"),
            &good.replace("p=47800", "p=abc"),
            &good.replace("t=0123456789abcdef0123456789abcdef", "t=short"),
            &good.replace("h=192.168.1.23", "h=bad%20host"),
            &good.replace("&n=", "&n=%zz"),
            "vshare://pair?",
        ] {
            assert_eq!(decode_pair_uri(bad), None, "should reject {bad}");
        }
    }

    #[test]
    fn a_missing_name_becomes_device() {
        let uri = "vshare://pair?v=1&h=pc.local&p=1234&t=0123456789abcdef0123456789abcdef";
        assert_eq!(decode_pair_uri(uri).unwrap().name, "Device");
    }
}
