//! Pure-Rust Google Cast v2 wire-format protobuf codec (`CastMessage`) and `cast://` URL parser.
//!
//! Implements the compact 6-field `extensions.api.cast_channel.CastMessage` proto2 schema without
//! external protobuf/prost codegen dependencies, framed with a 4-byte big-endian length prefix.

use std::net::{IpAddr, Ipv4Addr};

use anyhow::{Context, Result, bail};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Default TCP/TLS port for Google Home / Nest / Chromecast LAN receivers.
pub const DEFAULT_CAST_PORT: u16 = 8009;
/// Maximum accepted incoming Cast v2 frame payload size (256 KiB).
pub const MAX_CAST_FRAME_BYTES: usize = 256 * 1024;

pub const NS_CONNECTION: &str = "urn:x-cast:com.google.cast.tp.connection";
pub const NS_HEARTBEAT: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
pub const NS_RECEIVER: &str = "urn:x-cast:com.google.cast.receiver";
pub const NS_MEDIA: &str = "urn:x-cast:com.google.cast.media";
pub const DEFAULT_MEDIA_RECEIVER_APP_ID: &str = "CC1AD845";

/// Decoded Google Cast v2 UTF-8 JSON protocol message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CastMessage {
    pub source_id: String,
    pub destination_id: String,
    pub namespace: String,
    pub payload_utf8: String,
}

impl CastMessage {
    /// Creates a new UTF-8 JSON Cast v2 message.
    #[must_use]
    pub fn new(
        source_id: impl Into<String>,
        destination_id: impl Into<String>,
        namespace: impl Into<String>,
        payload_utf8: impl Into<String>,
    ) -> Self {
        Self {
            source_id: source_id.into(),
            destination_id: destination_id.into(),
            namespace: namespace.into(),
            payload_utf8: payload_utf8.into(),
        }
    }
}

/// Returns `true` if `ip` is a safe RFC1918 / ULA LAN target for Cast v2 (never public internet,
/// cloud metadata `169.254/16`, unspecified, or multicast; loopback allowed only when
/// `allow_loopback` is true for unit tests).
#[must_use]
pub fn is_allowed_cast_ip(ip: IpAddr, allow_loopback: bool) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            if v4.is_unspecified() || v4.is_broadcast() || v4.is_multicast() || v4.is_link_local() {
                return false;
            }
            if v4.is_loopback() {
                return allow_loopback;
            }
            v4.is_private() || is_tailscale_cgnat(v4)
        }
        IpAddr::V6(v6) => {
            if v6.is_unspecified() || v6.is_multicast() || v6.is_unicast_link_local() {
                return false;
            }
            if v6.is_loopback() {
                return allow_loopback;
            }
            (v6.segments()[0] & 0xfe00) == 0xfc00
        }
    }
}

fn is_tailscale_cgnat(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    o[0] == 100 && (64..=127).contains(&o[1])
}

/// Parses and validates a `cast://<ip>[:<port>]` smart speaker URL.
pub fn parse_cast_url(raw: &str) -> Result<(IpAddr, u16)> {
    parse_cast_url_with_policy(raw, cfg!(test))
}

pub(crate) fn parse_cast_url_with_policy(raw: &str, allow_loopback: bool) -> Result<(IpAddr, u16)> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("cast://")
        .ok_or_else(|| anyhow::anyhow!("Cast speaker URL must start with cast://"))?;
    if rest.is_empty()
        || rest.contains('/')
        || rest.contains('?')
        || rest.contains('#')
        || rest.contains('@')
    {
        bail!("Cast speaker URL must be cast://<lan-ip>[:<port>] without path, query, or userinfo");
    }

    let (host_str, port) = if let Some(bracket_rest) = rest.strip_prefix('[') {
        let (ip_part, after) = bracket_rest
            .split_once(']')
            .ok_or_else(|| anyhow::anyhow!("invalid IPv6 host in Cast URL"))?;
        let port = if after.is_empty() {
            DEFAULT_CAST_PORT
        } else if let Some(p_str) = after.strip_prefix(':') {
            parse_port(p_str)?
        } else {
            bail!("invalid port suffix in Cast URL");
        };
        (ip_part, port)
    } else if let Some((ip_part, p_str)) = rest.rsplit_once(':') {
        (ip_part, parse_port(p_str)?)
    } else {
        (rest, DEFAULT_CAST_PORT)
    };

    let ip: IpAddr = host_str.parse().with_context(|| {
        format!("Cast speaker host `{host_str}` must be a literal LAN IP address")
    })?;
    if !is_allowed_cast_ip(ip, allow_loopback) {
        bail!("Cast speaker IP `{ip}` must be a private LAN IP address");
    }
    Ok((ip, port))
}

