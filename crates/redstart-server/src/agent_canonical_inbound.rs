//! Inbound JSON-RPC tracking for [`crate::agent_canonical::CanonicalSessionTracker`].

use std::collections::VecDeque;

use serde_json::Value;

use crate::agent_dialect_config::{
    FastModelTracker, PendingConfigChange, SessionConfigCache, parse_set_config_request,
};
use crate::agent_elicitation::PendingNativeSteer;
use crate::agent_mcp_inject::McpTransport;
use crate::agent_phase2::Phase2State;
use crate::agent_phase3::Phase3State;
use crate::agent_stream_state::CancelledAsyncSteer;
use crate::agent_turn_coord::SteerTransitionGuard;
use crate::mcp_context_tokens::SessionCtxTokenBinding;
use crate::session_cwd::SessionCwdCache;

const MAX_PENDING_CONFIG_REQS: usize = 32;
const MAX_PENDING_STEERS: usize = 16;

#[derive(Default)]
pub(crate) struct CanonicalState {
    pub(crate) default_cwd: Option<String>,
    pub(crate) known_cwds: VecDeque<String>,
    pub(crate) session_cwds: SessionCwdCache,
    pub(crate) is_per_cwd_lister: bool,
    pub(crate) supports_native_steering: bool,
    pub(crate) supports_session_close: bool,
    pub(crate) mcp_transport: McpTransport,
    pub(crate) fast_model: FastModelTracker,
    pub(crate) phase2: Phase2State,
    pub(crate) phase3: Phase3State,
    pub(crate) negotiated_version: u32,
    pub(crate) reset_gen: u64,
    pub(crate) pending_init_ids: Vec<(Value, u32)>,
    pub(crate) pending_new_ids: Vec<(Value, Option<String>)>,
    pub(crate) pending_load_ids: Vec<(Value, String, Option<String>)>,
    pub(crate) pending_config_reqs: Vec<PendingConfigChange>,
    pub(crate) pending_auth_ids: Vec<Value>,
    pub(crate) pending_steer_ids: Vec<PendingNativeSteer>,
    pub(crate) async_steers: crate::agent_stream_state::AsyncSteerTracker,
    pub(crate) tool_outputs: crate::agent_stream_state::ToolOutputAccumulator,
    pub(crate) pending_prompt_ids: Vec<(Value, String, bool)>,
    pub(crate) configs: SessionConfigCache,
    pub(crate) ctx_binding: SessionCtxTokenBinding,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct InboundTrackFlags {
    pub(crate) notify_prompt_on_reset: bool,
    pub(crate) defer_close_token_revoke: bool,
}

pub(crate) fn track_inbound_rpc(
    guard: &mut CanonicalState,
    method: &str,
    value: &Value,
    resolved_cwd: Option<String>,
    line: &str,
    steer_ctx: &mut Option<(u64, SteerTransitionGuard)>,
    flags: InboundTrackFlags,
) -> (Option<CancelledAsyncSteer>, Option<(String, u64)>) {
    let id = value
        .get("id")
        .filter(|v| matches!(v, Value::Number(_) | Value::String(_)))
        .cloned();
    let extract_sid = || {
        value
            .get("params")
            .and_then(|p| p.get("sessionId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    match method {
        "initialize" => {
            if let Some(req_id) = id {
                let negotiated = crate::agent_dialect::negotiate_canonical_version(
                    &crate::agent_dialect::extract_client_canonical_versions(line),
                );
                guard.negotiated_version = negotiated;
                push_bounded(
                    &mut guard.pending_init_ids,
                    (req_id, negotiated),
                    MAX_PENDING_CONFIG_REQS,
                );
            }
        }
        "session/new" | "session/fork" => {
            if let Some(req_id) = id {
                push_bounded(
                    &mut guard.pending_new_ids,
                    (req_id, resolved_cwd),
                    MAX_PENDING_CONFIG_REQS,
                );
            }
        }
        "session/load" | "session/resume" => {
            if let (Some(req_id), Some(sid)) = (id, extract_sid()) {
                push_bounded(
                    &mut guard.pending_load_ids,
                    (req_id, sid, resolved_cwd),
                    MAX_PENDING_CONFIG_REQS,
                );
            }
        }
        "session/prompt" => {
            if let (Some(req_id), Some(sid)) = (id, extract_sid()) {
                let stale = guard
                    .async_steers
                    .remove(&sid)
                    .map(CancelledAsyncSteer::superseded);
                push_bounded(
                    &mut guard.pending_prompt_ids,
                    (req_id, sid, flags.notify_prompt_on_reset),
                    MAX_PENDING_CONFIG_REQS,
                );
                return (stale, None);
            }
        }
        "session/cancel" => {
            if let Some(sid) = extract_sid() {
                return (
                    guard
                        .async_steers
                        .remove(&sid)
                        .map(CancelledAsyncSteer::cancelled),
                    None,
                );
            }
        }
        "session/close" => {
            if let Some(sid) = extract_sid() {
                let close_ctx = if flags.defer_close_token_revoke {
                    Some((sid.clone(), guard.ctx_binding.current_seq()))
                } else {
                    guard.ctx_binding.revoke_for_session(&sid);
                    None
                };
                return (
                    guard
                        .async_steers
                        .remove(&sid)
                        .map(CancelledAsyncSteer::cancelled),
                    close_ctx,
                );
            }
        }
        "authenticate" | "_session/steering" | "session/set_config_option" => {
            return (
                track_inbound_aux_rpc(guard, method, id, value, line, steer_ctx),
                None,
            );
        }
        _ => {}
    }
    (None, None)
}

fn track_inbound_aux_rpc(
    guard: &mut CanonicalState,
    method: &str,
    id: Option<Value>,
    value: &Value,
    line: &str,
    steer_ctx: &mut Option<(u64, SteerTransitionGuard)>,
) -> Option<CancelledAsyncSteer> {
    match method {
        "authenticate" => {
            if let Some(req_id) = id {
                push_bounded(&mut guard.pending_auth_ids, req_id, MAX_PENDING_CONFIG_REQS);
            }
        }
        "_session/steering" => {
            if let Some(req_id) = id {
                let (expected_preempt_gen, steer_guard) = steer_ctx.take().unzip();
                let pending = crate::agent_elicitation::build_pending_native_steer(
                    req_id,
                    value,
                    expected_preempt_gen,
                    steer_guard,
                );
                return push_bounded_returning(
                    &mut guard.pending_steer_ids,
                    pending,
                    MAX_PENDING_STEERS,
                )
                .map(|evicted| CancelledAsyncSteer {
                    req_id: evicted.req_id,
                    steer_guard: evicted.steer_guard,
                    mark_cancelled: true,
                });
            }
        }
        "session/set_config_option" => {
            if let Some(req) = parse_set_config_request(line) {
                push_bounded(
                    &mut guard.pending_config_reqs,
                    PendingConfigChange {
                        req_id: req.req_id,
                        session_id: req.session_id,
                        config_id: req.config_id,
                        value: req.value,
                        fallback_sent: false,
                        is_fast_model_rpc: false,
                    },
                    MAX_PENDING_CONFIG_REQS,
                );
            }
        }
        _ => {}
    }
    None
}

fn push_bounded<T>(vec: &mut Vec<T>, item: T, max: usize) {
    let _ = push_bounded_returning(vec, item, max);
}

fn push_bounded_returning<T>(vec: &mut Vec<T>, item: T, max: usize) -> Option<T> {
    let evicted = (vec.len() >= max).then(|| vec.remove(0));
    vec.push(item);
    evicted
}
