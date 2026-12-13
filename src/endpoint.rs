//! Client-facing proxy addresses are display metadata, independent of socket binding.
use std::net::{IpAddr, SocketAddr};

pub fn local_ips() -> Vec<IpAddr> {
    let mut ips = Vec::new();
    for interface in if_addrs::get_if_addrs().unwrap_or_default() {
        let ip = interface.ip();
        if interface.is_oper_up()
            && !interface.is_link_local()
            && !ip.is_loopback()
            && !ip.is_unspecified()
            && !ip.is_multicast()
        {
            ips.push(ip);
        }
    }
    ips.sort_unstable();
    ips.dedup();
    ips
}

/// A wildcard listener may have several equally plausible client networks.
/// Never present a wildcard or choose an arbitrary interface for clients.
pub fn automatic(listen: SocketAddr, ips: &[IpAddr]) -> Option<SocketAddr> {
    if !listen.ip().is_unspecified() {
        return Some(listen);
    }
    let mut compatible = ips.iter().filter(|ip| ip.is_ipv4() == listen.is_ipv4());
    let first = *compatible.next()?;
    compatible
        .next()
        .is_none()
        .then_some(SocketAddr::new(first, listen.port()))
}

/// Empty selects automatic mode. Hostnames are used verbatim, never resolved.
pub fn valid(value: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    let Some((host, port)) = value.rsplit_once(':') else {
        return false;
    };
    if !port.bytes().all(|c| c.is_ascii_digit()) || port.parse::<u16>().unwrap_or(0) == 0 {
        return false;
    }
    if let Ok(addr) = value.parse::<SocketAddr>() {
        return !addr.ip().to_canonical().is_unspecified()
            && !addr.ip().is_multicast()
            && !host.contains('%');
    }
    let host = host.strip_suffix('.').unwrap_or(host);
    host.len() <= 253
        && host.bytes().any(|b| b.is_ascii_alphabetic())
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
}
