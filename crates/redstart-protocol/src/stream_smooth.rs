//! Velocity-smoothed streaming text pacer and exponential-decay scroll-follow math
//! shared across Rust, Android (via `UniFFI`), and Web UI (via golden contract fixtures).

const BASE_CHARS_PER_SEC: f64 = 95.0;
const MIN_CHARS_PER_SEC: f64 = 42.0;
const FLOOR_CHARS_PER_SEC: f64 = 28.0;
const BACKLOG_GAIN_PER_SEC: f64 = 7.5;
const MAX_CHARS_PER_SEC: f64 = 2400.0;
const MAX_SINGLE_WORD_SCAN: usize = 24;
const MIN_FRAME_DT_SECS: f64 = 1.0 / 240.0;
const MAX_FRAME_DT_SECS: f64 = 0.08;
const ARRIVAL_GAP_MIN_SECS: f64 = 0.015;
const ARRIVAL_GAP_MAX_SECS: f64 = 0.75;
const ARRIVAL_EMA_ALPHA: f64 = 0.28;
const ACTIVE_ARRIVAL_WINDOW_MS: u64 = 350;
const CUSHION_SECS: f64 = 0.14;
const MIN_CUSHION_CHARS: f64 = 6.0;
const MAX_CUSHION_CHARS: f64 = 48.0;
const RATE_ACCEL_K: f64 = 12.0;
const RATE_DECEL_K: f64 = 6.5;
const MAX_CARRY_DEBT: f64 = 16.0;
const DRAIN_TARGET_SECS: f64 = 0.2;
const DRAIN_MAX_MS: u64 = 260;
const DRAIN_MIN_CHARS_PER_SEC: f64 = 220.0;

const SCROLL_SNAP_EPSILON_PX: f64 = 1.0;
const SCROLL_TELEPORT_THRESHOLD_PX: f64 = 900.0;
const SCROLL_DAMPING_K: f64 = 18.0;

/// Stateful velocity-smoothed pacer tracking reveal position in UTF-16 code units
/// so offsets match JavaScript and Kotlin `String.length` cleanly without splitting surrogates.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamPacerState {
    pub displayed_len: usize,
    pub carry: f64,
    pub current_rate: f64,
    pub ema_arrival_rate: f64,
    pub last_target_len: usize,
    pub last_arrival_ts_ms: u64,
    pub draining: bool,
    pub drain_started_ms: u64,
}

impl StreamPacerState {
    /// Creates a fresh pacer initialized for `initial_target_len` UTF-16 units at `now_ms`.
    #[must_use]
    pub const fn new(initial_target_len: usize, now_ms: u64) -> Self {
        Self {
            displayed_len: 0,
            carry: 0.0,
            current_rate: BASE_CHARS_PER_SEC,
            ema_arrival_rate: 0.0,
            last_target_len: initial_target_len,
            last_arrival_ts_ms: now_ms,
            draining: false,
            drain_started_ms: 0,
        }
    }
}

/// Returns the UTF-16 code-unit length of `s` (matching JS/Kotlin `String.length`).
#[must_use]
pub fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// Returns the longest valid UTF-8 prefix of `s` whose UTF-16 length does not exceed `max_utf16`.
#[must_use]
pub fn utf16_prefix(s: &str, max_utf16: usize) -> &str {
    let mut u16_acc = 0usize;
    for (byte_idx, ch) in s.char_indices() {
        let ch_u16 = ch.len_utf16();
        if u16_acc + ch_u16 > max_utf16 {
            return &s[..byte_idx];
        }
        u16_acc += ch_u16;
    }
    s
}

/// Snaps `raw_next_u16` forward to the end of the current word/newline within `MAX_SINGLE_WORD_SCAN`
/// UTF-16 units without ever splitting a UTF-16 surrogate pair.
fn snap_forward_to_word_boundary(target: &str, raw_next_u16: usize, total_u16: usize) -> usize {
    if raw_next_u16 >= total_u16 {
        return total_u16;
    }
    let scan_limit = total_u16.min(raw_next_u16 + MAX_SINGLE_WORD_SCAN);
    let mut u16_pos = 0usize;
    let mut fallback_char_boundary = total_u16;
    for ch in target.chars() {
        let next_pos = u16_pos + ch.len_utf16();
        if u16_pos >= raw_next_u16 {
            if fallback_char_boundary == total_u16 {
                fallback_char_boundary = u16_pos;
            }
            if u16_pos >= scan_limit {
                return fallback_char_boundary;
            }
            if matches!(ch, ' ' | '\n' | '\t') {
                return next_pos;
            }
        } else if next_pos > raw_next_u16 {
            // Avoid splitting a 2-unit surrogate pair: land right after it.
            fallback_char_boundary = next_pos;
        }
        u16_pos = next_pos;
    }
    fallback_char_boundary
}

