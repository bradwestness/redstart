use std::net::{IpAddr, Ipv6Addr};

use serde::{Deserialize, Serialize};

const MAX_PAIRING_URI_BYTES: usize = 4096;
const MAX_PAIRING_URL_BYTES: usize = 2048;
const MAX_PAIRING_NAME_BYTES: usize = 256;
const MAX_PAIRING_CWD_BYTES: usize = 1024;
const MAX_PAIRING_TOKEN_BYTES: usize = 1024;
const MAX_PAIRING_HOST_ID_BYTES: usize = 128;

/// Pairing payload encoded in `redstart://connect?...` QR codes and deep links.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingUri {
    pub url: String,
    pub name: Option<String>,
    pub cwd: Option<String>,
    pub token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
}

impl std::fmt::Debug for PairingUri {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairingUri")
            .field("url", &self.url)
            .field("name", &self.name)
            .field("cwd", &self.cwd)
            .field("token", &self.token.as_ref().map(|_| "[REDACTED]"))
            .field("host_id", &self.host_id)
            .finish()
    }
}

impl PairingUri {
    /// Serializes this pairing config as a `redstart://connect?...` URI.
    #[must_use]
    pub fn to_uri_string(&self) -> String {
        let mut params = vec![format!("url={}", percent_encode(&self.url))];
        if let Some(name) = &self.name
            && !name.is_empty()
        {
            params.push(format!("name={}", percent_encode(name)));
        }
        if let Some(cwd) = &self.cwd
            && !cwd.is_empty()
        {
            params.push(format!("cwd={}", percent_encode(cwd)));
        }
        if let Some(token) = &self.token
            && !token.is_empty()
        {
            params.push(format!("token={}", percent_encode(token)));
        }
        if let Some(host_id) = &self.host_id
            && is_valid_host_id(host_id)
        {
            params.push(format!("host_id={}", percent_encode(host_id)));
        }
        format!("redstart://connect?{}", params.join("&"))
    }

    /// Parses a `redstart://connect?...` URI back into a `PairingUri`.
    #[must_use]
    pub fn parse_uri(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.len() > MAX_PAIRING_URI_BYTES {
            return None;
        }
        let without_fragment = trimmed.split('#').next().unwrap_or(trimmed);
        let rest = without_fragment.strip_prefix("redstart://connect?")?;
        let mut url = None;
        let mut name = None;
        let mut cwd = None;
        let mut token = None;
        let mut host_id = None;

        for pair in rest.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = pair.split_once('=')?;
            let decoded = percent_decode(v)?;
            let non_empty = if decoded.is_empty() {
                None
            } else {
                Some(decoded)
            };
            match k {
                "url" => url = non_empty,
                "name" => name = non_empty,
                "cwd" => cwd = non_empty,
                "token" => token = non_empty,
                "host_id" => host_id = non_empty,
                _ => {}
            }
        }

        if let Some(n) = &name
            && (n.len() > MAX_PAIRING_NAME_BYTES || n.chars().any(is_forbidden_text_char))
        {
            return None;
        }
        if let Some(c) = &cwd
            && (c.len() > MAX_PAIRING_CWD_BYTES || c.chars().any(is_forbidden_text_char))
        {
            return None;
        }
        if let Some(t) = &token
            && (t.len() > MAX_PAIRING_TOKEN_BYTES
                || t.chars()
                    .any(|ch| is_forbidden_text_char(ch) || ch.is_ascii_whitespace()))
        {
            return None;
        }
        if let Some(id) = &host_id
            && !is_valid_host_id(id)
        {
            return None;
        }

        let has_token = token.is_some();
        let url = url.filter(|u| validate_pairing_ws_url(u, has_token))?;
        Some(Self {
            url,
            name,
            cwd,
            token,
            host_id,
        })
    }
}

