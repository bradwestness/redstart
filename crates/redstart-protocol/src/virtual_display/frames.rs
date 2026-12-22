//! Binary plaintext frame encoding and decoding for `/ws/vdisplay` AEAD messages.

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use super::{
    DisplayControlMode, DisplayInputEvent, DisplayReticle, MAX_VDISPLAY_PLAINTEXT_BYTES,
    VideoFrameFormat, VirtualDisplayError, VirtualDisplaySessionSummary, clamp_viewport_dimensions,
};

const TAG_VIDEO_FRAME: u8 = 0x01;
const TAG_STATE: u8 = 0x02;
const TAG_RETICLE: u8 = 0x03;
const TAG_INPUT: u8 = 0x04;
const TAG_CONTROL: u8 = 0x05;
const TAG_RESIZE: u8 = 0x06;
const TAG_KEEPALIVE: u8 = 0x07;
const TAG_CLOSED: u8 = 0x08;
const TAG_ERROR: u8 = 0x09;

const VIDEO_HEADER_BYTES: usize = 10;
const MAX_REASON_BYTES: usize = 512;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ControlPayload {
    mode: DisplayControlMode,
}

/// Decrypted application-layer frame carried inside each AES-256-GCM `/ws/vdisplay` message.
#[derive(Clone, PartialEq)]
pub enum VirtualDisplayFrame {
    /// Live viewport frame (server -> client).
    VideoFrame {
        format: VideoFrameFormat,
        width: u16,
        height: u16,
        seq: u32,
        payload: Vec<u8>,
    },
    /// Updated session metadata / URL / control mode (server -> client).
    State {
        summary: VirtualDisplaySessionSummary,
    },
    /// Agent action reticle highlight (server -> client).
    Reticle(DisplayReticle),
    /// Human input event (client -> server).
    Input(DisplayInputEvent),
    /// Control-mode transition request (client -> server).
    Control { mode: DisplayControlMode },
    /// Viewport resize request (client -> server).
    Resize { width: u16, height: u16 },
    /// Encrypted keepalive heartbeat (bidirectional).
    Keepalive,
    /// Session closed notification (server -> client) or explicit close request (client -> server).
    Closed { reason: String },
    /// Non-fatal operational error (server -> client).
    Error { message: String },
}

impl std::fmt::Debug for VirtualDisplayFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::VideoFrame {
                format,
                width,
                height,
                seq,
                payload,
            } => write!(
                f,
                "VirtualDisplayFrame::VideoFrame({format:?}, {width}x{height}, seq={seq}, {} bytes)",
                payload.len()
            ),
            Self::State { summary } => write!(
                f,
                "VirtualDisplayFrame::State(id={}, mode={:?})",
                summary.id, summary.control_mode
            ),
            Self::Reticle(r) => write!(f, "VirtualDisplayFrame::Reticle({r:?})"),
            Self::Input(ev) => write!(f, "VirtualDisplayFrame::Input({ev:?})"),
            Self::Control { mode } => write!(f, "VirtualDisplayFrame::Control({mode:?})"),
            Self::Resize { width, height } => {
                write!(f, "VirtualDisplayFrame::Resize({width}x{height})")
            }
            Self::Keepalive => f.write_str("VirtualDisplayFrame::Keepalive"),
            Self::Closed { reason } => write!(f, "VirtualDisplayFrame::Closed({reason:?})"),
            Self::Error { message } => write!(f, "VirtualDisplayFrame::Error({message:?})"),
        }
    }
}

impl VirtualDisplayFrame {
    /// Encodes a plaintext virtual display frame for AEAD sealing.
    pub fn encode(&self) -> Result<Vec<u8>, VirtualDisplayError> {
        let mut out = match self {
            Self::VideoFrame {
                format,
                width,
                height,
                seq,
                payload,
            } => {
                if payload.len() + VIDEO_HEADER_BYTES > MAX_VDISPLAY_PLAINTEXT_BYTES {
                    return Err(VirtualDisplayError::FrameTooLarge);
                }
                let mut buf = Vec::with_capacity(VIDEO_HEADER_BYTES + payload.len());
                buf.push(TAG_VIDEO_FRAME);
                buf.push(*format as u8);
                buf.extend_from_slice(&width.to_be_bytes());
                buf.extend_from_slice(&height.to_be_bytes());
                buf.extend_from_slice(&seq.to_be_bytes());
                buf.extend_from_slice(payload);
                buf
            }
            Self::State { summary } => encode_json_frame(TAG_STATE, summary)?,
            Self::Reticle(reticle) => encode_json_frame(TAG_RETICLE, reticle)?,
            Self::Input(event) => encode_json_frame(TAG_INPUT, event)?,
            Self::Control { mode } => {
                encode_json_frame(TAG_CONTROL, &ControlPayload { mode: *mode })?
            }
            Self::Resize { width, height } => {
                let (w, h) = clamp_viewport_dimensions(*width, *height);
                let mut buf = Vec::with_capacity(5);
                buf.push(TAG_RESIZE);
                buf.extend_from_slice(&w.to_be_bytes());
                buf.extend_from_slice(&h.to_be_bytes());
                buf
            }
            Self::Keepalive => vec![TAG_KEEPALIVE],
            Self::Closed { reason } => encode_utf8_frame(TAG_CLOSED, reason),
            Self::Error { message } => encode_utf8_frame(TAG_ERROR, message),
        };
        if out.len() > MAX_VDISPLAY_PLAINTEXT_BYTES {
            out.zeroize();
            return Err(VirtualDisplayError::FrameTooLarge);
        }
        Ok(out)
    }