/// Updates the arrival-rate exponential moving average whenever new UTF-16 units arrive.
#[allow(clippy::cast_precision_loss)]
pub fn record_stream_arrival(pacer: &mut StreamPacerState, target_u16_len: usize, now_ms: u64) {
    if target_u16_len <= pacer.last_target_len {
        return;
    }
    let added = (target_u16_len - pacer.last_target_len) as f64;
    if pacer.last_arrival_ts_ms > 0 && now_ms > pacer.last_arrival_ts_ms {
        let gap_secs = ((now_ms - pacer.last_arrival_ts_ms) as f64 / 1000.0)
            .clamp(ARRIVAL_GAP_MIN_SECS, ARRIVAL_GAP_MAX_SECS);
        let instant_rate = (added / gap_secs).clamp(MIN_CHARS_PER_SEC, MAX_CHARS_PER_SEC);
        pacer.ema_arrival_rate = if pacer.ema_arrival_rate == 0.0 {
            instant_rate
        } else {
            pacer.ema_arrival_rate * (1.0 - ARRIVAL_EMA_ALPHA) + instant_rate * ARRIVAL_EMA_ALPHA
        };
    }
    pacer.last_target_len = target_u16_len;
    pacer.last_arrival_ts_ms = now_ms;
}

#[allow(clippy::cast_precision_loss)]
fn compute_target_rate(
    pacer: &mut StreamPacerState,
    backlog: usize,
    now_ms: u64,
    is_streaming: bool,
) -> f64 {
    let backlog_f = backlog as f64;
    if !is_streaming {
        if !pacer.draining {
            pacer.draining = true;
            pacer.drain_started_ms = now_ms;
        }
        let elapsed_secs = now_ms.saturating_sub(pacer.drain_started_ms) as f64 / 1000.0;
        let remaining_secs = (DRAIN_TARGET_SECS - elapsed_secs).max(0.03);
        return (backlog_f / remaining_secs).clamp(DRAIN_MIN_CHARS_PER_SEC, MAX_CHARS_PER_SEC);
    }
    pacer.draining = false;
    let recently_arrived = pacer.last_arrival_ts_ms > 0
        && now_ms.saturating_sub(pacer.last_arrival_ts_ms) < ACTIVE_ARRIVAL_WINDOW_MS;
    let base = if pacer.ema_arrival_rate > 0.0 {
        pacer.ema_arrival_rate.max(MIN_CHARS_PER_SEC)
    } else {
        BASE_CHARS_PER_SEC
    };
    if !recently_arrived {
        return (backlog_f * BACKLOG_GAIN_PER_SEC).clamp(BASE_CHARS_PER_SEC, MAX_CHARS_PER_SEC);
    }
    let cushion = (base * CUSHION_SECS).clamp(MIN_CUSHION_CHARS, MAX_CUSHION_CHARS);
    let excess = backlog_f - cushion;
    if excess >= 0.0 {
        return (base + excess * BACKLOG_GAIN_PER_SEC).clamp(MIN_CHARS_PER_SEC, MAX_CHARS_PER_SEC);
    }
    let fill_ratio = (backlog_f / cushion).clamp(0.0, 1.0);
    (base * (0.45 + 0.55 * fill_ratio)).max(FLOOR_CHARS_PER_SEC)
}

/// Advances `pacer` by `dt_secs` using fractional character credit, EMA arrival-rate cushion,
/// slew-limited velocity smoothing, and word-boundary snapping with overshoot debt accounting.
/// Returns the updated revealed length in UTF-16 code units.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
pub fn step_stream_pacer(
    pacer: &mut StreamPacerState,
    target: &str,
    dt_secs: f64,
    now_ms: u64,
    is_streaming: bool,
) -> usize {
    let total = utf16_len(target);
    if total == 0 {
        pacer.displayed_len = 0;
        pacer.carry = 0.0;
        pacer.draining = false;
        return 0;
    }
    if pacer.displayed_len > total {
        pacer.displayed_len = total;
        pacer.carry = 0.0;
    }
    if pacer.displayed_len >= total {
        pacer.carry = 0.0;
        pacer.draining = false;
        return total;
    }
    if !is_streaming
        && pacer.draining
        && now_ms.saturating_sub(pacer.drain_started_ms) >= DRAIN_MAX_MS
    {
        pacer.displayed_len = total;
        pacer.carry = 0.0;
        pacer.draining = false;
        return total;
    }

    let backlog = total - pacer.displayed_len;
    let safe_dt = dt_secs.clamp(MIN_FRAME_DT_SECS, MAX_FRAME_DT_SECS);
    let target_rate = compute_target_rate(pacer, backlog, now_ms, is_streaming);
    let accel_k = if target_rate > pacer.current_rate {
        RATE_ACCEL_K
    } else {
        RATE_DECEL_K
    };
    let blend = 1.0 - (-accel_k * safe_dt).exp();
    pacer.current_rate += (target_rate - pacer.current_rate) * blend;

    pacer.carry += pacer.current_rate * safe_dt;
    let whole_chars = pacer.carry.floor();
    if whole_chars < 1.0 {
        return pacer.displayed_len;
    }
    pacer.carry -= whole_chars;

    let raw_next = (pacer.displayed_len + whole_chars as usize).min(total);
    let snapped = snap_forward_to_word_boundary(target, raw_next, total);
    let overshoot = snapped.saturating_sub(raw_next);
    if overshoot > 0 {
        pacer.carry = (pacer.carry - overshoot as f64).max(-MAX_CARRY_DEBT);
    }
    pacer.displayed_len = snapped;
    if pacer.displayed_len >= total {
        pacer.carry = 0.0;
        pacer.draining = false;
    }
    pacer.displayed_len
}