fn parse_port(raw: &str) -> Result<u16> {
    let port: u16 = raw
        .parse()
        .with_context(|| format!("invalid Cast speaker port `{raw}`"))?;
    if port == 0 {
        bail!("Cast speaker port must be 1..=65535");
    }
    Ok(port)
}

fn encode_varint(mut val: u64, out: &mut Vec<u8>) {
    while val >= 0x80 {
        #[allow(clippy::cast_possible_truncation)]
        out.push(((val as u8) & 0x7f) | 0x80);
        val >>= 7;
    }
    #[allow(clippy::cast_possible_truncation)]
    out.push(val as u8);
}

fn encode_string_field(field_num: u8, s: &str, out: &mut Vec<u8>) {
    out.push((field_num << 3) | 2);
    encode_varint(s.len() as u64, out);
    out.extend_from_slice(s.as_bytes());
}

/// Encodes a [`CastMessage`] into protobuf wire bytes (`protocol_version=0`, `payload_type=STRING`).
#[must_use]
pub fn encode_cast_message(msg: &CastMessage) -> Vec<u8> {
    let mut out = Vec::with_capacity(
        16 + msg.source_id.len()
            + msg.destination_id.len()
            + msg.namespace.len()
            + msg.payload_utf8.len(),
    );
    // field 1: protocol_version = 0 (CASTV2_1_0)
    out.push(1 << 3);
    out.push(0);
    // field 2..4: source_id, destination_id, namespace
    encode_string_field(2, &msg.source_id, &mut out);
    encode_string_field(3, &msg.destination_id, &mut out);
    encode_string_field(4, &msg.namespace, &mut out);
    // field 5: payload_type = 0 (STRING)
    out.push(5 << 3);
    out.push(0);
    // field 6: payload_utf8
    encode_string_field(6, &msg.payload_utf8, &mut out);
    out
}

fn decode_varint(buf: &[u8], pos: &mut usize) -> Result<u64> {
    let mut result: u64 = 0;
    let mut shift = 0_u32;
    while *pos < buf.len() {
        let byte = buf[*pos];
        *pos += 1;
        result |= u64::from(byte & 0x7f) << shift;
        if (byte & 0x80) == 0 {
            return Ok(result);
        }
        shift += 7;
        if shift >= 64 {
            bail!("malformed Cast protobuf varint");
        }
    }
    bail!("truncated Cast protobuf varint")
}

fn read_len_delimited<'a>(buf: &'a [u8], pos: &mut usize) -> Result<&'a [u8]> {
    let len = usize::try_from(decode_varint(buf, pos)?).context("Cast field length overflow")?;
    let end = pos
        .checked_add(len)
        .filter(|&e| e <= buf.len())
        .ok_or_else(|| anyhow::anyhow!("truncated Cast protobuf length-delimited field"))?;
    let slice = &buf[*pos..end];
    *pos = end;
    Ok(slice)
}

