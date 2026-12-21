//! UTF-8-aware streaming OSC 52 clipboard-read scrubber for Private Shell PTY stdout.
//!
//! Blocks hostile scripts or remote SSH hosts from silently reading the client's clipboard via:
//! - 7-bit `ESC ] 52 ; <selection> ; ? (BEL | ESC \ | ST)` (including leading-zero `052`)
//! - 8-bit C1 `0x9D` and UTF-8 C1 `0xC2 0x9D` OSC introducers
//! - 8-bit C1 `0x9C` and UTF-8 C1 `0xC2 0x9C` ST terminators
//!
//! Tracks UTF-8 multibyte continuation counts so valid UTF-8 characters whose continuation bytes
//! contain `0x9D` or `0x9C` (e.g. Starship `❯` = `E2 9D AF`, `”` = `E2 80 9D`, `❌`, `❤️`, CJK)
//! pass through verbatim without corrupting or stalling interactive shells.

use redstart_protocol::pty_status::{PtyStatusUpdate, parse_osc_7501_payload};

const MAX_OSC_BUFFER_BYTES: usize = 4096;
const MAX_PENDING_STATUS_EVENTS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Normal,
    /// Saw `0x1B` (ESC); waiting for `]` (OSC).
    SawEsc,
    /// Saw `0xC2` in Normal state; waiting to see if next byte is `0x9D` (UTF-8 C1 OSC).
    SawC2Normal,
    /// Inside an OSC sequence (`osc_buf` starts with `ESC ]`, `0x9D`, or `0xC2 0x9D`).
    InOsc,
    /// Inside an OSC sequence and just saw `0x1B`; waiting for `\` (ST), `]` (nested OSC), or ESC.
    InOscSawEsc,
    /// Inside an OSC sequence and just saw `0xC2`; waiting for `0x9C` (UTF-8 C1 ST) or `0x9D`.
    InOscSawC2,
    /// Dropping remainder of an oversized (>4 KiB) OSC 52 sequence until BEL/ST/CAN/SUB.
    DrainingOversizedOsc52,
    /// Inside `DrainingOversizedOsc52` after `0x1B`.
    DrainingOversizedOsc52SawEsc,
    /// Inside `DrainingOversizedOsc52` after `0xC2`.
    DrainingOversizedOsc52SawC2,
}

/// Stateful UTF-8-aware byte-stream filter that strips unsafe OSC 52 clipboard read queries (`?`)
/// across arbitrary chunk boundaries.
#[derive(Debug)]
pub struct Osc52QueryScrubber {
    state: State,
    /// Remaining expected UTF-8 continuation bytes (`0x80..=0xBF`) in current multibyte char.
    utf8_rem: u8,
    osc_buf: Vec<u8>,
    status_events: Vec<PtyStatusUpdate>,
}

impl Default for Osc52QueryScrubber {
    fn default() -> Self {
        Self::new()
    }
}

