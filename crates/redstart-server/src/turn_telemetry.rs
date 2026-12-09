//! Per-turn generation telemetry tracking (`tok/s`, TTFT, phase durations, 24-bucket throughput
//! sparkline, and exact ACP vs estimated token/cache/cost breakdown).

use std::collections::{HashMap, HashSet};

use redstart_protocol::{ContextUsage, parse_context_usage};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::turn_telemetry_store::extract_model_id;
pub use crate::turn_telemetry_store::{TurnFinishMeta, TurnTelemetryRecord};

const MAX_TRACKED_SESSIONS: usize = 512;
const MAX_SPARKLINE_BUCKETS: usize = 24;
const MAX_RAW_CHUNK_SAMPLES: usize = 256;
const MAX_TRACKED_TOOL_IDS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActivePhase {
    Prefill,
    Thinking,
    Streaming,
    Tool,
}

#[derive(Debug, Clone, Copy)]
struct ChunkSample {
    offset_ms: i64,
    chars: u64,
}

struct ActiveTurnTelemetry {
    agent_id: Option<String>,
    model_id: Option<String>,
    started_at_ms: i64,
    first_token_at_ms: Option<i64>,
    phase: ActivePhase,
    phase_started_ms: i64,
    thinking_ms: i64,
    streaming_ms: i64,
    tool_ms: i64,
    open_tools: HashSet<String>,
    seen_tools: HashSet<String>,
    thought_chars: u64,
    text_chars: u64,
    has_visible_text: bool,
    usage: ContextUsage,
    has_exact_output: bool,
    samples: Vec<ChunkSample>,
    last_touch: u64,
}

impl ActiveTurnTelemetry {
    fn new(agent_id: Option<String>, now_ms: i64, touch: u64) -> Self {
        Self {
            agent_id,
            model_id: None,
            started_at_ms: now_ms,
            first_token_at_ms: None,
            phase: ActivePhase::Prefill,
            phase_started_ms: now_ms,
            thinking_ms: 0,
            streaming_ms: 0,
            tool_ms: 0,
            open_tools: HashSet::new(),
            seen_tools: HashSet::new(),
            thought_chars: 0,
            text_chars: 0,
            has_visible_text: false,
            usage: ContextUsage::default(),
            has_exact_output: false,
            samples: Vec::new(),
            last_touch: touch,
        }
    }

    fn transition_phase(&mut self, next: ActivePhase, now_ms: i64) {
        let elapsed = now_ms.saturating_sub(self.phase_started_ms).max(0);
        match self.phase {
            ActivePhase::Prefill => {}
            ActivePhase::Thinking => self.thinking_ms = self.thinking_ms.saturating_add(elapsed),
            ActivePhase::Streaming => self.streaming_ms = self.streaming_ms.saturating_add(elapsed),
            ActivePhase::Tool => self.tool_ms = self.tool_ms.saturating_add(elapsed),
        }
        self.phase = next;
        self.phase_started_ms = now_ms;
    }

    fn record_sample(&mut self, now_ms: i64, chars: u64) {
        if chars == 0 {
            return;
        }
        let offset_ms = now_ms.saturating_sub(self.started_at_ms).max(0);
        if self.samples.len() >= MAX_RAW_CHUNK_SAMPLES {
            // Coalesce adjacent pairs in place so raw sample storage stays strictly bounded.
            let mut compacted = Vec::with_capacity(MAX_RAW_CHUNK_SAMPLES / 2 + 1);
            let mut iter = self.samples.iter().copied();
            while let Some(a) = iter.next() {
                if let Some(b) = iter.next() {
                    compacted.push(ChunkSample {
                        offset_ms: b.offset_ms,
                        chars: a.chars.saturating_add(b.chars),
                    });
                } else {
                    compacted.push(a);
                }
            }
            self.samples = compacted;
        }
        self.samples.push(ChunkSample { offset_ms, chars });
    }
}

/// Per-session live turn telemetry accumulator owned by the sequential indexer task.
#[derive(Default)]
pub(crate) struct TurnTelemetryTracker {
    active: HashMap<String, ActiveTurnTelemetry>,
    touch_seq: u64,
}

impl TurnTelemetryTracker {
    fn next_touch(&mut self) -> u64 {
        self.touch_seq = self.touch_seq.wrapping_add(1);
        self.touch_seq
    }