/// Computes a single stateless reveal step for `target` advancing on clean word/newline
/// boundaries with adaptive catch-up speed proportional to remaining backlog.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
pub fn advance_stream_reveal_length(displayed_u16: usize, target: &str, dt_secs: f64) -> usize {
    let total = utf16_len(target);
    if total == 0 {
        return 0;
    }
    let clamped = displayed_u16.min(total);
    if clamped >= total {
        return total;
    }
    let backlog = total - clamped;
    let safe_dt = dt_secs.clamp(MIN_FRAME_DT_SECS, MAX_FRAME_DT_SECS);
    let rate = (BASE_CHARS_PER_SEC + backlog as f64 * BACKLOG_GAIN_PER_SEC).min(MAX_CHARS_PER_SEC);
    let step = ((rate * safe_dt).round() as usize).max(1);
    let raw_next = (clamped + step).min(total);
    snap_forward_to_word_boundary(target, raw_next, total)
}

/// Computes one exponential-decay scroll step toward the bottom target.
/// Snaps immediately for sub-pixel remainders (`<= 1 px`) or large teleports (`>= 900 px`).
#[must_use]
pub fn compute_smooth_scroll_step_px(remaining_px: f64, dt_secs: f64) -> f64 {
    if remaining_px <= 0.0 {
        return 0.0;
    }
    if remaining_px <= SCROLL_SNAP_EPSILON_PX || remaining_px >= SCROLL_TELEPORT_THRESHOLD_PX {
        return remaining_px;
    }
    let safe_dt = dt_secs.clamp(MIN_FRAME_DT_SECS, MAX_FRAME_DT_SECS);
    let factor = 1.0 - (-SCROLL_DAMPING_K * safe_dt).exp();
    (remaining_px * factor).max(1.0).min(remaining_px)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pacer_matches_60hz_and_120hz_and_drains_gently() {
        let sample =
            "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu ".repeat(4);
        let total = utf16_len(&sample);
        let mut p60 = StreamPacerState::new(total, 1000);
        let mut p120 = StreamPacerState::new(total, 1000);
        record_stream_arrival(&mut p60, total + 1, 1050);
        record_stream_arrival(&mut p120, total + 1, 1050);
        for i in 1..=18u64 {
            step_stream_pacer(&mut p60, &sample, 1.0 / 60.0, 1050 + (i * 1000) / 60, true);
        }
        for i in 1..=36u64 {
            step_stream_pacer(
                &mut p120,
                &sample,
                1.0 / 120.0,
                1050 + (i * 1000) / 120,
                true,
            );
        }
        let diff = p60.displayed_len.abs_diff(p120.displayed_len);
        assert!(
            diff <= 28,
            "60Hz ({}) vs 120Hz ({}) diverged by {diff}",
            p60.displayed_len,
            p120.displayed_len
        );

        let mut drain = StreamPacerState::new(total, 1000);
        drain.displayed_len = 20;
        let first = step_stream_pacer(&mut drain, &sample, 1.0 / 60.0, 1016, false);
        assert!(first > 20 && first < total);
        let mut t = 1032u64;
        let mut steps = 1usize;
        while drain.displayed_len < total && steps < 30 {
            step_stream_pacer(&mut drain, &sample, 1.0 / 60.0, t, false);
            t += 16;
            steps += 1;
        }
        assert_eq!(drain.displayed_len, total);
        assert!(steps >= 3);
    }

    #[test]
    fn scroll_step_damps_and_snaps_at_bounds() {
        let wrap = compute_smooth_scroll_step_px(28.0, 1.0 / 60.0);
        assert!(wrap > 1.0 && wrap < 28.0);
        assert!((compute_smooth_scroll_step_px(0.8, 1.0 / 60.0) - 0.8).abs() < 1e-9);
        assert!((compute_smooth_scroll_step_px(1200.0, 1.0 / 60.0) - 1200.0).abs() < 1e-9);
    }

    #[test]
    fn surrogate_pairs_are_never_split() {
        let text = "Hi 🚀 world";
        let next = advance_stream_reveal_length(3, text, 1.0 / 60.0);
        let prefix = utf16_prefix(text, next);
        assert!(prefix.starts_with("Hi 🚀"));
    }
}