impl Osc52QueryScrubber {
    /// Creates a new streaming OSC 52 query scrubber.
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: State::Normal,
            utf8_rem: 0,
            osc_buf: Vec::new(),
            status_events: Vec::new(),
        }
    }

    /// Drains any in-memory OSC 7501 program status events extracted during `filter_chunk`.
    #[must_use]
    pub fn take_status_events(&mut self) -> Vec<PtyStatusUpdate> {
        std::mem::take(&mut self.status_events)
    }

    /// Processes a chunk of PTY stdout bytes and returns the scrubbed output bytes.
    #[must_use]
    pub fn filter_chunk(&mut self, input: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(input.len());
        for &b in input {
            self.step_byte(b, &mut out);
        }
        out
    }

    /// Flushes any trailing buffered non-OSC52 bytes when the stream reaches EOF.
    #[must_use]
    pub fn flush(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        match self.state {
            State::SawEsc => out.push(0x1B),
            State::SawC2Normal => out.push(0xC2),
            State::InOsc | State::InOscSawEsc | State::InOscSawC2 => {
                if !is_osc52_clipboard_query(&self.osc_buf) {
                    out.extend_from_slice(&self.osc_buf);
                }
                self.osc_buf.clear();
            }
            State::Normal
            | State::DrainingOversizedOsc52
            | State::DrainingOversizedOsc52SawEsc
            | State::DrainingOversizedOsc52SawC2 => {}
        }
        self.state = State::Normal;
        self.utf8_rem = 0;
        out
    }

    fn step_byte(&mut self, b: u8, out: &mut Vec<u8>) {
        match self.state {
            State::Normal => self.step_normal(b, out),
            State::SawEsc => self.step_saw_esc(b, out),
            State::SawC2Normal => self.step_saw_c2_normal(b, out),
            State::InOsc => self.step_in_osc(b, out),
            State::InOscSawEsc => self.step_in_osc_saw_esc(b, out),
            State::InOscSawC2 => self.step_in_osc_saw_c2(b, out),
            State::DrainingOversizedOsc52 => self.step_draining_osc52(b),
            State::DrainingOversizedOsc52SawEsc => self.step_draining_osc52_esc(b),
            State::DrainingOversizedOsc52SawC2 => self.step_draining_osc52_c2(b),
        }
    }

    fn step_normal(&mut self, b: u8, out: &mut Vec<u8>) {
        if self.utf8_rem > 0 {
            if is_utf8_cont(b) {
                self.utf8_rem -= 1;
                out.push(b);
                return;
            }
            self.utf8_rem = 0;
        }
        if b == 0x1B {
            self.state = State::SawEsc;
        } else if b == 0xC2 {
            self.state = State::SawC2Normal;
        } else if b == 0x9D {
            self.start_osc(&[0x9D]);
        } else {
            self.utf8_rem = utf8_trailing_len(b);
            out.push(b);
        }
    }

    fn step_saw_esc(&mut self, b: u8, out: &mut Vec<u8>) {
        if b == b']' {
            self.start_osc(&[0x1B, b']']);
        } else if b == 0x1B {
            out.push(0x1B);
        } else if b == 0xC2 {
            out.push(0x1B);
            self.state = State::SawC2Normal;
        } else if b == 0x9D {
            out.push(0x1B);
            self.start_osc(&[0x9D]);
        } else {
            out.push(0x1B);
            self.utf8_rem = utf8_trailing_len(b);
            out.push(b);
            self.state = State::Normal;
        }
    }

    fn step_saw_c2_normal(&mut self, b: u8, out: &mut Vec<u8>) {
        if b == 0x9D {
            self.start_osc(&[0xC2, 0x9D]);
        } else if is_utf8_cont(b) {
            out.push(0xC2);
            out.push(b);
            self.state = State::Normal;
        } else {
            out.push(0xC2);
            self.state = State::Normal;
            self.step_normal(b, out);
        }
    }

    fn step_in_osc(&mut self, b: u8, out: &mut Vec<u8>) {
        if self.utf8_rem > 0 {
            if is_utf8_cont(b) {
                self.utf8_rem -= 1;
                self.push_osc_byte(b, out);
                return;
            }
            self.utf8_rem = 0;
        }
        match b {
            0x07 | 0x9C | 0x18 | 0x1A => {
                self.osc_buf.push(b);
                self.finish_osc(out);
            }
            0x1B => {
                self.state = State::InOscSawEsc;
                self.push_osc_byte(b, out);
            }
            0xC2 => {
                self.state = State::InOscSawC2;
                self.push_osc_byte(b, out);
            }
            0x9D => {
                self.finish_osc(out);
                self.start_osc(&[0x9D]);
            }
            _ => {
                self.utf8_rem = utf8_trailing_len(b);
                self.push_osc_byte(b, out);
            }
        }
    }

    fn step_in_osc_saw_esc(&mut self, b: u8, out: &mut Vec<u8>) {
        match b {
            b'\\' | 0x07 | 0x9C | 0x18 | 0x1A => {
                self.osc_buf.push(b);
                self.finish_osc(out);
            }
            b']' => {
                // Previous OSC aborted at the preceding ESC; start fresh OSC.
                let prefix_len = self.osc_buf.len().saturating_sub(1);
                if !is_osc52_clipboard_query(&self.osc_buf[..prefix_len]) {
                    out.extend_from_slice(&self.osc_buf[..prefix_len]);
                }
                self.start_osc(&[0x1B, b']']);
            }
            0x1B => {
                // Keep watching for `ESC ]` or `ESC \` after repeated ESC bytes.
                self.push_osc_byte(b, out);
            }
            0xC2 => {
                self.state = State::InOscSawC2;
                self.push_osc_byte(b, out);
            }
            0x9D => {
                self.finish_osc(out);
                self.start_osc(&[0x9D]);
            }
            _ => {
                self.state = State::InOsc;
                self.utf8_rem = utf8_trailing_len(b);
                self.push_osc_byte(b, out);
            }
        }
    }

    fn step_in_osc_saw_c2(&mut self, b: u8, out: &mut Vec<u8>) {
        if b == 0x9C {
            self.osc_buf.push(b);
            self.finish_osc(out);
        } else if b == 0x9D {
            let prefix_len = self.osc_buf.len().saturating_sub(1);
            if !is_osc52_clipboard_query(&self.osc_buf[..prefix_len]) {
                out.extend_from_slice(&self.osc_buf[..prefix_len]);
            }
            self.start_osc(&[0xC2, 0x9D]);
        } else {
            self.state = State::InOsc;
            if is_utf8_cont(b) {
                self.push_osc_byte(b, out);
            } else {
                self.step_in_osc(b, out);
            }
        }
    }

    fn step_draining_osc52(&mut self, b: u8) {
        if self.utf8_rem > 0 {
            if is_utf8_cont(b) {
                self.utf8_rem -= 1;
                return;
            }
            self.utf8_rem = 0;
        }
        match b {
            0x07 | 0x9C | 0x18 | 0x1A => self.state = State::Normal,
            0x1B => self.state = State::DrainingOversizedOsc52SawEsc,
            0xC2 => self.state = State::DrainingOversizedOsc52SawC2,
            0x9D => self.start_osc(&[0x9D]),
            _ => self.utf8_rem = utf8_trailing_len(b),
        }
    }

    fn step_draining_osc52_esc(&mut self, b: u8) {
        match b {
            b'\\' | 0x07 | 0x9C | 0x18 | 0x1A => self.state = State::Normal,
            b']' => self.start_osc(&[0x1B, b']']),
            0x1B => {}
            0xC2 => self.state = State::DrainingOversizedOsc52SawC2,
            0x9D => self.start_osc(&[0x9D]),
            _ => {
                self.utf8_rem = utf8_trailing_len(b);
                self.state = State::DrainingOversizedOsc52;
            }
        }
    }

    fn step_draining_osc52_c2(&mut self, b: u8) {
        if b == 0x9C {
            self.state = State::Normal;
        } else if b == 0x9D {
            self.start_osc(&[0xC2, 0x9D]);
        } else {
            self.state = State::DrainingOversizedOsc52;
            if !is_utf8_cont(b) {
                self.step_draining_osc52(b);
            }
        }
    }

    fn start_osc(&mut self, introducer: &[u8]) {
        self.osc_buf.clear();
        self.osc_buf.extend_from_slice(introducer);
        self.utf8_rem = 0;
        self.state = State::InOsc;
    }

    fn push_osc_byte(&mut self, b: u8, out: &mut Vec<u8>) {
        self.osc_buf.push(b);
        if self.osc_buf.len() >= MAX_OSC_BUFFER_BYTES {
            self.flush_oversized_osc(out);
        }
    }

    fn finish_osc(&mut self, out: &mut Vec<u8>) {
        if let Some(status) = osc_payload(&self.osc_buf).and_then(parse_osc_7501_payload) {
            if self.status_events.len() >= MAX_PENDING_STATUS_EVENTS {
                self.status_events.remove(0);
            }
            self.status_events.push(status);
        } else if !is_osc52_clipboard_query(&self.osc_buf) {
            out.extend_from_slice(&self.osc_buf);
        }
        self.osc_buf.clear();
        self.utf8_rem = 0;
        self.state = State::Normal;
    }

    fn flush_oversized_osc(&mut self, out: &mut Vec<u8>) {
        let is_52 = is_osc52_or_leading_zero_prefix(&self.osc_buf);
        if is_52 {
            let drain_state = match self.osc_buf.last().copied() {
                Some(0x1B) => State::DrainingOversizedOsc52SawEsc,
                Some(0xC2) => State::DrainingOversizedOsc52SawC2,
                _ => State::DrainingOversizedOsc52,
            };
            self.osc_buf.clear();
            if drain_state != State::DrainingOversizedOsc52 {
                self.utf8_rem = 0;
            }
            self.state = drain_state;
            return;
        }
        // Hold back a trailing ESC or 0xC2 so a following `]` or `0x9D` is still parsed as OSC.
        let trailing = match self.osc_buf.last().copied() {
            Some(0x1B) => Some(State::SawEsc),
            Some(0xC2) => Some(State::SawC2Normal),
            _ => None,
        };
        let emit_len = if trailing.is_some() {
            self.osc_buf.len().saturating_sub(1)
        } else {
            self.osc_buf.len()
        };
        out.extend_from_slice(&self.osc_buf[..emit_len]);
        self.osc_buf.clear();
        if trailing.is_some() {
            self.utf8_rem = 0;
        }
        self.state = trailing.unwrap_or(State::Normal);
    }
}