    fn evict_if_full(&mut self, sid: &str) {
        if !self.active.contains_key(sid)
            && self.active.len() >= MAX_TRACKED_SESSIONS
            && let Some(oldest) = self
                .active
                .iter()
                .min_by_key(|(_, st)| st.last_touch)
                .map(|(k, _)| k.clone())
        {
            self.active.remove(&oldest);
        }
    }

    fn get_or_start(
        &mut self,
        sid: &str,
        agent_id: Option<&str>,
        now_ms: i64,
    ) -> &mut ActiveTurnTelemetry {
        let touch = self.next_touch();
        self.evict_if_full(sid);
        let entry = self.active.entry(sid.to_owned()).or_insert_with(|| {
            ActiveTurnTelemetry::new(agent_id.map(str::to_owned), now_ms, touch)
        });
        if entry.agent_id.is_none()
            && let Some(aid) = agent_id.map(str::trim).filter(|s| !s.is_empty())
        {
            entry.agent_id = Some(aid.to_owned());
        }
        entry.last_touch = touch;
        entry
    }

    pub(crate) fn on_prompt_started(&mut self, sid: &str, agent_id: Option<&str>, now_ms: i64) {
        if sid.trim().is_empty() {
            return;
        }
        let touch = self.next_touch();
        self.evict_if_full(sid);
        self.active.insert(
            sid.to_owned(),
            ActiveTurnTelemetry::new(agent_id.map(str::to_owned), now_ms, touch),
        );
    }

    pub(crate) fn on_thought_chunk(
        &mut self,
        sid: &str,
        agent_id: Option<&str>,
        delta: &str,
        now_ms: i64,
    ) {
        if delta.is_empty() {
            return;
        }
        let st = self.get_or_start(sid, agent_id, now_ms);
        if st.first_token_at_ms.is_none() {
            st.first_token_at_ms = Some(now_ms);
        }
        if st.phase != ActivePhase::Thinking {
            st.transition_phase(ActivePhase::Thinking, now_ms);
        }
        let chars = u64::try_from(delta.chars().count()).unwrap_or(0);
        st.thought_chars = st.thought_chars.saturating_add(chars);
        st.record_sample(now_ms, chars);
    }

    pub(crate) fn on_text_chunk(
        &mut self,
        sid: &str,
        agent_id: Option<&str>,
        delta: &str,
        now_ms: i64,
    ) {
        if delta.is_empty() {
            return;
        }
        let st = self.get_or_start(sid, agent_id, now_ms);
        if st.first_token_at_ms.is_none() {
            st.first_token_at_ms = Some(now_ms);
        }
        if st.phase != ActivePhase::Streaming {
            st.transition_phase(ActivePhase::Streaming, now_ms);
        }
        let chars = u64::try_from(delta.chars().count()).unwrap_or(0);
        st.text_chars = st.text_chars.saturating_add(chars);
        if !delta.trim().is_empty() {
            st.has_visible_text = true;
        }
        st.record_sample(now_ms, chars);
    }

    pub(crate) fn on_tool_update(
        &mut self,
        sid: &str,
        agent_id: Option<&str>,
        tool_call_id: &str,
        status: &str,
        now_ms: i64,
    ) {
        if tool_call_id.trim().is_empty() {
            return;
        }
        let st = self.get_or_start(sid, agent_id, now_ms);
        if st.seen_tools.len() < MAX_TRACKED_TOOL_IDS {
            st.seen_tools.insert(tool_call_id.to_owned());
        }
        let is_terminal = matches!(
            status.trim().to_ascii_lowercase().as_str(),
            "completed" | "failed" | "error" | "cancelled" | "canceled"
        );
        if is_terminal {
            st.open_tools.remove(tool_call_id);
            if st.open_tools.is_empty() && st.phase == ActivePhase::Tool {
                st.transition_phase(ActivePhase::Prefill, now_ms);
            }
        } else {
            if st.open_tools.len() < MAX_TRACKED_TOOL_IDS {
                st.open_tools.insert(tool_call_id.to_owned());
            }
            if st.phase != ActivePhase::Tool {
                st.transition_phase(ActivePhase::Tool, now_ms);
            }
        }
    }

