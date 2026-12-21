//! Shared OSC 7501 program status types, parser, tab metadata summaries, and label sanitization
//! for Redstart's agent-blind, RAM-only multi-tab Private Shell.

use serde::{Deserialize, Serialize};

/// Maximum characters retained in a user-assigned Private Shell tab label.
pub const MAX_PTY_TAB_LABEL_CHARS: usize = 48;
/// Maximum characters retained in an optional OSC 7501 status detail string.
pub const MAX_PTY_STATUS_DETAIL_CHARS: usize = 80;

/// Semantic program status reported in-band by terminal applications via OSC 7501.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PtyProgramStatus {
    Working,
    Idle,
    NeedsInput,
    Done,
    Error,
}

impl PtyProgramStatus {
    /// Canonical lowercase wire string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Idle => "idle",
            Self::NeedsInput => "needs_input",
            Self::Done => "done",
            Self::Error => "error",
        }
    }

    /// Parses a case-insensitive OSC 7501 status token.
    #[must_use]
    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "working" | "running" | "busy" => Some(Self::Working),
            "idle" | "ready" => Some(Self::Idle),
            "needs_input" | "needs-input" | "waiting" | "input" | "attention" => {
                Some(Self::NeedsInput)
            }
            "done" | "complete" | "completed" | "success" => Some(Self::Done),
            "error" | "failed" | "fail" => Some(Self::Error),
            _ => None,
        }
    }

    /// Compact 1-byte binary wire code used inside encrypted `PtyFrame::ProgramStatus`.
    #[must_use]
    pub const fn to_wire_code(self) -> u8 {
        match self {
            Self::Working => 1,
            Self::Idle => 2,
            Self::NeedsInput => 3,
            Self::Done => 4,
            Self::Error => 5,
        }
    }

    /// Decodes a binary wire code back into [`Self`].
    #[must_use]
    pub const fn from_wire_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Working),
            2 => Some(Self::Idle),
            3 => Some(Self::NeedsInput),
            4 => Some(Self::Done),
            5 => Some(Self::Error),
            _ => None,
        }
    }

    /// Returns `true` when this status warrants surfacing an attention indicator to the user.
    #[must_use]
    pub const fn needs_attention(self) -> bool {
        matches!(self, Self::NeedsInput | Self::Error)
    }
}

/// Parsed in-memory OSC 7501 program status event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtyStatusUpdate {
    pub status: PtyProgramStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Read-only RAM-only summary of a persistent/active Private Shell PTY tab returned by
/// `GET /api/pty/tabs` (strictly scoped to the authenticated owner; never includes secrets or output).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtyTabSummary {
    pub session_id: String,
    pub label: String,
    pub shell: String,
    pub cwd: String,
    pub attached: bool,
    pub persistent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_process: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program_status: Option<PtyProgramStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_detail: Option<String>,
    pub created_at_ms: u64,
    pub last_activity_ms: u64,
}

/// Sanitizes a user-supplied PTY tab label, stripping control/bidi chars and bounding length.
#[must_use]
pub fn sanitize_pty_label(raw: &str) -> Option<String> {
    sanitize_short_text(raw, MAX_PTY_TAB_LABEL_CHARS)
}

/// Sanitizes an optional OSC 7501 status detail string, stripping control/bidi chars and bounding length.
#[must_use]
pub fn sanitize_pty_status_detail(raw: &str) -> Option<String> {
    sanitize_short_text(raw, MAX_PTY_STATUS_DETAIL_CHARS)
}

fn sanitize_short_text(raw: &str, max_chars: usize) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|&ch| !is_unsafe_terminal_char(ch))
        .take(max_chars)
        .collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub(crate) fn is_unsafe_terminal_char(ch: char) -> bool {
    let cp = u32::from(ch);
    cp <= 0x1F
        || cp == 0x7F
        || (0x80..=0x9F).contains(&cp)
        || matches!(
            cp,
            0x00AD
                | 0x034F
                | 0x061C
                | 0x200B..=0x200F
                | 0x2028..=0x202E
                | 0x2060..=0x2064
                | 0x2066..=0x2069
                | 0xFEFF
                | 0xE0000..=0xE007F
        )
}

