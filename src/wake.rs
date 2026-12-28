//! Wake-on-LAN magic packets, for the paired PC.
use std::net::{IpAddr, Ipv4Addr, UdpSocket};

use if_addrs::IfAddr;

use crate::error::{Error, Result};

/// Six hex pairs separated by `:` or `-`.
pub(crate) fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let parts: Vec<&str> = text.split([':', '-']).collect();
    let mut mac = [0; 6];
    if parts.len() != mac.len() {
        return None;
    }
    for (byte, part) in mac.iter_mut().zip(parts) {
        if part.len() != 2 || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        *byte = u8::from_str_radix(part, 16).ok()?;
    }
    Some(mac)
}

/// Six 0xFF bytes followed by the MAC address sixteen times.
fn packet(mac: [u8; 6]) -> Vec<u8> {
    let mut p = vec![0xff; 6];
    p.extend(mac.repeat(16));
    p
}

/// The IPv4 broadcast address of every network this host is on. Tailscale and
/// other point-to-point links have none.
fn broadcasts() -> std::io::Result<Vec<Ipv4Addr>> {
    Ok(if_addrs::get_if_addrs()?
        .into_iter()
        .filter(|i| !matches!(i.ip(), IpAddr::V4(ip) if ip.is_loopback()))
        .filter_map(|i| match i.addr {
            IfAddr::V4(a) => a.broadcast,
            IfAddr::V6(_) => None,
        })
        .collect())
}

/// Succeeds if the packet left on at least one network.
pub(crate) fn send(mac: [u8; 6]) -> Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_broadcast(true)?;
    let mut failure = None;
    let mut sent = false;
    for address in broadcasts()? {
        match socket.send_to(&packet(mac), (address, 9)) {
            Ok(_) => sent = true,
            Err(e) => failure = Some(e),
        }
    }
    match (sent, failure) {
        (true, _) => Ok(()),
        (false, Some(e)) => Err(e.into()),
        (false, None) => Err(Error::Internal("no network to send on".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magic_packet() {
        let mac = parse_mac("AA-BB-CC-DD-EE-0f").unwrap();
        let p = packet(mac);
        assert_eq!(
            (p.len(), &p[..7], &p[96..]),
            (102, &[255, 255, 255, 255, 255, 255, 0xaa][..], &mac[..])
        );
        for bad in [
            "",
            "aa:bb:cc:dd:ee",
            "aa:bb:cc:dd:ee:gg",
            "a:bb:cc:dd:ee:ff",
            "+a:bb:cc:dd:ee:ff",
        ] {
            assert!(parse_mac(bad).is_none(), "{bad}");
        }
    }
}
