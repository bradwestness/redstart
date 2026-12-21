//! Wire types, frame encoding, dimension clamping, URL security checks, and command sanitization
//! for Redstart's end-to-end encrypted, agent-blind PTY passthrough (`/ws/pty`).

use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroize;

use crate::pty_status::{
    PtyProgramStatus, decode_program_status_payload, encode_program_status_payload,
    is_unsafe_terminal_char,
};

/// Wire protocol version for `/ws/pty` handshakes.
pub const PTY_PROTOCOL_VERSION: u8 = 1;
/// Maximum plaintext bytes inside a single encrypted PTY frame (64 KiB).
pub const MAX_PTY_PLAINTEXT_BYTES: usize = 64 * 1024;
/// Maximum encrypted wire frame size: 8-byte seq + 64 KiB plaintext + 16-byte GCM tag.
pub const MAX_PTY_WIRE_FRAME_BYTES: usize = 8 + MAX_PTY_PLAINTEXT_BYTES + 16;
/// Maximum character count allowed in a sanitized `suggest_terminal_command` payload.
pub const MAX_SUGGESTED_COMMAND_CHARS: usize = 2048;

/// Allowed terminal column bounds.
pub const PTY_MIN_COLS: u16 = 10;
pub const PTY_MAX_COLS: u16 = 500;
/// Allowed terminal row bounds.
pub const PTY_MIN_ROWS: u16 = 4;
pub const PTY_MAX_ROWS: u16 = 200;

const TAG_DATA: u8 = 0x01;
const TAG_RESIZE: u8 = 0x02;
const TAG_EXIT: u8 = 0x03;
const TAG_KEEPALIVE: u8 = 0x04;
const TAG_ACTIVITY: u8 = 0x05;
const TAG_SESSION_TOKEN: u8 = 0x06;
const TAG_CLOSE: u8 = 0x07;
const TAG_PROGRAM_STATUS: u8 = 0x08;
const MAX_PTY_ACTIVITY_NAME_CHARS: usize = 64;
const MAX_PTY_SESSION_ID_BYTES: usize = 128;
const MAX_PTY_RESUME_TOKEN_BYTES: usize = 256;

/// Errors produced by `/ws/pty` cryptographic handshake or AEAD framing.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PtyCryptoError {
    #[error("OS CSPRNG failure")]
    RandomFailure,
    #[error("unsupported PTY protocol version: {0}")]
    UnsupportedVersion(u8),
    #[error("invalid base64 encoding in handshake")]
    InvalidBase64,
    #[error("invalid P-256 public key")]
    InvalidPublicKey,
    #[error("invalid handshake salt length (expected 32 bytes)")]
    InvalidSaltLength,
    #[error("HKDF key derivation failed")]
    KeyDerivationFailed,
    #[error("PTY frame exceeds size limit")]
    FrameTooLarge,
    #[error("PTY frame too short")]
    FrameTooShort,
    #[error("PTY sequence number overflow")]
    SequenceOverflow,
    #[error("PTY sequence mismatch (expected {expected}, got {got})")]
    SequenceMismatch { expected: u64, got: u64 },
    #[error("PTY AEAD encryption failed")]
    EncryptFailed,
    #[error("PTY AEAD authentication failed")]
    DecryptFailed,
    #[error("invalid PTY plaintext frame")]
    InvalidPlaintextFrame,
}

/// Client-to-server handshake message sent as the first JSON text frame on `/ws/pty`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtyClientHello {
    #[serde(rename = "type")]
    pub msg_type: String,
    pub v: u8,
    pub pub_key: String,
    pub salt: String,
    pub cols: u16,
    pub rows: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Optional server-issued PTY session ID when resuming a detached shell after a network drop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_session_id: Option<String>,
    /// Single-use server-issued resume token matching `resume_session_id` (rotated on resume).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_token: Option<String>,
    /// Optional human-chosen tab label when creating a new persistent PTY tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// When `true`, the PTY tab remains alive across disconnects until explicitly closed or host restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persistent: Option<bool>,
}

impl std::fmt::Debug for PtyClientHello {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PtyClientHello")
            .field("msg_type", &self.msg_type)
            .field("v", &self.v)
            .field("cols", &self.cols)
            .field("rows", &self.rows)
            .field("has_resume", &self.resume_token.is_some())
            .finish_non_exhaustive()
    }
}

impl Drop for PtyClientHello {
    fn drop(&mut self) {
        if let Some(ref mut sid) = self.resume_session_id {
            sid.zeroize();
        }
        if let Some(ref mut tok) = self.resume_token {
            tok.zeroize();
        }
    }
}

