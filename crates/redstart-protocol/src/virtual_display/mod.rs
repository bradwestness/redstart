//! Shared wire types, control-mode state, validation, and E2EE framing for Redstart's
//! sandboxed virtual browser viewport (`/ws/vdisplay` & `/api/vdisplay/*`).

pub mod crypto;
pub mod frames;
pub mod validate;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroize;

pub use crypto::{
    VirtualDisplayCipherState, VirtualDisplayHandshakeKeypair, VirtualDisplayOpenHalf,
    VirtualDisplayRole, VirtualDisplaySealHalf, derive_vdisplay_cipher_state_from_shared,
};
pub use frames::VirtualDisplayFrame;
pub use validate::{
    MAX_VDISPLAY_KEY_CHARS, MAX_VDISPLAY_LABEL_CHARS, MAX_VDISPLAY_TITLE_CHARS,
    MAX_VDISPLAY_TYPE_CHARS, MAX_VDISPLAY_URL_CHARS, VDISPLAY_DEFAULT_HEIGHT,
    VDISPLAY_DEFAULT_WIDTH, VDISPLAY_MAX_HEIGHT, VDISPLAY_MAX_WIDTH, VDISPLAY_MIN_HEIGHT,
    VDISPLAY_MIN_WIDTH, clamp_coord, clamp_stream_quality, clamp_viewport_dimensions,
    sanitize_display_title, sanitize_key_name, sanitize_reticle_label, sanitize_type_text,
    validate_sandbox_url,
};

/// Wire protocol version for `/ws/vdisplay` handshakes.
pub const VDISPLAY_PROTOCOL_VERSION: u8 = 1;
/// Maximum plaintext bytes inside a single encrypted virtual display frame (2 MiB).
pub const MAX_VDISPLAY_PLAINTEXT_BYTES: usize = 2 * 1024 * 1024;
/// Maximum encrypted wire frame size: 8-byte seq + 2 MiB plaintext + 16-byte GCM tag.
pub const MAX_VDISPLAY_WIRE_FRAME_BYTES: usize = 8 + MAX_VDISPLAY_PLAINTEXT_BYTES + 16;

/// Errors produced by virtual display validation, cryptographic handshakes, or binary framing.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum VirtualDisplayError {
    #[error("OS CSPRNG failure")]
    RandomFailure,
    #[error("unsupported virtual display protocol version: {0}")]
    UnsupportedVersion(u8),
    #[error("invalid base64 encoding in handshake")]
    InvalidBase64,
    #[error("invalid P-256 public key")]
    InvalidPublicKey,
    #[error("invalid handshake salt length (expected 32 bytes)")]
    InvalidSaltLength,
    #[error("HKDF key derivation failed")]
    KeyDerivationFailed,
    #[error("virtual display frame exceeds size limit")]
    FrameTooLarge,
    #[error("virtual display frame too short")]
    FrameTooShort,
    #[error("virtual display sequence number overflow")]
    SequenceOverflow,
    #[error("virtual display sequence mismatch (expected {expected}, got {got})")]
    SequenceMismatch { expected: u64, got: u64 },
    #[error("virtual display AEAD encryption failed")]
    EncryptFailed,
    #[error("virtual display AEAD authentication failed")]
    DecryptFailed,
    #[error("invalid virtual display plaintext frame")]
    InvalidPlaintextFrame,
    #[error("disallowed URL: {0}")]
    DisallowedUrl(String),
}

/// Authoritative control state for a sandboxed virtual display session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayControlMode {
    /// Agent may call mutating `desktop_*` tools (only when host `--enable-computer-use` is on).
    AgentAutonomous,
    /// Human viewer has taken control; mutating agent `desktop_*` tools are blocked.
    HumanControl,
    /// Both agent mutation and human input are frozen until resumed or taken over.
    Paused,
}

