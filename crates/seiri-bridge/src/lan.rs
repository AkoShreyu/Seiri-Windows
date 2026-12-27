//! LAN IP filter matching Legacy `LanFilter.cs`:
//! Loopback, RFC1918, IPv4/IPv6 link-local, IPv6 ULA (`fc00::/7`), and opt-in Tailscale CGNAT (`100.64.0.0/10`).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

#[must_use]
pub fn is_allowed_ip(addr: IpAddr, allow_tailscale: bool) -> bool {
    match addr {
        IpAddr::V4(v4) => is_allowed_v4(v4, allow_tailscale),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_allowed_v4(mapped, allow_tailscale);
            }
            is_allowed_v6(v6)
        }
    }
}

fn is_allowed_v4(v4: Ipv4Addr, allow_tailscale: bool) -> bool {
    if v4.is_loopback() || v4.is_link_local() {
        return true;
    }
    let b = v4.octets();
    // 10.0.0.0/8
    if b[0] == 10 {
        return true;
    }
    // 172.16.0.0/12
    if b[0] == 172 && (16..=31).contains(&b[1]) {
        return true;
    }
    // 192.168.0.0/16
    if b[0] == 192 && b[1] == 168 {
        return true;
    }
    // 100.64.0.0/10 (Tailscale CGNAT)
    if allow_tailscale && b[0] == 100 && (64..=127).contains(&b[1]) {
        return true;
    }
    false
}

fn is_allowed_v6(v6: Ipv6Addr) -> bool {
    if v6.is_loopback() || v6.is_unicast_link_local() {
        return true;
    }
    let b = v6.octets();
    // fc00::/7 Unique Local Addresses (ULA)
    (b[0] & 0xFE) == 0xFC
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lan_filter_accepts_private_and_rejects_public_unless_tailscale() {
        assert!(is_allowed_ip("127.0.0.1".parse().unwrap(), false));
        assert!(is_allowed_ip("::1".parse().unwrap(), false));
        assert!(is_allowed_ip("192.168.1.42".parse().unwrap(), false));
        assert!(is_allowed_ip("10.0.0.5".parse().unwrap(), false));
        assert!(is_allowed_ip("172.16.0.1".parse().unwrap(), false));
        assert!(is_allowed_ip("169.254.1.2".parse().unwrap(), false));
        assert!(is_allowed_ip("fd00::1".parse().unwrap(), false));
        assert!(is_allowed_ip("::ffff:192.168.1.10".parse().unwrap(), false));

        assert!(!is_allowed_ip("8.8.8.8".parse().unwrap(), true));
        assert!(!is_allowed_ip("172.32.0.1".parse().unwrap(), true));
        assert!(!is_allowed_ip("100.64.0.1".parse().unwrap(), false));
        assert!(is_allowed_ip("100.64.0.1".parse().unwrap(), true));
        assert!(is_allowed_ip("100.127.255.254".parse().unwrap(), true));
    }
}
