use std::net::{Ipv4Addr, SocketAddrV4};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket;

pub const WOL_UDP_PORT: u16 = 9;
pub const WOL_PACKET_LEN: usize = 102;
pub const DEFAULT_WOL_BROADCAST: &str = "255.255.255.255";

/// Validates and normalizes an Ethernet MAC address into `AA:BB:CC:DD:EE:FF`.
pub fn normalize_mac_address(raw: &str) -> Result<String> {
    let hex: String = raw
        .trim()
        .chars()
        .filter(|c| *c != ':' && *c != '-' && *c != '.')
        .collect();
    if hex.len() != 12 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("MAC address must contain 12 hex digits (e.g. AA:BB:CC:DD:EE:FF)");
    }
    let upper = hex.to_ascii_uppercase();
    if upper == "000000000000" || upper == "FFFFFFFFFFFF" {
        bail!("MAC address cannot be all-zero or broadcast");
    }
    let bytes: Vec<&str> = (0..12).step_by(2).map(|i| &upper[i..i + 2]).collect();
    Ok(bytes.join(":"))
}

/// Validates an optional IPv4 Wake-on-LAN broadcast/LAN address (blocks loopback & multicast).
pub fn normalize_wol_broadcast(raw: &str) -> Result<String> {
    let ip: Ipv4Addr = raw
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("wol_broadcast must be a valid IPv4 address"))?;
    if ip.is_loopback() || ip.is_multicast() || ip.is_unspecified() {
        bail!("wol_broadcast cannot be loopback, multicast, or 0.0.0.0");
    }
    Ok(ip.to_string())
}

/// Request payload for `POST /api/fleet/wol` (direct local LAN Wake-on-LAN magic packet).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WolDispatchRequest {
    pub mac_address: String,
    #[serde(default)]
    pub broadcast: Option<String>,
}

/// Result returned by Wake-on-LAN dispatch or sibling-relayed wake.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolDispatchResponse {
    pub ok: bool,
    pub mac_address: String,
    pub broadcast: String,
    pub relayed_via: Option<String>,
    pub detail: String,
}

/// Parses a validated `AA:BB:CC:DD:EE:FF` MAC string into 6 raw octets.
pub fn parse_mac_bytes(mac: &str) -> Result<[u8; 6]> {
    let normalized = normalize_mac_address(mac)?;
    let mut out = [0u8; 6];
    for (idx, part) in normalized.split(':').enumerate() {
        if idx >= 6 {
            bail!("MAC address has too many octets");
        }
        out[idx] =
            u8::from_str_radix(part, 16).with_context(|| format!("invalid MAC octet '{part}'"))?;
    }
    Ok(out)
}

/// Constructs a standard 102-byte AMD Magic Packet (`6 x 0xFF` followed by `16 x MAC`).
pub fn build_wol_magic_packet(mac: &str) -> Result<[u8; WOL_PACKET_LEN]> {
    let mac_bytes = parse_mac_bytes(mac)?;
    let mut packet = [0u8; WOL_PACKET_LEN];
    packet[..6].fill(0xFF);
    for i in 0..16 {
        let offset = 6 + i * 6;
        packet[offset..offset + 6].copy_from_slice(&mac_bytes);
    }
    Ok(packet)
}

/// Sends a Wake-on-LAN UDP magic packet on the local network interface.
pub async fn send_wol_magic_packet(
    mac_address: &str,
    broadcast: Option<&str>,
) -> Result<WolDispatchResponse> {
    let norm_mac = normalize_mac_address(mac_address)?;
    let bcast_str = match broadcast.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => normalize_wol_broadcast(raw)?,
        None => DEFAULT_WOL_BROADCAST.to_owned(),
    };
    let bcast_ip: Ipv4Addr = bcast_str
        .parse()
        .context("failed parsing normalized WoL broadcast IPv4")?;
    let packet = build_wol_magic_packet(&norm_mac)?;

    let socket = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0))
        .await
        .context("failed binding local UDP socket for Wake-on-LAN")?;
    socket
        .set_broadcast(true)
        .context("failed enabling SO_BROADCAST on Wake-on-LAN socket")?;
    let target = SocketAddrV4::new(bcast_ip, WOL_UDP_PORT);
    socket
        .send_to(&packet, target)
        .await
        .with_context(|| format!("failed sending Wake-on-LAN magic packet to {target}"))?;

    Ok(WolDispatchResponse {
        ok: true,
        mac_address: norm_mac,
        broadcast: bcast_str,
        relayed_via: None,
        detail: format!("Sent Wake-on-LAN magic packet to {target}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_valid_102_byte_magic_packet() {
        let pkt = build_wol_magic_packet("aa-bb-cc-dd-ee-ff").expect("magic packet");
        assert_eq!(pkt.len(), WOL_PACKET_LEN);
        assert_eq!(&pkt[..6], &[0xFF; 6]);
        for i in 0..16 {
            let start = 6 + i * 6;
            assert_eq!(
                &pkt[start..start + 6],
                &[0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]
            );
        }
    }

    #[test]
    fn rejects_invalid_mac_and_loopback_broadcast() {
        assert!(build_wol_magic_packet("00:00:00:00:00:00").is_err());
        assert!(build_wol_magic_packet("FF:FF:FF:FF:FF:FF").is_err());
        assert!(build_wol_magic_packet("not-a-mac").is_err());
        assert!(normalize_wol_broadcast("127.0.0.1").is_err());
        assert!(normalize_wol_broadcast("224.0.0.1").is_err());
        assert_eq!(
            normalize_wol_broadcast("192.168.1.255").expect("valid"),
            "192.168.1.255"
        );
    }
}