/// Server-to-client handshake reply sent as the only server JSON text frame before binary AEAD.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtyServerHello {
    #[serde(rename = "type")]
    pub msg_type: String,
    pub v: u8,
    pub pub_key: String,
    pub salt: String,
    pub shell: String,
    pub cwd: String,
    pub fingerprint: String,
    /// `true` when this connection re-attached to an existing detached PTY session.
    #[serde(default)]
    pub resumed: bool,
    /// Server-enforced detach grace window in seconds for unexpected disconnects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grace_secs: Option<u64>,
    /// Stable host-assigned PTY tab identifier (for tab strip tracking; never a secret).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// User-visible label of the attached PTY tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// `true` when this PTY tab persists across disconnects until explicitly closed or host restart.
    #[serde(default)]
    pub persistent: bool,
}

/// Decrypted application-layer PTY frame carried inside each AES-256-GCM message.
#[derive(Clone, PartialEq, Eq)]
pub enum PtyFrame {
    /// Raw terminal stdin (client -> server) or stdout (server -> client) bytes.
    Data(Vec<u8>),
    /// Terminal dimensions update (client -> server).
    Resize { cols: u16, rows: u16 },
    /// Process exit status notification (server -> client).
    Exit { code: i32 },
    /// Encrypted keepalive heartbeat.
    Keepalive,
    /// Foreground process activity update (server -> client): `None` when idle at shell prompt,
    /// `Some(name)` with the short binary basename (never arguments) when a foreground job runs.
    Activity { process: Option<String> },
    /// Encrypted session resume credentials (server -> client), issued on initial connect and
    /// rotated on every successful reconnect. Never persisted to disk.
    SessionToken {
        session_id: String,
        resume_token: String,
    },
    /// Explicit user-initiated close (client -> server). Tells the server to terminate the shell
    /// immediately rather than holding it in the detached grace window.
    Close,
    /// In-memory OSC 7501 program status update (server -> client).
    ProgramStatus {
        status: Option<PtyProgramStatus>,
        detail: Option<String>,
    },
}

impl std::fmt::Debug for PtyFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Data(b) => write!(f, "PtyFrame::Data([{} bytes redacted])", b.len()),
            Self::Resize { cols, rows } => write!(f, "PtyFrame::Resize({cols}x{rows})"),
            Self::Exit { code } => write!(f, "PtyFrame::Exit({code})"),
            Self::Keepalive => f.write_str("PtyFrame::Keepalive"),
            Self::Activity { process } => write!(f, "PtyFrame::Activity({process:?})"),
            Self::SessionToken { .. } => f.write_str("PtyFrame::SessionToken([redacted])"),
            Self::Close => f.write_str("PtyFrame::Close"),
            Self::ProgramStatus { status, .. } => {
                write!(f, "PtyFrame::ProgramStatus({status:?})")
            }
        }
    }
}

impl Drop for PtyFrame {
    fn drop(&mut self) {
        match self {
            Self::Data(bytes) => bytes.zeroize(),
            Self::SessionToken {
                session_id,
                resume_token,
            } => {
                session_id.zeroize();
                resume_token.zeroize();
            }
            Self::Resize { .. }
            | Self::Exit { .. }
            | Self::Keepalive
            | Self::Activity { .. }
            | Self::Close
            | Self::ProgramStatus { .. } => {}
        }
    }
}

