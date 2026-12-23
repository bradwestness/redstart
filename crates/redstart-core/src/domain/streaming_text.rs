//! `UniFFI` exports for shared streaming text pacing, smooth scroll-follow math,
//! optimistic Markdown healing, and frozen-prefix boundary splitting.

use std::sync::{Arc, Mutex};

use redstart_protocol::stream_smooth::{
    StreamPacerState, advance_stream_reveal_length, compute_smooth_scroll_step_px,
    record_stream_arrival, step_stream_pacer, utf16_len, utf16_prefix,
};
use redstart_protocol::streaming_markdown::{
    FrozenMarkdownSplit, heal_streaming_markdown as protocol_heal_streaming_markdown,
    split_frozen_markdown_prefix as protocol_split_frozen_markdown_prefix,
    split_frozen_structured_prefix as protocol_split_frozen_structured_prefix,
};

/// Committed immutable prefix + active streaming tail exported over `UniFFI`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreFrozenMarkdownSplit {
    pub prefix: String,
    pub tail: String,
}

impl From<FrozenMarkdownSplit> for CoreFrozenMarkdownSplit {
    fn from(value: FrozenMarkdownSplit) -> Self {
        Self {
            prefix: value.prefix,
            tail: value.tail,
        }
    }
}

/// Optimistically heals incomplete trailing Markdown syntax during active streaming.
#[uniffi::export]
#[must_use]
pub fn heal_streaming_markdown(raw: &str) -> String {
    protocol_heal_streaming_markdown(raw)
}

/// Splits streaming Markdown at the last immutable blank-line boundary (outside fences/math/lists).
#[uniffi::export]
#[must_use]
pub fn split_frozen_markdown_prefix(raw: &str) -> CoreFrozenMarkdownSplit {
    protocol_split_frozen_markdown_prefix(raw).into()
}

/// Splits streaming Markdown immediately after the last closed structured block + blank line.
#[uniffi::export]
#[must_use]
pub fn split_frozen_structured_prefix(raw: &str) -> CoreFrozenMarkdownSplit {
    protocol_split_frozen_structured_prefix(raw).into()
}

/// Computes one exponential-decay scroll step toward the bottom target.
#[uniffi::export]
#[must_use]
#[allow(clippy::cast_possible_truncation)]
pub fn compute_smooth_scroll_step(remaining_px: f32, dt_secs: f64) -> f32 {
    compute_smooth_scroll_step_px(f64::from(remaining_px), dt_secs) as f32
}

/// Computes a single stateless word-boundary reveal step in UTF-16 code units.
#[uniffi::export]
#[must_use]
#[allow(clippy::cast_possible_truncation)]
pub fn advance_streaming_length(displayed_u16: u32, target: &str, dt_secs: f64) -> u32 {
    advance_stream_reveal_length(displayed_u16 as usize, target, dt_secs).min(u32::MAX as usize)
        as u32
}

struct CoreStreamPacerInner {
    target: String,
    target_u16_len: usize,
    pacer: StreamPacerState,
}

/// Stateful velocity-smoothed streaming text pacer shared via `UniFFI`.
///
/// Storing the target string inside Rust avoids marshaling the full message across JNI on
/// every 60/120 Hz frame: callers invoke `sync_target` only when new chunks arrive and call
/// `step_frame` on animation frames to receive the updated UTF-16 reveal offset.
#[derive(uniffi::Object)]
pub struct CoreStreamPacer {
    inner: Mutex<CoreStreamPacerInner>,
}

#[uniffi::export]
impl CoreStreamPacer {
    /// Creates a new pacer initialized for `initial_target` at `now_ms`.
    #[uniffi::constructor]
    #[must_use]
    pub fn new(initial_target: String, is_streaming: bool, now_ms: u64) -> Arc<Self> {
        let total = utf16_len(&initial_target);
        let initial_displayed = if is_streaming {
            advance_stream_reveal_length(0, &initial_target, 1.0 / 60.0)
        } else {
            total
        };
        let mut pacer = StreamPacerState::new(total, now_ms);
        pacer.displayed_len = initial_displayed;
        Arc::new(Self {
            inner: Mutex::new(CoreStreamPacerInner {
                target: initial_target,
                target_u16_len: total,
                pacer,
            }),
        })
    }

    /// Creates a new pacer seeded with `initial_displayed_u16` characters already visible so
    /// switching into or scrolling back to an in-progress turn never re-streams already-seen text.
    #[uniffi::constructor]
    #[must_use]
    pub fn new_seeded(
        initial_target: String,
        initial_displayed_u16: u32,
        is_streaming: bool,
        now_ms: u64,
    ) -> Arc<Self> {
        let total = utf16_len(&initial_target);
        let initial_displayed = if is_streaming {
            utf16_len(utf16_prefix(
                &initial_target,
                (initial_displayed_u16 as usize).min(total),
            ))
        } else {
            total
        };
        let mut pacer = StreamPacerState::new(total, now_ms);
        pacer.displayed_len = initial_displayed;
        Arc::new(Self {
            inner: Mutex::new(CoreStreamPacerInner {
                target: initial_target,
                target_u16_len: total,
                pacer,
            }),
        })
    }

    /// Synchronizes an updated target string from the host stream and returns the current
    /// UTF-16 revealed offset (snapping immediately on divergence, cold items, or post-turn syncs).
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn sync_target(
        &self,
        next_text: String,
        ever_streamed: bool,
        is_streaming: bool,
        now_ms: u64,
    ) -> u32 {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let next_u16 = utf16_len(&next_text);
        let prev_displayed = guard.pacer.displayed_len.min(guard.target_u16_len);
        let prev_prefix = utf16_prefix(&guard.target, prev_displayed);
        let diverged = next_u16 < prev_displayed || !next_text.starts_with(prev_prefix);
        let post_turn_silent_sync =
            !is_streaming && !guard.pacer.draining && prev_displayed >= guard.target_u16_len;

        if diverged || !ever_streamed || post_turn_silent_sync {
            guard.pacer.displayed_len = next_u16;
            guard.pacer.carry = 0.0;
            guard.pacer.draining = false;
            guard.pacer.last_target_len = next_u16;
            guard.pacer.last_arrival_ts_ms = now_ms;
        } else {
            record_stream_arrival(&mut guard.pacer, next_u16, now_ms);
        }
        guard.target = next_text;
        guard.target_u16_len = next_u16;
        guard.pacer.displayed_len.min(u32::MAX as usize) as u32
    }

    /// Advances the pacer by one frame (`dt_secs`) at `now_ms` and returns the new UTF-16 offset.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn step_frame(&self, dt_secs: f64, now_ms: u64, is_streaming: bool) -> u32 {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let target = std::mem::take(&mut guard.target);
        let next = step_stream_pacer(&mut guard.pacer, &target, dt_secs, now_ms, is_streaming);
        guard.target = target;
        next.min(u32::MAX as usize) as u32
    }

    /// Returns the currently revealed length in UTF-16 code units.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn displayed_len(&self) -> u32 {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.pacer.displayed_len.min(u32::MAX as usize) as u32
    }

    /// Returns the stored target string length in UTF-16 code units.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn target_len(&self) -> u32 {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.target_u16_len.min(u32::MAX as usize) as u32
    }

    /// Clears the draining flag once the caller has settled at the end of a turn.
    pub fn clear_draining(&self) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.pacer.draining = false;
    }
}