/// Validates a stable server `host_id` token (ASCII identifier, 1..=128 bytes).
#[must_use]
pub fn is_valid_host_id(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= MAX_PAIRING_HOST_ID_BYTES
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_bidi_char(ch: char) -> bool {
    let cp = u32::from(ch);
    cp == 0x061c
        || cp == 0x200e
        || cp == 0x200f
        || (0x202a..=0x202e).contains(&cp)
        || (0x2066..=0x2069).contains(&cp)
}

fn is_forbidden_text_char(ch: char) -> bool {
    ch.is_control() || is_bidi_char(ch)
}

fn is_forbidden_url_char(ch: char) -> bool {
    u32::from(ch) <= 0x20 || is_forbidden_text_char(ch) || ch == '\\'
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Returns `true` if `url` contains a non-empty `token` query parameter (case-insensitive,
/// percent-decoded parameter name).
#[must_use]
pub fn has_embedded_token_query(url: &str) -> bool {
    let Some((_, after_q)) = url.split_once('?') else {
        return false;
    };
    let query = after_q.split('#').next().unwrap_or(after_q);
    query.split('&').any(|pair| {
        if pair.is_empty() {
            return false;
        }
        let (raw_k, raw_v) = pair.split_once('=').unwrap_or((pair, ""));
        let decoded_k = percent_decode(raw_k).unwrap_or_else(|| raw_k.to_owned());
        decoded_k.eq_ignore_ascii_case("token") && !raw_v.is_empty()
    })
}

/// Returns `true` if `url` contains embedded authority userinfo (`@`).
#[must_use]
pub fn has_url_userinfo(url: &str) -> bool {
    let Some((_, after_scheme)) = url.split_once("://") else {
        return false;
    };
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    authority.contains('@')
}

fn validate_pairing_ws_url(url: &str, has_token: bool) -> bool {
    if url.is_empty() || url.len() > MAX_PAIRING_URL_BYTES || url.chars().any(is_forbidden_url_char)
    {
        return false;
    }
    let (is_tls, after_scheme) =
        if url.len() >= 6 && url.as_bytes()[..6].eq_ignore_ascii_case(b"wss://") {
            (true, &url[6..])
        } else if url.len() >= 5 && url.as_bytes()[..5].eq_ignore_ascii_case(b"ws://") {
            (false, &url[5..])
        } else {
            return false;
        };

    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }

    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((h, rest)) = bracketed.split_once(']') else {
            return false;
        };
        if h.parse::<Ipv6Addr>().is_err() {
            return false;
        }
        if rest.is_empty() {
            (h, None)
        } else if let Some(p) = rest.strip_prefix(':') {
            (h, Some(p))
        } else {
            return false;
        }
    } else {
        if authority.contains('[') || authority.contains(']') {
            return false;
        }
        match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };

    if host.is_empty() {
        return false;
    }
    if let Some(p) = port
        && (p.is_empty()
            || !p.bytes().all(|b| b.is_ascii_digit())
            || p.parse::<u16>().ok().is_none_or(|n| n == 0))
    {
        return false;
    }

    is_tls || !(has_token || has_embedded_token_query(after_scheme)) || is_loopback_host(host)
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                if i + 2 >= bytes.len() {
                    return None;
                }
                let hi = hex_val(bytes[i + 1])?;
                let lo = hex_val(bytes[i + 2])?;
                out.push((hi << 4) | lo);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_spoofable_urls_and_invalid_authorities() {
        // Userinfo spoofing
        assert!(
            PairingUri::parse_uri(
                "redstart://connect?url=wss%3A%2F%2Fmy-host.ts.net%40evil.example%2Facp"
            )
            .is_none()
        );
        // Backslash and ASCII space
        assert!(
            PairingUri::parse_uri(
                "redstart://connect?url=wss%3A%2F%2Fmy-host.ts.net%5Cevil.example%2Facp"
            )
            .is_none()
        );
        assert!(
            PairingUri::parse_uri("redstart://connect?url=wss%3A%2F%2Fmy-host.ts.net%20%2Facp")
                .is_none()
        );
        // Empty host and malformed ports/IPv6
        assert!(PairingUri::parse_uri("redstart://connect?url=wss%3A%2F%2F%2Facp").is_none());
        assert!(
            PairingUri::parse_uri("redstart://connect?url=wss%3A%2F%2F%3A8080%2Facp").is_none()
        );
        assert!(
            PairingUri::parse_uri("redstart://connect?url=wss%3A%2F%2Fhost.ts.net%3A0%2Facp")
                .is_none()
        );
        assert!(
            PairingUri::parse_uri("redstart://connect?url=wss%3A%2F%2Fhost.ts.net%3A99999%2Facp")
                .is_none()
        );
        assert!(
            PairingUri::parse_uri("redstart://connect?url=wss%3A%2F%2Fhost.ts.net%3Aabc%2Facp")
                .is_none()
        );
        assert!(
            PairingUri::parse_uri("redstart://connect?url=wss%3A%2F%2F%5Bnot-ipv6%5D%2Facp")
                .is_none()
        );
        assert!(
            PairingUri::parse_uri("redstart://connect?url=wss%3A%2F%2F%5B%3A%3A1%2Facp").is_none()
        );
    }

    #[test]
    fn rejects_bidi_and_control_characters_in_all_fields() {
        // BiDi RLO (U+202E) in url, name, cwd, token
        assert!(
            PairingUri::parse_uri("redstart://connect?url=wss%3A%2F%2Fhost.ts.net%2F%E2%80%AEacp")
                .is_none()
        );
        assert!(
            PairingUri::parse_uri(
                "redstart://connect?url=wss%3A%2F%2Fhost.ts.net%2Facp&name=box%E2%80%AE"
            )
            .is_none()
        );
        assert!(
            PairingUri::parse_uri(
                "redstart://connect?url=wss%3A%2F%2Fhost.ts.net%2Facp&cwd=%2Frepo%E2%81%A6"
            )
            .is_none()
        );
        assert!(
            PairingUri::parse_uri(
                "redstart://connect?url=wss%3A%2F%2Fhost.ts.net%2Facp&token=tok%E2%80%8F"
            )
            .is_none()
        );
        // Control chars and spaces in token
        assert!(
            PairingUri::parse_uri(
                "redstart://connect?url=wss%3A%2F%2Fhost.ts.net%2Facp&name=box%0A"
            )
            .is_none()
        );
        assert!(
            PairingUri::parse_uri(
                "redstart://connect?url=wss%3A%2F%2Fhost.ts.net%2Facp&token=bad%20token"
            )
            .is_none()
        );
    }

    #[test]
    fn enforces_tls_for_non_loopback_ws_with_token_and_bounds_lengths() {
        // Non-loopback ws:// + token param or embedded ?token= query param must be rejected.
        assert!(
            PairingUri::parse_uri(
                "redstart://connect?url=ws%3A%2F%2F10.0.0.5%3A9123%2Facp&token=secret"
            )
            .is_none()
        );
        assert!(
            PairingUri::parse_uri(
                "redstart://connect?url=ws%3A%2F%2F10.0.0.5%3A9123%2Facp%3Ftoken%3Dsecret"
            )
            .is_none()
        );
        // Loopback ws:// with token is allowed.
        assert!(
            PairingUri::parse_uri(
                "redstart://connect?url=ws%3A%2F%2F127.0.0.1%3A9123%2Facp&token=secret"
            )
            .is_some()
        );
        assert!(
            PairingUri::parse_uri(
                "redstart://connect?url=ws%3A%2F%2F%5B%3A%3A1%5D%3A9123%2Facp&token=secret"
            )
            .is_some()
        );
        assert!(
            PairingUri::parse_uri(
                "redstart://connect?url=ws%3A%2F%2Flocalhost%3A9123%2Facp&token=secret"
            )
            .is_some()
        );
        // Valid IPv6 wss:// with token is allowed.
        assert!(
            PairingUri::parse_uri(
                "redstart://connect?url=wss%3A%2F%2F%5Bfd7a%3A115c%3Aa1e0%3A%3A1%5D%3A9123%2Facp&token=secret"
            )
            .is_some()
        );
        // Oversized inputs are rejected.
        let huge_name = "a".repeat(MAX_PAIRING_NAME_BYTES + 1);
        assert!(
            PairingUri::parse_uri(&format!(
                "redstart://connect?url=wss%3A%2F%2Fhost.ts.net%2Facp&name={huge_name}"
            ))
            .is_none()
        );
        let huge_raw = format!(
            "redstart://connect?url=wss%3A%2F%2Fhost.ts.net%2Facp&extra={}",
            "x".repeat(MAX_PAIRING_URI_BYTES)
        );
        assert!(PairingUri::parse_uri(&huge_raw).is_none());
    }

    #[test]
    fn round_trips_and_validates_host_id() {
        let uri = PairingUri {
            url: "wss://box.tail123.ts.net:8444/acp".to_owned(),
            name: Some("workstation".to_owned()),
            cwd: Some("/home/dev".to_owned()),
            token: Some("tok-abc".to_owned()),
            host_id: Some("rs-12345678-abcd-4ef0-9123-456789abcdef".to_owned()),
        };
        let encoded = uri.to_uri_string();
        assert!(encoded.contains("&host_id=rs-12345678-abcd-4ef0-9123-456789abcdef"));
        assert_eq!(PairingUri::parse_uri(&encoded), Some(uri));

        // Rejects invalid host_id (control chars, spaces, slashes, oversized)
        assert!(
            PairingUri::parse_uri(
                "redstart://connect?url=wss%3A%2F%2Fbox.ts.net%2Facp&host_id=bad%20id"
            )
            .is_none()
        );
        assert!(
            PairingUri::parse_uri(
                "redstart://connect?url=wss%3A%2F%2Fbox.ts.net%2Facp&host_id=bad%2Fid"
            )
            .is_none()
        );
    }
}