impl PtyFrame {
    /// Encodes a plaintext PTY frame for AEAD sealing.
    pub fn encode(&self) -> Result<Vec<u8>, PtyCryptoError> {
        let mut out = match self {
            Self::Data(bytes) => {
                if bytes.len() + 1 > MAX_PTY_PLAINTEXT_BYTES {
                    return Err(PtyCryptoError::FrameTooLarge);
                }
                let mut buf = Vec::with_capacity(bytes.len() + 1);
                buf.push(TAG_DATA);
                buf.extend_from_slice(bytes);
                buf
            }
            Self::Resize { cols, rows } => {
                let (c, r) = clamp_pty_dimensions(*cols, *rows);
                let mut buf = Vec::with_capacity(5);
                buf.push(TAG_RESIZE);
                buf.extend_from_slice(&c.to_be_bytes());
                buf.extend_from_slice(&r.to_be_bytes());
                buf
            }
            Self::Exit { code } => {
                let mut buf = Vec::with_capacity(5);
                buf.push(TAG_EXIT);
                buf.extend_from_slice(&code.to_be_bytes());
                buf
            }
            Self::Keepalive => vec![TAG_KEEPALIVE],
            Self::Activity { process } => {
                let clean = process
                    .as_deref()
                    .map(|raw| {
                        raw.trim()
                            .chars()
                            .filter(|ch| !ch.is_control())
                            .take(MAX_PTY_ACTIVITY_NAME_CHARS)
                            .collect::<String>()
                    })
                    .filter(|s| !s.is_empty());
                let mut buf = Vec::with_capacity(1 + clean.as_ref().map_or(0, String::len));
                buf.push(TAG_ACTIVITY);
                if let Some(name) = clean {
                    buf.extend_from_slice(name.as_bytes());
                }
                buf
            }
            Self::SessionToken {
                session_id,
                resume_token,
            } => {
                let sid_bytes = session_id.as_bytes();
                let tok_bytes = resume_token.as_bytes();
                if sid_bytes.is_empty()
                    || sid_bytes.len() > MAX_PTY_SESSION_ID_BYTES
                    || tok_bytes.is_empty()
                    || tok_bytes.len() > MAX_PTY_RESUME_TOKEN_BYTES
                    || session_id.chars().any(char::is_control)
                    || resume_token.chars().any(char::is_control)
                {
                    return Err(PtyCryptoError::InvalidPlaintextFrame);
                }
                let sid_len = u16::try_from(sid_bytes.len())
                    .map_err(|_| PtyCryptoError::InvalidPlaintextFrame)?;
                let mut buf = Vec::with_capacity(3 + sid_bytes.len() + tok_bytes.len());
                buf.push(TAG_SESSION_TOKEN);
                buf.extend_from_slice(&sid_len.to_be_bytes());
                buf.extend_from_slice(sid_bytes);
                buf.extend_from_slice(tok_bytes);
                buf
            }
            Self::Close => vec![TAG_CLOSE],
            Self::ProgramStatus { status, detail } => {
                let payload = encode_program_status_payload(*status, detail.as_deref());
                let mut buf = Vec::with_capacity(1 + payload.len());
                buf.push(TAG_PROGRAM_STATUS);
                buf.extend_from_slice(&payload);
                buf
            }
        };
        if out.len() > MAX_PTY_PLAINTEXT_BYTES {
            out.zeroize();
            return Err(PtyCryptoError::FrameTooLarge);
        }
        Ok(out)
    }

    /// Decodes a decrypted plaintext PTY frame.
    pub fn decode(bytes: &[u8]) -> Result<Self, PtyCryptoError> {
        let (&tag, rest) = bytes
            .split_first()
            .ok_or(PtyCryptoError::InvalidPlaintextFrame)?;
        match tag {
            TAG_DATA => Ok(Self::Data(rest.to_vec())),
            TAG_RESIZE => {
                if rest.len() != 4 {
                    return Err(PtyCryptoError::InvalidPlaintextFrame);
                }
                let cols = u16::from_be_bytes([rest[0], rest[1]]);
                let rows = u16::from_be_bytes([rest[2], rest[3]]);
                let (cols, rows) = clamp_pty_dimensions(cols, rows);
                Ok(Self::Resize { cols, rows })
            }
            TAG_EXIT => {
                if rest.len() != 4 {
                    return Err(PtyCryptoError::InvalidPlaintextFrame);
                }
                let code = i32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]);
                Ok(Self::Exit { code })
            }
            TAG_KEEPALIVE => {
                if !rest.is_empty() {
                    return Err(PtyCryptoError::InvalidPlaintextFrame);
                }
                Ok(Self::Keepalive)
            }
            TAG_ACTIVITY => {
                if rest.is_empty() {
                    return Ok(Self::Activity { process: None });
                }
                let raw =
                    std::str::from_utf8(rest).map_err(|_| PtyCryptoError::InvalidPlaintextFrame)?;
                let clean: String = raw
                    .trim()
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .take(MAX_PTY_ACTIVITY_NAME_CHARS)
                    .collect();
                Ok(Self::Activity {
                    process: (!clean.is_empty()).then_some(clean),
                })
            }
            TAG_SESSION_TOKEN => {
                if rest.len() < 3 {
                    return Err(PtyCryptoError::InvalidPlaintextFrame);
                }
                let sid_len = usize::from(u16::from_be_bytes([rest[0], rest[1]]));
                let payload = &rest[2..];
                if sid_len == 0
                    || sid_len > MAX_PTY_SESSION_ID_BYTES
                    || payload.len() <= sid_len
                    || payload.len() - sid_len > MAX_PTY_RESUME_TOKEN_BYTES
                {
                    return Err(PtyCryptoError::InvalidPlaintextFrame);
                }
                let sid_raw = std::str::from_utf8(&payload[..sid_len])
                    .map_err(|_| PtyCryptoError::InvalidPlaintextFrame)?;
                let tok_raw = std::str::from_utf8(&payload[sid_len..])
                    .map_err(|_| PtyCryptoError::InvalidPlaintextFrame)?;
                if sid_raw.chars().any(char::is_control) || tok_raw.chars().any(char::is_control) {
                    return Err(PtyCryptoError::InvalidPlaintextFrame);
                }
                Ok(Self::SessionToken {
                    session_id: sid_raw.to_owned(),
                    resume_token: tok_raw.to_owned(),
                })
            }
            TAG_CLOSE => {
                if !rest.is_empty() {
                    return Err(PtyCryptoError::InvalidPlaintextFrame);
                }
                Ok(Self::Close)
            }
            TAG_PROGRAM_STATUS => {
                let (status, detail) = decode_program_status_payload(rest)
                    .ok_or(PtyCryptoError::InvalidPlaintextFrame)?;
                Ok(Self::ProgramStatus { status, detail })
            }
            _ => Err(PtyCryptoError::InvalidPlaintextFrame),
        }
    }
}

