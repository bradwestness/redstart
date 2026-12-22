//! Input validation, coordinate clamping, and URL sandbox checks for Redstart's
//! sandboxed virtual browser viewport.

use super::VirtualDisplayError;

/// Allowed virtual display viewport width bounds (CSS pixels).
pub const VDISPLAY_MIN_WIDTH: u16 = 320;
pub const VDISPLAY_MAX_WIDTH: u16 = 2560;
pub const VDISPLAY_DEFAULT_WIDTH: u16 = 1280;

/// Allowed virtual display viewport height bounds (CSS pixels).
pub const VDISPLAY_MIN_HEIGHT: u16 = 240;
pub const VDISPLAY_MAX_HEIGHT: u16 = 1600;
pub const VDISPLAY_DEFAULT_HEIGHT: u16 = 800;

/// Maximum URL length accepted for sandbox navigation.
pub const MAX_VDISPLAY_URL_CHARS: usize = 2048;
/// Maximum text length accepted in a single `desktop_type` or `Text` input event.
pub const MAX_VDISPLAY_TYPE_CHARS: usize = 1024;
/// Maximum key name length accepted in a `Key` input event.
pub const MAX_VDISPLAY_KEY_CHARS: usize = 32;
/// Maximum character count for reticle annotations.
pub const MAX_VDISPLAY_LABEL_CHARS: usize = 96;
/// Maximum character count for page titles in summaries.
pub const MAX_VDISPLAY_TITLE_CHARS: usize = 128;

const ALLOWED_NAMED_KEYS: &[&str] = &[
    "Enter",
    "Tab",
    "Backspace",
    "Delete",
    "Escape",
    "Space",
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "Insert",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
];

fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// Validates that a URL is safe to navigate inside the sandboxed virtual browser.
///
/// Strictly permits **only** `http://`, `https://`, and `about:blank`.
/// Rejects `file://`, `javascript:`, `data:`, `chrome://`, `devtools://`, `view-source:`,
/// `blob:`, `ftp://`, control characters, whitespace, and embedded userinfo (`user:pass@host`)
/// so neither an agent nor a crafted payload can read local host files or internal browser pages.
pub fn validate_sandbox_url(raw: &str) -> Result<String, VirtualDisplayError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_VDISPLAY_URL_CHARS {
        return Err(VirtualDisplayError::DisallowedUrl(
            "URL must be non-empty and at most 2048 characters".to_owned(),
        ));
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || is_bidi_control(c))
    {
        return Err(VirtualDisplayError::DisallowedUrl(
            "URL contains control characters or whitespace".to_owned(),
        ));
    }
    if trimmed.eq_ignore_ascii_case("about:blank") {
        return Ok("about:blank".to_owned());
    }

    let (scheme, rest) = trimmed.split_once("://").ok_or_else(|| {
        VirtualDisplayError::DisallowedUrl(
            "only http://, https://, and about:blank URLs are allowed".to_owned(),
        )
    })?;
    let lower_scheme = scheme.to_ascii_lowercase();
    if lower_scheme != "http" && lower_scheme != "https" {
        return Err(VirtualDisplayError::DisallowedUrl(format!(
            "scheme '{lower_scheme}://' is blocked; only http://, https://, and about:blank are allowed"
        )));
    }

    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return Err(VirtualDisplayError::DisallowedUrl(
            "URL is missing a host".to_owned(),
        ));
    }
    if authority.contains('@') {
        return Err(VirtualDisplayError::DisallowedUrl(
            "embedded credentials in URL authority are not allowed".to_owned(),
        ));
    }
    if authority.contains('\\') {
        return Err(VirtualDisplayError::DisallowedUrl(
            "backslashes in URL authority are not allowed".to_owned(),
        ));
    }
    let host_only = if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((ipv6, suffix)) = bracketed.split_once(']') else {
            return Err(VirtualDisplayError::DisallowedUrl(
                "malformed IPv6 host".to_owned(),
            ));
        };
        if !suffix.is_empty() {
            let Some(port) = suffix.strip_prefix(':') else {
                return Err(VirtualDisplayError::DisallowedUrl(
                    "malformed IPv6 port".to_owned(),
                ));
            };
            if port.parse::<u16>().is_err() {
                return Err(VirtualDisplayError::DisallowedUrl(
                    "invalid port number".to_owned(),
                ));
            }
        }
        ipv6
    } else if let Some((h, p)) = authority.split_once(':') {
        if p.parse::<u16>().is_err() {
            return Err(VirtualDisplayError::DisallowedUrl(
                "invalid port number".to_owned(),
            ));
        }
        h
    } else {
        authority
    };
    if host_only.is_empty() {
        return Err(VirtualDisplayError::DisallowedUrl(
            "URL host cannot be empty".to_owned(),
        ));
    }

    Ok(format!("{lower_scheme}://{rest}"))
}