const fn is_utf8_cont(b: u8) -> bool {
    (b & 0xC0) == 0x80
}

const fn utf8_trailing_len(lead: u8) -> u8 {
    match lead {
        0xC2..=0xDF => 1,
        0xE0..=0xEF => 2,
        0xF0..=0xF4 => 3,
        _ => 0,
    }
}

fn osc_payload(seq: &[u8]) -> Option<&[u8]> {
    let body = seq
        .strip_prefix(b"\x1b]")
        .or_else(|| seq.strip_prefix(&[0xC2, 0x9D]))
        .or_else(|| seq.strip_prefix(&[0x9D]))?;
    let trimmed = if let Some(rest) = body.strip_suffix(b"\x1b\\") {
        rest
    } else if let Some(rest) = body.strip_suffix(&[0xC2, 0x9C]) {
        rest
    } else if matches!(body.last(), Some(0x07 | 0x9C | 0x18 | 0x1A)) {
        &body[..body.len() - 1]
    } else {
        body
    };
    Some(trimmed)
}

fn is_numeric_osc_52(raw_code: &[u8]) -> bool {
    let trimmed = trim_ascii_ws(raw_code);
    if trimmed.is_empty() || !trimmed.iter().all(u8::is_ascii_digit) {
        return false;
    }
    let stripped: Vec<u8> = trimmed.iter().copied().skip_while(|&b| b == b'0').collect();
    stripped.as_slice() == b"52"
}