/// Decodes protobuf wire bytes into a [`CastMessage`].
pub fn decode_cast_message(buf: &[u8]) -> Result<CastMessage> {
    let mut pos = 0;
    let mut source_id = String::new();
    let mut destination_id = String::new();
    let mut namespace = String::new();
    let mut payload_utf8 = String::new();

    while pos < buf.len() {
        let tag = decode_varint(buf, &mut pos)?;
        let field_num = tag >> 3;
        let wire_type = tag & 0x07;
        match (field_num, wire_type) {
            (_, 0) => {
                let _ = decode_varint(buf, &mut pos)?;
            }
            (2, 2) => {
                source_id =
                    String::from_utf8_lossy(read_len_delimited(buf, &mut pos)?).into_owned();
            }
            (3, 2) => {
                destination_id =
                    String::from_utf8_lossy(read_len_delimited(buf, &mut pos)?).into_owned();
            }
            (4, 2) => {
                namespace =
                    String::from_utf8_lossy(read_len_delimited(buf, &mut pos)?).into_owned();
            }
            (6, 2) => {
                payload_utf8 =
                    String::from_utf8_lossy(read_len_delimited(buf, &mut pos)?).into_owned();
            }
            (_, 1) => {
                pos = pos
                    .checked_add(8)
                    .filter(|&e| e <= buf.len())
                    .ok_or_else(|| anyhow::anyhow!("truncated Cast fixed64 field"))?;
            }
            (_, 2) => {
                let _ = read_len_delimited(buf, &mut pos)?;
            }
            (_, 5) => {
                pos = pos
                    .checked_add(4)
                    .filter(|&e| e <= buf.len())
                    .ok_or_else(|| anyhow::anyhow!("truncated Cast fixed32 field"))?;
            }
            _ => bail!("unsupported Cast protobuf wire type {wire_type}"),
        }
    }

    Ok(CastMessage {
        source_id,
        destination_id,
        namespace,
        payload_utf8,
    })
}

/// Writes a 4-byte length-prefixed Cast v2 frame to `writer`.
pub async fn write_cast_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    msg: &CastMessage,
) -> Result<()> {
    let encoded = encode_cast_message(msg);
    let len = u32::try_from(encoded.len()).context("Cast message too large")?;
    writer.write_all(&len.to_be_bytes()).await?;
    writer.write_all(&encoded).await?;
    writer.flush().await?;
    Ok(())
}

/// Reads a single 4-byte length-prefixed Cast v2 frame from `reader`.
pub async fn read_cast_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<CastMessage> {
    let mut len_buf = [0_u8; 4];
    reader.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_CAST_FRAME_BYTES {
        bail!("invalid Cast frame length {len}");
    }
    let mut payload = vec![0_u8; len];
    reader.read_exact(&mut payload).await?;
    decode_cast_message(&payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cast_message_round_trips_protobuf_wire_format() {
        let msg = CastMessage::new(
            "sender-0",
            "receiver-0",
            NS_RECEIVER,
            r#"{"type":"LAUNCH","appId":"CC1AD845","requestId":1}"#,
        );
        let bytes = encode_cast_message(&msg);
        let decoded = decode_cast_message(&bytes).expect("decode CastMessage");
        assert_eq!(decoded, msg);
    }

    #[test]
    fn parse_cast_url_validates_lan_ips_and_blocks_public_or_metadata() {
        assert_eq!(
            parse_cast_url_with_policy("cast://192.168.1.42", false).unwrap(),
            (IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42)), 8009)
        );
        assert_eq!(
            parse_cast_url_with_policy("cast://10.0.0.12:8010", false).unwrap(),
            (IpAddr::V4(Ipv4Addr::new(10, 0, 0, 12)), 8010)
        );
        assert!(parse_cast_url_with_policy("cast://8.8.8.8:8009", false).is_err());
        assert!(parse_cast_url_with_policy("cast://169.254.169.254:8009", false).is_err());
        assert!(parse_cast_url_with_policy("cast://127.0.0.1:8009", false).is_err());
        assert!(parse_cast_url_with_policy("cast://127.0.0.1:8009", true).is_ok());
        assert!(parse_cast_url_with_policy("cast://192.168.1.42/path", false).is_err());
        assert!(parse_cast_url_with_policy("http://192.168.1.42:8009", false).is_err());
    }
}
