//! Shared native-client PTY input encoding, extra-key definitions, and ANSI-256 palette mapping
//! exported across `UniFFI` so Android and iOS clients stay thin without duplicating terminal logic.

use redstart_protocol::{is_secure_pty_url, sanitize_terminal_command};
use reqwest::Url;

use crate::pty_screen::PtyColor;

/// Returns `true` when `url` satisfies the Private Shell secure-transport requirement
/// (`wss://`/`https://` or local loopback).
#[uniffi::export]
#[must_use]
pub fn core_is_secure_pty_url(url: &str) -> bool {
    is_secure_pty_url(url)
}

/// Sanitizes an agent-suggested terminal command for one-way human review.
#[uniffi::export]
#[must_use]
pub fn core_sanitize_terminal_command(raw: &str) -> Option<String> {
    sanitize_terminal_command(raw)
}

/// Derives the `/ws/pty` or `/acp/ws/pty` WebSocket endpoint from an ACP or host URL,
/// stripping any query string or fragment.
#[uniffi::export]
#[must_use]
pub fn core_resolve_pty_ws_url(acp_ws_url: &str) -> String {
    let trimmed = acp_ws_url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c == '\\') {
        return String::new();
    }
    let Ok(parsed) = Url::parse(trimmed) else {
        return String::new();
    };
    let ws_scheme = match parsed.scheme() {
        "wss" | "https" => "wss",
        "ws" | "http" => "ws",
        _ => return String::new(),
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return String::new();
    }
    let Some(host) = parsed.host_str().filter(|h| !h.is_empty()) else {
        return String::new();
    };
    let authority = match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };

    let cur_path = parsed.path().trim_end_matches('/');
    let pty_path = if cur_path.ends_with("/ws/pty") {
        cur_path.to_owned()
    } else if cur_path.ends_with("/acp") {
        format!("{cur_path}/ws/pty")
    } else if let Some(acp_prefix) = split_acp_agent_prefix(cur_path) {
        format!("{acp_prefix}/ws/pty")
    } else if let Some(stripped) = cur_path.strip_suffix("/ws") {
        format!("{stripped}/ws/pty")
    } else {
        format!("{cur_path}/ws/pty")
    };

    format!("{ws_scheme}://{authority}{pty_path}")
}

fn split_acp_agent_prefix(cur_path: &str) -> Option<&str> {
    let idx = cur_path.rfind("/acp/")?;
    let after = &cur_path[idx + 5..];
    if after.is_empty() || after.contains('/') {
        return None;
    }
    Some(&cur_path[..idx + 4])
}

/// Studio Dark ANSI-16 terminal palette (`0xFF_RR_GG_BB`).
const ANSI_16_DARK: [u32; 16] = [
    0xFF1C_212B,
    0xFFF8_7171,
    0xFF34_D399,
    0xFFFB_BF24,
    0xFF60_A5FA,
    0xFFC0_84FC,
    0xFF22_D3EE,
    0xFFE6_EDF3,
    0xFF6B_7280,
    0xFFFC_A5A5,
    0xFF6E_E7B7,
    0xFFFD_E68A,
    0xFF93_C5FD,
    0xFFD8_B4FE,
    0xFF67_E8F9,
    0xFFFF_FFFF,
];

/// Studio Light ANSI-16 terminal palette (`0xFF_RR_GG_BB`).
const ANSI_16_LIGHT: [u32; 16] = [
    0xFF1F_2937,
    0xFFDC_2626,
    0xFF05_9669,
    0xFFB4_5309,
    0xFF25_63EB,
    0xFF7C_3AED,
    0xFF08_91B2,
    0xFF18_1C24,
    0xFF6B_7280,
    0xFFEF_4444,
    0xFF10_B981,
    0xFFD9_7706,
    0xFF3B_82F6,
    0xFF8B_5CF6,
    0xFF06_B6D4,
    0xFF11_1827,
];

/// Canonical mobile extra-key chip descriptor exported via `UniFFI`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PtyExtraKey {
    pub label: String,
    pub bytes: Vec<u8>,
}

/// Returns the canonical mobile extra-key toolbar keys and their VT100 byte sequences.
#[uniffi::export]
#[must_use]
pub fn core_pty_extra_keys() -> Vec<PtyExtraKey> {
    [
        ("Esc", &[0x1B_u8][..]),
        ("Tab", &[0x09]),
        ("↑", b"\x1b[A"),
        ("↓", b"\x1b[B"),
        ("←", b"\x1b[D"),
        ("→", b"\x1b[C"),
        ("|", b"|"),
        ("/", b"/"),
        ("-", b"-"),
        ("~", b"~"),
        ("Ctrl+C", &[0x03]),
        ("Ctrl+D", &[0x04]),
    ]
    .into_iter()
    .map(|(label, bytes)| PtyExtraKey {
        label: label.to_owned(),
        bytes: bytes.to_vec(),
    })
    .collect()
}

/// Normalizes CRLF and LF line endings to terminal CR (`\r`) for PTY stdin.
#[uniffi::export]
#[must_use]
pub fn core_normalize_terminal_newlines(text: &str) -> String {
    text.replace("\r\n", "\r").replace('\n', "\r")
}