/// Returns `true` when `raw_code` is numeric OSC code `7501` (allowing optional leading zeros/ws).
#[must_use]
pub fn is_numeric_osc_7501(raw_code: &[u8]) -> bool {
    let trimmed = trim_ascii_ws(raw_code);
    if trimmed.is_empty() || !trimmed.iter().all(u8::is_ascii_digit) {
        return false;
    }
    let stripped: Vec<u8> = trimmed.iter().copied().skip_while(|&b| b == b'0').collect();
    stripped.as_slice() == b"7501"
}

/// Parses an OSC payload (bytes between introducer `ESC ]` / `0x9D` and terminator `BEL` / `ST`)
/// as an OSC 7501 program status notification.
///
/// Supports both positional (`7501;<status>[;<detail>]`) and key-value
/// (`7501;state=<status>[;detail=<msg>]` or `7501;status=<status>;message=<msg>`) forms.
#[must_use]
pub fn parse_osc_7501_payload(payload: &[u8]) -> Option<PtyStatusUpdate> {
    let semi_idx = payload.iter().position(|&b| b == b';')?;
    if !is_numeric_osc_7501(&payload[..semi_idx]) {
        return None;
    }
    let body = std::str::from_utf8(&payload[semi_idx + 1..]).ok()?.trim();
    if body.is_empty() {
        return None;
    }

    // Try positional form first: `<status>` or `<status>;<detail>`
    let mut split = body.splitn(2, ';');
    let first = split.next().unwrap_or("").trim();
    let rest = split.next().map(str::trim).filter(|s| !s.is_empty());

    if let Some(status) = PtyProgramStatus::parse_str(first) {
        let detail = rest.and_then(|r| {
            let stripped = r
                .strip_prefix("detail=")
                .or_else(|| r.strip_prefix("message="))
                .or_else(|| r.strip_prefix("msg="))
                .unwrap_or(r);
            sanitize_pty_status_detail(stripped)
        });
        return Some(PtyStatusUpdate { status, detail });
    }

    // Otherwise parse `key=value;key=value` pairs.
    let mut parsed_status: Option<PtyProgramStatus> = None;
    let mut parsed_detail: Option<String> = None;
    for part in body.split(';') {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        match k.trim().to_ascii_lowercase().as_str() {
            "state" | "status" => {
                parsed_status = PtyProgramStatus::parse_str(v);
            }
            "detail" | "message" | "msg" | "label" => {
                parsed_detail = sanitize_pty_status_detail(v);
            }
            _ => {}
        }
    }
    parsed_status.map(|status| PtyStatusUpdate {
        status,
        detail: parsed_detail,
    })
}

fn trim_ascii_ws(mut s: &[u8]) -> &[u8] {
    while let Some(&first) = s.first() {
        if first.is_ascii_whitespace() {
            s = &s[1..];
        } else {
            break;
        }
    }
    while let Some(&last) = s.last() {
        if last.is_ascii_whitespace() {
            s = &s[..s.len() - 1];
        } else {
            break;
        }
    }
    s
}

/// Encodes `PtyFrame::ProgramStatus` payload bytes (after the `0x08` tag byte).
/// Empty payload clears status; otherwise `[status_code, utf8_detail_bytes...]`.
#[must_use]
pub fn encode_program_status_payload(
    status: Option<PtyProgramStatus>,
    detail: Option<&str>,
) -> Vec<u8> {
    let Some(st) = status else {
        return Vec::new();
    };
    let clean_detail = detail.and_then(sanitize_pty_status_detail);
    let mut buf = Vec::with_capacity(1 + clean_detail.as_ref().map_or(0, String::len));
    buf.push(st.to_wire_code());
    if let Some(d) = clean_detail {
        buf.extend_from_slice(d.as_bytes());
    }
    buf
}

/// Decodes `PtyFrame::ProgramStatus` payload bytes (after the `0x08` tag byte).
/// Returns `None` if the wire code is invalid or trailing detail bytes are not valid UTF-8.
#[must_use]
pub fn decode_program_status_payload(
    rest: &[u8],
) -> Option<(Option<PtyProgramStatus>, Option<String>)> {
    let Some((&code, detail_bytes)) = rest.split_first() else {
        return Some((None, None));
    };
    let status = PtyProgramStatus::from_wire_code(code)?;
    let detail = if detail_bytes.is_empty() {
        None
    } else {
        let raw = std::str::from_utf8(detail_bytes).ok()?;
        sanitize_pty_status_detail(raw)
    };
    Some((Some(status), detail))
}
