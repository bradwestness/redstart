use serde::{Deserialize, Serialize};

/// Pairing payload encoded in `redstart://connect?...` QR codes and deep links.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingUri {
    pub url: String,
    pub name: Option<String>,
    pub cwd: Option<String>,
    pub token: Option<String>,
}

impl std::fmt::Debug for PairingUri {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairingUri")
            .field("url", &self.url)
            .field("name", &self.name)
            .field("cwd", &self.cwd)
            .field("token", &self.token.as_ref().map(|_| "[REDACTED]"))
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
        format!("redstart://connect?{}", params.join("&"))
    }

    /// Parses a `redstart://connect?...` URI back into a `PairingUri`.
    #[must_use]
    pub fn parse_uri(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let without_fragment = trimmed.split('#').next().unwrap_or(trimmed);
        let rest = without_fragment.strip_prefix("redstart://connect?")?;
        let mut url = None;
        let mut name = None;
        let mut cwd = None;
        let mut token = None;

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
                _ => {}
            }
        }

        let url = url.filter(|u| {
            let lower = u.to_ascii_lowercase();
            (lower.starts_with("wss://") || lower.starts_with("ws://"))
                && !u.chars().any(char::is_control)
        })?;
        Some(Self {
            url,
            name,
            cwd,
            token,
        })
    }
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