/// Clamps terminal `(cols, rows)` into safe bounds.
#[must_use]
pub const fn clamp_pty_dimensions(cols: u16, rows: u16) -> (u16, u16) {
    let c = if cols < PTY_MIN_COLS {
        PTY_MIN_COLS
    } else if cols > PTY_MAX_COLS {
        PTY_MAX_COLS
    } else {
        cols
    };
    let r = if rows < PTY_MIN_ROWS {
        PTY_MIN_ROWS
    } else if rows > PTY_MAX_ROWS {
        PTY_MAX_ROWS
    } else {
        rows
    };
    (c, r)
}

/// Sanitizes an agent-suggested terminal command for one-way human review.
///
/// Strips all ASCII C0 controls (`0x00..=0x1F`, `0x7F` including CR/LF/ESC), C1 controls
/// (`U+0080..=U+009F`), Unicode line/paragraph separators, and bidirectional override/isolate
/// controls so an agent can never smuggle newlines (auto-execution), escape sequences, or
/// visually deceptive bidi text.
#[must_use]
pub fn sanitize_terminal_command(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|&ch| !is_unsafe_terminal_char(ch))
        .take(MAX_SUGGESTED_COMMAND_CHARS)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Returns `true` strictly when an HTTP `Host` / URL authority is a valid loopback host
/// (`localhost`, valid IPv4 loopback `127.0.0.0/8`, or bracketed IPv6 loopback `[::1]`),
/// optionally followed by `:<valid u16 port>`. Rejects `127.evil.com`, `[::1]evil`, and userinfo.
#[must_use]
pub fn is_strict_loopback_authority(raw_authority: &str) -> bool {
    let trimmed = raw_authority.trim();
    if trimmed.is_empty() || trimmed.contains('@') || trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    if let Some(bracketed) = trimmed.strip_prefix('[') {
        let Some((ipv6_str, remainder)) = bracketed.split_once(']') else {
            return false;
        };
        if !remainder.is_empty() {
            let Some(port_str) = remainder.strip_prefix(':') else {
                return false;
            };
            if port_str.parse::<u16>().is_err() {
                return false;
            }
        }
        return ipv6_str
            .parse::<std::net::Ipv6Addr>()
            .is_ok_and(|ip| ip.is_loopback());
    }
    let (host, port_opt) = match trimmed.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (trimmed, None),
    };
    if let Some(port_str) = port_opt
        && port_str.parse::<u16>().is_err()
    {
        return false;
    }
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<std::net::Ipv4Addr>()
        .is_ok_and(|ip| ip.is_loopback())
}

/// Returns `true` when a WebSocket/HTTP host URL satisfies the Private Shell secure-transport
/// requirement: encrypted `wss://`/`https://` OR strict local loopback (`localhost`, `127.0.0.0/8`, `[::1]`).
#[must_use]
pub fn is_secure_pty_url(raw_url: &str) -> bool {
    let trimmed = raw_url.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("wss://") || lower.starts_with("https://") {
        return true;
    }
    let Some(rest) = lower
        .strip_prefix("ws://")
        .or_else(|| lower.strip_prefix("http://"))
    else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    is_strict_loopback_authority(authority)
}