    pub(crate) fn on_finish_meta(&mut self, sid: &str, meta: TurnFinishMeta) {
        let Some(st) = self.active.get_mut(sid) else {
            return;
        };
        if let Some(model) = meta.model_id {
            st.model_id = Some(model);
        }
        if let Some(usage) = meta.usage {
            if usage.output_tokens.is_some() {
                st.has_exact_output = true;
            }
            st.usage.merge(&usage);
        }
    }

    pub(crate) fn on_usage_frame(&mut self, sid: &str, val: &Value) {
        let Some(st) = self.active.get_mut(sid) else {
            return;
        };
        if let Some(model) = extract_model_id(val) {
            st.model_id = Some(model);
        }
        if let Some(parsed) = parse_context_usage(val) {
            if parsed.output_tokens.is_some() {
                st.has_exact_output = true;
            }
            st.usage.merge(&parsed);
        }
    }

    pub(crate) fn clear_session(&mut self, sid: &str) {
        self.active.remove(sid);
    }

    pub(crate) fn finish_turn(
        &mut self,
        sid: &str,
        agent_id: Option<&str>,
        stop_reason: &str,
        now_ms: i64,
    ) -> Option<TurnTelemetryRecord> {
        let mut st = self.active.remove(sid)?;
        if !st.has_visible_text {
            return None;
        }
        st.transition_phase(ActivePhase::Prefill, now_ms);
        let duration_ms = now_ms.saturating_sub(st.started_at_ms).max(1);
        let ttft_ms = st
            .first_token_at_ms
            .map(|first| first.saturating_sub(st.started_at_ms).max(0));
        let est_thought = chars_to_est_tokens(st.thought_chars);
        let est_text = chars_to_est_tokens(st.text_chars);
        let is_estimated = !st.has_exact_output;
        let thought_tokens = st
            .usage
            .thought_tokens
            .map_or(est_thought, u64_to_i64_clamped);
        let output_tokens = st.usage.output_tokens.map_or(est_text, u64_to_i64_clamped);
        let generated_tokens = output_tokens
            .saturating_add(
                if st.has_exact_output && st.usage.thought_tokens.is_some() {
                    // Only add thought tokens separately when not already folded into output_tokens.
                    thought_tokens
                } else if is_estimated {
                    thought_tokens
                } else {
                    0
                },
            )
            .max(0);

        let active_gen_ms = st.thinking_ms.saturating_add(st.streaming_ms);
        let active_tps_x10 = compute_tps_x10(generated_tokens, active_gen_ms);
        let e2e_tps_x10 = compute_tps_x10(generated_tokens, duration_ms);

        let est_total_tokens = est_thought.saturating_add(est_text).max(1);
        let scale = compute_token_scale(is_estimated, generated_tokens, est_total_tokens);
        let sparkline_tps_x10 = build_sparkline_tps_x10(&st.samples, duration_ms, scale);

        let resolved_agent = st.agent_id.or_else(|| {
            agent_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        });
        let clean_reason = crate::run_types::sanitize_run_summary(stop_reason, 64);

        Some(TurnTelemetryRecord {
            id: 0,
            session_id: sid.to_owned(),
            turn_index: 0,
            agent_id: resolved_agent,
            model_id: st.model_id,
            stop_reason: (!clean_reason.is_empty()).then_some(clean_reason),
            started_at_ms: st.started_at_ms,
            completed_at_ms: now_ms,
            ttft_ms,
            duration_ms,
            thinking_ms: st.thinking_ms,
            streaming_ms: st.streaming_ms,
            tool_ms: st.tool_ms,
            tool_count: i64::try_from(st.seen_tools.len()).unwrap_or(0),
            input_tokens: st.usage.input_tokens.map(u64_to_i64_clamped),
            output_tokens,
            thought_tokens,
            cached_read_tokens: st.usage.cached_read_tokens.map(u64_to_i64_clamped),
            cached_write_tokens: st.usage.cached_write_tokens.map(u64_to_i64_clamped),
            cost_amount: st.usage.cost_amount,
            cost_currency: st.usage.cost_currency,
            is_estimated,
            active_tps_x10,
            e2e_tps_x10,
            sparkline_tps_x10,
        })
    }
}