fn is_osc52_or_leading_zero_prefix(seq: &[u8]) -> bool {
    let Some(payload) = osc_payload(seq) else {
        return false;
    };
    if let Some(semi_idx) = payload.iter().position(|&b| b == b';') {
        return is_numeric_osc_52(&payload[..semi_idx]);
    }
    // No `;` seen yet before 4 KiB limit: treat leading-zero/whitespace-only (or ending with `5`)
    // code prefixes as potential OSC 52 so `ESC ] 0000...52;c;?` cannot evade scrubbing.
    let trimmed = trim_ascii_ws(payload);
    if trimmed.is_empty() || !trimmed.iter().all(u8::is_ascii_digit) {
        return false;
    }
    let rest: Vec<u8> = trimmed.iter().copied().skip_while(|&b| b == b'0').collect();
    matches!(rest.as_slice(), b"" | b"5" | b"52")
}

fn is_osc52_clipboard_query(seq: &[u8]) -> bool {
    let Some(payload) = osc_payload(seq) else {
        return false;
    };
    let mut parts = payload.split(|&b| b == b';');
    let Some(code) = parts.next() else {
        return false;
    };
    if !is_numeric_osc_52(code) {
        return false;
    }
    let Some(_selection) = parts.next() else {
        return false;
    };
    let Some(data) = parts.next() else {
        return false;
    };
    trim_ascii_ws(data) == b"?"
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

#[cfg(test)]
#[path = "pty_osc_filter_tests.rs"]
mod tests;