impl DisplayControlMode {
    /// Returns the wire snake-case identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AgentAutonomous => "agent_autonomous",
            Self::HumanControl => "human_control",
            Self::Paused => "paused",
        }
    }

    /// Parses a wire snake-case control mode string.
    #[must_use]
    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw.trim() {
            "agent_autonomous" => Some(Self::AgentAutonomous),
            "human_control" => Some(Self::HumanControl),
            "paused" => Some(Self::Paused),
            _ => None,
        }
    }

    /// Returns `true` when mutating agent `desktop_*` tools are permitted by the control mode.
    #[must_use]
    pub const fn allows_agent_mutation(self) -> bool {
        matches!(self, Self::AgentAutonomous)
    }

    /// Returns `true` when human pointer/keyboard/navigation inputs should be dispatched.
    #[must_use]
    pub const fn allows_human_input(self) -> bool {
        matches!(self, Self::HumanControl)
    }
}

/// Mouse button for pointer events.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    #[default]
    Left,
    Middle,
    Right,
}

/// Pointer action kind for mouse/touch events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayPointerAction {
    Move,
    Down,
    Up,
    Click,
    DoubleClick,
}

/// Browser history navigation action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryDirection {
    Back,
    Forward,
    Reload,
}

/// Structured human input event sent client -> server when in [`DisplayControlMode::HumanControl`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DisplayInputEvent {
    Pointer {
        action: DisplayPointerAction,
        x: f64,
        y: f64,
        #[serde(default)]
        button: MouseButton,
    },
    Wheel {
        x: f64,
        y: f64,
        delta_x: f64,
        delta_y: f64,
    },
    Key {
        key: String,
        #[serde(default = "default_true")]
        down: bool,
        #[serde(default)]
        shift: bool,
        #[serde(default)]
        ctrl: bool,
        #[serde(default)]
        alt: bool,
        #[serde(default)]
        meta: bool,
    },
    Text {
        text: String,
    },
    Navigate {
        url: String,
    },
    History {
        direction: HistoryDirection,
    },
}

impl Drop for DisplayInputEvent {
    fn drop(&mut self) {
        if let Self::Text { text } = self {
            text.zeroize();
        }
    }
}

const fn default_true() -> bool {
    true
}

/// Visual action reticle overlay broadcast whenever an agent performs a viewport action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplayReticle {
    pub x: f64,
    pub y: f64,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub expires_ms: u32,
}

/// Encoded image format for live screencast frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum VideoFrameFormat {
    Jpeg = 1,
    Webp = 2,
    Png = 3,
}

impl VideoFrameFormat {
    /// Converts a wire byte tag into a [`VideoFrameFormat`].
    #[must_use]
    pub const fn from_byte(raw: u8) -> Option<Self> {
        match raw {
            1 => Some(Self::Jpeg),
            2 => Some(Self::Webp),
            3 => Some(Self::Png),
            _ => None,
        }
    }

    /// MIME type corresponding to this frame encoding.
    #[must_use]
    pub const fn mime_type(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Png => "image/png",
        }
    }
}

/// Public metadata summary of a live sandboxed virtual display session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualDisplaySessionSummary {
    pub id: String,
    pub backend: String,
    pub url: String,
    pub title: String,
    pub width: u16,
    pub height: u16,
    pub control_mode: DisplayControlMode,
    pub computer_use_enabled: bool,
    pub viewer_count: u32,
    pub created_at_ms: i64,
    pub last_activity_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub takeover_reason: Option<String>,
}

/// Client-to-server handshake message sent as the first JSON text frame on `/ws/vdisplay`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualDisplayClientHello {
    #[serde(rename = "type")]
    pub msg_type: String,
    pub v: u8,
    pub pub_key: String,
    pub salt: String,
    pub display_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_fps: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality: Option<u8>,
}

/// Server-to-client handshake reply sent as the only server JSON text frame before binary AEAD.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualDisplayServerHello {
    #[serde(rename = "type")]
    pub msg_type: String,
    pub v: u8,
    pub pub_key: String,
    pub salt: String,
    pub fingerprint: String,
    pub session: VirtualDisplaySessionSummary,
}