fn chars_to_est_tokens(chars: u64) -> i64 {
    if chars == 0 {
        0
    } else {
        u64_to_i64_clamped(chars.div_ceil(4))
    }
}

fn u64_to_i64_clamped(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn compute_tps_x10(tokens: i64, elapsed_ms: i64) -> Option<i64> {
    if tokens <= 0 || elapsed_ms < 40 {
        return None;
    }
    let tps_x10 = ((tokens as f64) * 10_000.0 / (elapsed_ms as f64)).round();
    if !tps_x10.is_finite() || tps_x10 <= 0.0 {
        return None;
    }
    Some((tps_x10 as i64).clamp(1, 100_000))
}

#[allow(clippy::cast_precision_loss)]
fn compute_token_scale(is_estimated: bool, generated_tokens: i64, est_total_tokens: i64) -> f64 {
    if is_estimated || generated_tokens <= 0 {
        1.0
    } else {
        (generated_tokens as f64) / (est_total_tokens.max(1) as f64)
    }
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn build_sparkline_tps_x10(samples: &[ChunkSample], duration_ms: i64, scale: f64) -> Vec<i64> {
    if samples.len() < 2 {
        return Vec::new();
    }
    let first_ms = samples.first().map_or(0, |s| s.offset_ms);
    let last_ms = samples
        .last()
        .map_or(duration_ms, |s| s.offset_ms)
        .max(first_ms + 1);
    let span_ms = last_ms.saturating_sub(first_ms).max(1);
    let bucket_count = samples.len().clamp(4, MAX_SPARKLINE_BUCKETS);
    let mut bucket_chars = vec![0u64; bucket_count];
    for s in samples {
        let rel = s.offset_ms.saturating_sub(first_ms).max(0);
        let idx_f = ((rel as f64) / (span_ms as f64)) * ((bucket_count - 1) as f64);
        let idx = (idx_f.max(0.0).round() as usize).min(bucket_count - 1);
        bucket_chars[idx] = bucket_chars[idx].saturating_add(s.chars);
    }
    let bucket_ms = ((span_ms as f64) / (bucket_count as f64)).max(25.0);
    bucket_chars
        .into_iter()
        .map(|chars| {
            let est_tok = (chars as f64) / 4.0 * scale;
            let tps_x10 = (est_tok * 10_000.0 / bucket_ms).round();
            if tps_x10.is_finite() && tps_x10 > 0.0 {
                (tps_x10 as i64).clamp(0, 100_000)
            } else {
                0
            }
        })
        .collect()
}

/// Broadcasts a completed turn's telemetry record to connected Web UI and Android clients.
pub(crate) fn broadcast_turn_telemetry(
    phone_action_tx: &broadcast::Sender<String>,
    record: &TurnTelemetryRecord,
) {
    let frame = json!({
        "jsonrpc": "2.0",
        "method": "redstart/phone_action",
        "params": {
            "action": "turn_telemetry",
            "sessionId": record.session_id,
            "telemetry": record
        }
    });
    let _ = phone_action_tx.send(frame.to_string());
}

/// Persists a finished turn's telemetry to SQLite if any visible output was captured.
pub(crate) async fn persist_turn_telemetry(
    tracker: &mut TurnTelemetryTracker,
    db: &crate::db::ServerDb,
    sid: &str,
    agent_id: Option<&str>,
    stop_reason: &str,
) -> Option<TurnTelemetryRecord> {
    let now_ms = crate::db_attention::now_epoch_millis();
    let rec = tracker.finish_turn(sid, agent_id, stop_reason, now_ms)?;
    crate::turn_telemetry_store::insert_turn_telemetry(db.pool(), rec)
        .await
        .ok()
}

/// Persists and broadcasts a finished turn's telemetry if any visible output was captured.
pub(crate) async fn persist_and_broadcast_turn_telemetry(
    tracker: &mut TurnTelemetryTracker,
    db: &crate::db::ServerDb,
    phone_action_tx: &broadcast::Sender<String>,
    sid: &str,
    agent_id: Option<&str>,
    stop_reason: &str,
) {
    if let Some(saved) = persist_turn_telemetry(tracker, db, sid, agent_id, stop_reason).await {
        broadcast_turn_telemetry(phone_action_tx, &saved);
    }
}