/// Clamps virtual display viewport dimensions into safe bounds.
#[must_use]
pub const fn clamp_viewport_dimensions(width: u16, height: u16) -> (u16, u16) {
    let w = if width < VDISPLAY_MIN_WIDTH {
        VDISPLAY_MIN_WIDTH
    } else if width > VDISPLAY_MAX_WIDTH {
        VDISPLAY_MAX_WIDTH
    } else {
        width
    };
    let h = if height < VDISPLAY_MIN_HEIGHT {
        VDISPLAY_MIN_HEIGHT
    } else if height > VDISPLAY_MAX_HEIGHT {
        VDISPLAY_MAX_HEIGHT
    } else {
        height
    };
    (w, h)
}

/// Clamps pointer coordinates `(x, y)` inside the active viewport bounds, rejecting NaN/Inf.
#[must_use]
pub fn clamp_coord(x: f64, y: f64, width: u16, height: u16) -> (f64, f64) {
    let max_x = f64::from(width.max(1));
    let max_y = f64::from(height.max(1));
    let cx = if x.is_finite() {
        x.clamp(0.0, max_x)
    } else {
        0.0
    };
    let cy = if y.is_finite() {
        y.clamp(0.0, max_y)
    } else {
        0.0
    };
    (cx, cy)
}

/// Sanitizes a keyboard key name for CDP `Input.dispatchKeyEvent`.
///
/// Permits standard named keys (`Enter`, `Tab`, `Backspace`, `Escape`, arrows, `F1`–`F12`, etc.)
/// or any single non-control printable character.
#[must_use]
pub fn sanitize_key_name(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > MAX_VDISPLAY_KEY_CHARS {
        return None;
    }
    if raw == " " {
        return Some(" ".to_owned());
    }
    let trimmed = raw.trim();
    if let Some(&canonical) = ALLOWED_NAMED_KEYS
        .iter()
        .find(|&&k| k.eq_ignore_ascii_case(trimmed))
    {
        return Some(canonical.to_owned());
    }
    let mut chars = trimmed.chars();
    let ch = chars.next()?;
    if chars.next().is_none() && !ch.is_control() && !is_bidi_control(ch) {
        return Some(ch.to_string());
    }
    None
}

/// Sanitizes text to be typed into the focused element inside the virtual browser.
///
/// Strips C0/C1 control characters (preserving `\n` and `\t`) and bidi override characters,
/// capping output to [`MAX_VDISPLAY_TYPE_CHARS`].
#[must_use]
pub fn sanitize_type_text(raw: &str) -> Option<String> {
    let clean: String = raw
        .chars()
        .filter(|&c| (!c.is_control() || c == '\n' || c == '\t') && !is_bidi_control(c))
        .take(MAX_VDISPLAY_TYPE_CHARS)
        .collect();
    if clean.is_empty() { None } else { Some(clean) }
}

/// Sanitizes a short reticle action label shown over the live viewport.
#[must_use]
pub fn sanitize_reticle_label(raw: &str) -> Option<String> {
    let clean: String = raw
        .trim()
        .chars()
        .filter(|&c| !c.is_control() && !is_bidi_control(c))
        .take(MAX_VDISPLAY_LABEL_CHARS)
        .collect();
    if clean.is_empty() { None } else { Some(clean) }
}

/// Sanitizes a browser page title for session summaries.
#[must_use]
pub fn sanitize_display_title(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|&c| !c.is_control() && !is_bidi_control(c))
        .take(MAX_VDISPLAY_TITLE_CHARS)
        .collect()
}

/// Clamps frame-rate and JPEG/WebP quality knobs requested by a viewer.
#[must_use]
pub const fn clamp_stream_quality(max_fps: Option<u8>, quality: Option<u8>) -> (u8, u8) {
    let fps = match max_fps {
        Some(f) if f < 1 => 1,
        Some(f) if f > 15 => 15,
        Some(f) => f,
        None => 8,
    };
    let q = match quality {
        Some(v) if v < 30 => 30,
        Some(v) if v > 95 => 95,
        Some(v) => v,
        None => 72,
    };
    (fps, q)
}
