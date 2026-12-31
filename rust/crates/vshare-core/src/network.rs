//! Finds the address other devices should connect to.

use std::net::IpAddr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalAddress {
    pub address: String,
    pub name: String,
}

/// Adapters that are usually virtual, mobile-data or local-only. Phones cannot reach a PC through
/// these, and a phone's own mobile-data adapter is not where a PC would find it.
const UNREACHABLE_ADAPTERS: &[&str] = &[
    "virtual",
    "vethernet",
    "vmware",
    "vmnet",
    "virtualbox",
    "docker",
    "wsl",
    "hyper-v",
    "loopback",
    "tailscale",
    "zerotier",
    "bluetooth",
    "default switch",
    "rmnet",
    "ccmni",
    "dummy",
    "tun",
    "veth",
    "br-",
];

/// IPv4 addresses on non-loopback interfaces, best candidates first.
pub fn local_addresses() -> Vec<LocalAddress> {
    let Ok(interfaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let found = interfaces
        .into_iter()
        .filter(|interface| !interface.is_loopback())
        .filter_map(|interface| match interface.ip() {
            IpAddr::V4(ip) => Some(LocalAddress {
                address: ip.to_string(),
                name: interface.name,
            }),
            IpAddr::V6(_) => None,
        })
        .collect();
    sort_candidates(found)
}

/// The address phones should connect to. `None` if there is no network.
pub fn primary_address() -> Option<String> {
    local_addresses()
        .into_iter()
        .next()
        .map(|entry| entry.address)
}

/// Real adapters beat virtual ones, and private LAN ranges beat everything else.
pub fn sort_candidates(mut entries: Vec<LocalAddress>) -> Vec<LocalAddress> {
    entries.sort_by_key(score); // stable, like the TypeScript version
    entries
}

fn score(entry: &LocalAddress) -> u32 {
    let name = entry.name.to_lowercase();
    let virtual_penalty = if UNREACHABLE_ADAPTERS
        .iter()
        .any(|needle| name.contains(needle))
    {
        10
    } else {
        0
    };
    virtual_penalty + rank(&entry.address)
}

fn rank(address: &str) -> u32 {
    if address.starts_with("192.168.") {
        return 0;
    }
    if address.starts_with("10.") {
        return 1;
    }
    if let Some(rest) = address.strip_prefix("172.") {
        if let Some(second) = rest
            .split('.')
            .next()
            .and_then(|part| part.parse::<u8>().ok())
        {
            if (16..=31).contains(&second) {
                return 2;
            }
        }
    }
    3
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, address: &str) -> LocalAddress {
        LocalAddress {
            address: address.into(),
            name: name.into(),
        }
    }

    #[test]
    fn real_wifi_beats_virtual_adapters() {
        let sorted = sort_candidates(vec![
            entry("vEthernet (Default Switch)", "192.168.56.1"),
            entry("VirtualBox Host-Only", "192.168.99.1"),
            entry("Wi-Fi", "192.168.1.20"),
        ]);
        assert_eq!(sorted[0].address, "192.168.1.20");
    }

    #[test]
    fn private_ranges_rank_in_order() {
        let sorted = sort_candidates(vec![
            entry("eth0", "8.8.4.4"),
            entry("eth1", "172.20.1.1"),
            entry("eth2", "10.1.1.1"),
            entry("eth3", "172.40.1.1"),
            entry("eth4", "192.168.0.9"),
        ]);
        let order: Vec<_> = sorted.iter().map(|e| e.address.as_str()).collect();
        assert_eq!(
            order,
            [
                "192.168.0.9",
                "10.1.1.1",
                "172.20.1.1",
                "8.8.4.4",
                "172.40.1.1"
            ]
        );
    }

    #[test]
    fn mobile_data_adapter_is_last_resort() {
        let sorted = sort_candidates(vec![
            entry("rmnet_data0", "10.64.1.2"),
            entry("wlan0", "192.168.43.1"),
        ]);
        assert_eq!(sorted[0].name, "wlan0");
    }
}