/// Encodes typed/pasted text for PTY stdin: normalizes line endings to `\r` and, when
/// `ctrl_armed` is true, maps the leading ASCII control chord (`a-z`, `A-Z`, `@`, `[`, `\`,
/// `]`, `^`, `_`, `?`) to its control byte.
#[uniffi::export]
#[must_use]
pub fn core_encode_pty_input(text: &str, ctrl_armed: bool) -> Vec<u8> {
    let normalized = core_normalize_terminal_newlines(text);
    if !ctrl_armed || normalized.is_empty() {
        return normalized.into_bytes();
    }
    let Some(first) = normalized.chars().next() else {
        return Vec::new();
    };
    let ctrl_byte: Option<u8> = match first {
        'a'..='z' => Some((first as u8) - b'a' + 1),
        'A'..='Z' => Some((first as u8) - b'A' + 1),
        '@' => Some(0x00),
        '[' => Some(0x1B),
        '\\' => Some(0x1C),
        ']' => Some(0x1D),
        '^' => Some(0x1E),
        '_' => Some(0x1F),
        '?' => Some(0x7F),
        _ => None,
    };
    let Some(byte) = ctrl_byte else {
        return normalized.into_bytes();
    };
    let rest = &normalized[first.len_utf8()..];
    let mut out = Vec::with_capacity(1 + rest.len());
    out.push(byte);
    out.extend_from_slice(rest.as_bytes());
    out
}

/// Resolves an ANSI 256-color index (`0..=255`) to an opaque ARGB integer (`0xFF_RR_GG_BB`)
/// using Redstart's Studio Dark or Light ANSI-16 palette, 6×6×6 cube, and 24-step grayscale ramp.
#[uniffi::export]
#[must_use]
pub fn core_ansi256_to_argb(idx: u8, dark_theme: bool) -> u32 {
    if idx < 16 {
        let palette = if dark_theme {
            &ANSI_16_DARK
        } else {
            &ANSI_16_LIGHT
        };
        return palette[usize::from(idx)];
    }
    if idx < 232 {
        let c = idx - 16;
        let r = cube_level(c / 36);
        let g = cube_level((c % 36) / 6);
        let b = cube_level(c % 6);
        return rgb_to_argb(r, g, b);
    }
    let gray = 8 + (idx - 232) * 10;
    rgb_to_argb(gray, gray, gray)
}

/// Resolves a `PtyColor` to an opaque ARGB integer (`0xFF_RR_GG_BB`), returning `None` for
/// `PtyColor::Default` so the caller uses its theme default foreground/background.
#[uniffi::export]
#[must_use]
pub fn core_pty_color_to_argb(color: PtyColor, dark_theme: bool) -> Option<u32> {
    match color {
        PtyColor::Default => None,
        PtyColor::Indexed { idx } => Some(core_ansi256_to_argb(idx, dark_theme)),
        PtyColor::Rgb { r, g, b } => Some(rgb_to_argb(r, g, b)),
    }
}

const fn cube_level(v: u8) -> u8 {
    if v == 0 { 0 } else { 55 + v * 40 }
}

fn rgb_to_argb(r: u8, g: u8, b: u8) -> u32 {
    0xFF00_0000 | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_ctrl_chords_and_normalizes_newlines() {
        assert_eq!(core_encode_pty_input("c", true), vec![0x03]);
        assert_eq!(core_encode_pty_input("D", true), vec![0x04]);
        assert_eq!(core_encode_pty_input("l", true), vec![0x0C]);
        assert_eq!(core_encode_pty_input("z", true), vec![0x1A]);
        assert_eq!(core_encode_pty_input("[", true), vec![0x1B]);
        assert_eq!(core_encode_pty_input("@", true), vec![0x00]);
        assert_eq!(core_encode_pty_input("?", true), vec![0x7F]);
        assert_eq!(core_encode_pty_input("cxy", true), b"\x03xy".to_vec());
        assert_eq!(core_encode_pty_input("a\r\nb\nc", false), b"a\rb\rc");
        assert_eq!(core_encode_pty_input("1", true), b"1");
    }

    #[test]
    fn resolves_ansi256_and_pty_colors_across_themes() {
        assert_eq!(core_pty_color_to_argb(PtyColor::Default, true), None);
        assert_eq!(
            core_pty_color_to_argb(PtyColor::Rgb { r: 1, g: 2, b: 3 }, true),
            Some(0xFF01_0203)
        );
        assert_eq!(
            core_pty_color_to_argb(PtyColor::Indexed { idx: 2 }, true),
            Some(0xFF34_D399)
        );
        assert_eq!(
            core_pty_color_to_argb(PtyColor::Indexed { idx: 2 }, false),
            Some(0xFF05_9669)
        );
        // 6x6x6 cube index 196 = bright red (r=5, g=0, b=0 => 255, 0, 0).
        assert_eq!(core_ansi256_to_argb(196, true), 0xFFFF_0000);
        // Grayscale index 232 = rgb(8, 8, 8).
        assert_eq!(core_ansi256_to_argb(232, true), 0xFF08_0808);
    }

    #[test]
    fn exposes_canonical_extra_keys() {
        let keys = core_pty_extra_keys();
        assert_eq!(keys.first().map(|k| k.label.as_str()), Some("Esc"));
        assert_eq!(keys.first().map(|k| k.bytes.as_slice()), Some(&[0x1B][..]));
        assert!(
            keys.iter()
                .any(|k| k.label == "Ctrl+C" && k.bytes == [0x03])
        );
        assert!(keys.iter().any(|k| k.label == "↑" && k.bytes == b"\x1b[A"));
    }
}
