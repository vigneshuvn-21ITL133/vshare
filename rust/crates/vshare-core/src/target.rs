//! Parses what the user types in the "send to" box.

use vshare_protocol::{decode_pair_uri, DEFAULT_PORT};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub token: Option<String>,
}

/// Accepts a pairing link (`vshare://...`) or a host with an optional port. Never panics.
pub fn parse_target(target: &str) -> Result<Target, String> {
    let trimmed = target.trim();
    if trimmed.starts_with("vshare://") {
        return match decode_pair_uri(trimmed) {
            Some(invite) => Ok(Target {
                host: invite.host,
                port: invite.port,
                token: Some(invite.token),
            }),
            None => Err("That pairing link is not valid or is incomplete.".into()),
        };
    }
    let invalid = || "Enter a pairing link or an address like 192.168.1.23:47800.".to_string();
    let (host, port_text) = match trimmed.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (trimmed, None),
    };
    let host_ok = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    if !host_ok {
        return Err(invalid());
    }
    let port = match port_text {
        None => DEFAULT_PORT,
        Some(text) => {
            if text.is_empty() || text.len() > 5 || !text.chars().all(|c| c.is_ascii_digit()) {
                return Err(invalid());
            }
            let value: u32 = text.parse().map_err(|_| invalid())?;
            if !(1..=65535).contains(&value) {
                return Err("The port number is out of range.".into());
            }
            value as u16
        }
    };
    Ok(Target {
        host: host.to_owned(),
        port,
        token: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hosts_and_ports() {
        let t = parse_target(" 192.168.1.23:5000 ").unwrap();
        assert_eq!((t.host.as_str(), t.port), ("192.168.1.23", 5000));
        assert_eq!(parse_target("my-pc.local").unwrap().port, DEFAULT_PORT);
    }

    #[test]
    fn rejects_bad_input() {
        for bad in [
            "",
            "bad host",
            "host:",
            "host:abc",
            "host:123456",
            "a:b:c",
            "http://x",
        ] {
            assert!(parse_target(bad).is_err(), "{bad}");
        }
        assert_eq!(
            parse_target("h:0").unwrap_err(),
            "The port number is out of range."
        );
        assert_eq!(
            parse_target("h:65536").unwrap_err(),
            "The port number is out of range."
        );
        assert!(parse_target("vshare://nonsense").is_err());
    }

    #[test]
    fn reads_pair_links() {
        let uri = vshare_protocol::encode_pair_uri(&vshare_protocol::PairInvite {
            host: "10.0.0.5".into(),
            port: 47800,
            token: "ab".repeat(16),
            name: "PC".into(),
        });
        let t = parse_target(&uri).unwrap();
        assert_eq!(t.host, "10.0.0.5");
        assert_eq!(t.token.as_deref(), Some("ab".repeat(16).as_str()));
    }
}