    /// Decodes a decrypted plaintext virtual display frame.
    pub fn decode(bytes: &[u8]) -> Result<Self, VirtualDisplayError> {
        let (&tag, rest) = bytes
            .split_first()
            .ok_or(VirtualDisplayError::InvalidPlaintextFrame)?;
        match tag {
            TAG_VIDEO_FRAME => {
                if rest.len() < VIDEO_HEADER_BYTES - 1 {
                    return Err(VirtualDisplayError::InvalidPlaintextFrame);
                }
                let format = VideoFrameFormat::from_byte(rest[0])
                    .ok_or(VirtualDisplayError::InvalidPlaintextFrame)?;
                let width = u16::from_be_bytes([rest[1], rest[2]]);
                let height = u16::from_be_bytes([rest[3], rest[4]]);
                let seq = u32::from_be_bytes([rest[5], rest[6], rest[7], rest[8]]);
                Ok(Self::VideoFrame {
                    format,
                    width,
                    height,
                    seq,
                    payload: rest[9..].to_vec(),
                })
            }
            TAG_STATE => {
                let summary: VirtualDisplaySessionSummary = serde_json::from_slice(rest)
                    .map_err(|_| VirtualDisplayError::InvalidPlaintextFrame)?;
                Ok(Self::State { summary })
            }
            TAG_RETICLE => {
                let reticle: DisplayReticle = serde_json::from_slice(rest)
                    .map_err(|_| VirtualDisplayError::InvalidPlaintextFrame)?;
                Ok(Self::Reticle(reticle))
            }
            TAG_INPUT => {
                let event: DisplayInputEvent = serde_json::from_slice(rest)
                    .map_err(|_| VirtualDisplayError::InvalidPlaintextFrame)?;
                Ok(Self::Input(event))
            }
            TAG_CONTROL => {
                let payload: ControlPayload = serde_json::from_slice(rest)
                    .map_err(|_| VirtualDisplayError::InvalidPlaintextFrame)?;
                Ok(Self::Control { mode: payload.mode })
            }
            TAG_RESIZE => {
                if rest.len() != 4 {
                    return Err(VirtualDisplayError::InvalidPlaintextFrame);
                }
                let width = u16::from_be_bytes([rest[0], rest[1]]);
                let height = u16::from_be_bytes([rest[2], rest[3]]);
                let (width, height) = clamp_viewport_dimensions(width, height);
                Ok(Self::Resize { width, height })
            }
            TAG_KEEPALIVE => {
                if !rest.is_empty() {
                    return Err(VirtualDisplayError::InvalidPlaintextFrame);
                }
                Ok(Self::Keepalive)
            }
            TAG_CLOSED => Ok(Self::Closed {
                reason: decode_utf8_frame(rest)?,
            }),
            TAG_ERROR => Ok(Self::Error {
                message: decode_utf8_frame(rest)?,
            }),
            _ => Err(VirtualDisplayError::InvalidPlaintextFrame),
        }
    }
}

fn encode_json_frame<T: Serialize>(tag: u8, value: &T) -> Result<Vec<u8>, VirtualDisplayError> {
    let json = serde_json::to_vec(value).map_err(|_| VirtualDisplayError::InvalidPlaintextFrame)?;
    let mut buf = Vec::with_capacity(1 + json.len());
    buf.push(tag);
    buf.extend_from_slice(&json);
    Ok(buf)
}

fn encode_utf8_frame(tag: u8, text: &str) -> Vec<u8> {
    let mut end = text.len().min(MAX_REASON_BYTES);
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let slice = &text.as_bytes()[..end];
    let mut buf = Vec::with_capacity(1 + slice.len());
    buf.push(tag);
    buf.extend_from_slice(slice);
    buf
}

fn decode_utf8_frame(bytes: &[u8]) -> Result<String, VirtualDisplayError> {
    if bytes.len() > MAX_REASON_BYTES {
        return Err(VirtualDisplayError::InvalidPlaintextFrame);
    }
    let raw = std::str::from_utf8(bytes).map_err(|_| VirtualDisplayError::InvalidPlaintextFrame)?;
    Ok(raw.to_owned())
}
