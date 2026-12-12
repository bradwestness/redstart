use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Context window, per-turn token breakdown, optional cost, and optional provider rate-limit
/// telemetry reported by an ACP agent.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ContextUsage {
    pub used_tokens: u64,
    pub max_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_write_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_amount: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_currency: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_utilization: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_resets_at: Option<String>,
}

impl ContextUsage {
    /// Merges newer partial telemetry into `self` without clobbering known context-window bounds
    /// (for example when `session/prompt` `result.usage` omits `size` right after `usage_update`).
    pub fn merge(&mut self, incoming: &Self) {
        if incoming.used_tokens > 0 || incoming.max_tokens > 0 {
            self.used_tokens = incoming.used_tokens;
        }
        if incoming.max_tokens > 0 {
            self.max_tokens = incoming.max_tokens;
        }
        if incoming.input_tokens.is_some() {
            self.input_tokens = incoming.input_tokens;
        }
        if incoming.output_tokens.is_some() {
            self.output_tokens = incoming.output_tokens;
        }
        if incoming.thought_tokens.is_some() {
            self.thought_tokens = incoming.thought_tokens;
        }
        if incoming.cached_read_tokens.is_some() {
            self.cached_read_tokens = incoming.cached_read_tokens;
        }
        if incoming.cached_write_tokens.is_some() {
            self.cached_write_tokens = incoming.cached_write_tokens;
        }
        if incoming.cost_amount.is_some() {
            self.cost_amount = incoming.cost_amount;
        }
        if incoming.cost_currency.is_some() {
            self.cost_currency.clone_from(&incoming.cost_currency);
        }
        if incoming.rate_limit_label.is_some() {
            self.rate_limit_label.clone_from(&incoming.rate_limit_label);
        }
        if incoming.rate_limit_status.is_some() {
            self.rate_limit_status
                .clone_from(&incoming.rate_limit_status);
        }
        if incoming.rate_limit_utilization.is_some() {
            self.rate_limit_utilization = incoming.rate_limit_utilization;
        }
        if incoming.rate_limit_resets_at.is_some() {
            self.rate_limit_resets_at
                .clone_from(&incoming.rate_limit_resets_at);
        }
    }
}

fn extract_cost_fields(obj: &Value) -> (Option<f64>, Option<String>) {
    let Some(cost) = obj.get("cost").and_then(Value::as_object) else {
        return (None, None);
    };
    let amount = cost
        .get("amount")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0);
    let currency = cost
        .get("currency")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    (amount, currency)
}

#[derive(Default)]
struct RateLimitFields {
    label: Option<String>,
    status: Option<String>,
    utilization: Option<f64>,
    resets_at: Option<String>,
}

fn normalize_utilization(raw: f64, is_percent: bool) -> Option<f64> {
    if !raw.is_finite() || raw < 0.0 {
        return None;
    }
    let normalized = if is_percent || (raw > 1.0 && raw <= 100.0) {
        raw / 100.0
    } else {
        raw
    };
    Some(normalized.clamp(0.0, 1.0))
}

fn value_as_string(v: &Value) -> Option<String> {
    if let Some(s) = v.as_str() {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    if let Some(n) = v.as_i64() {
        return Some(n.to_string());
    }
    None
}

fn parse_rate_limit_obj(obj: &Value) -> RateLimitFields {
    let label = obj
        .get("rateLimitType")
        .or_else(|| obj.get("window"))
        .or_else(|| obj.get("label"))
        .or_else(|| obj.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let status = obj
        .get("status")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let utilization = obj
        .get("utilization")
        .and_then(Value::as_f64)
        .and_then(|v| normalize_utilization(v, false))
        .or_else(|| {
            obj.get("usedPercent")
                .or_else(|| obj.get("used_percent"))
                .and_then(Value::as_f64)
                .and_then(|v| normalize_utilization(v, true))
        });
    let resets_at = obj
        .get("resetsAt")
        .or_else(|| obj.get("resets_at"))
        .and_then(value_as_string);
    RateLimitFields {
        label,
        status,
        utilization,
        resets_at,
    }
}

fn extract_rate_limit_from_meta(meta: &Value) -> RateLimitFields {
    for key in [
        "_claude/rateLimit",
        "claude/rateLimit",
        "rateLimit",
        "rate_limit",
    ] {
        if let Some(rl) = meta.get(key).filter(|v| v.is_object()) {
            let parsed = parse_rate_limit_obj(rl);
            if parsed.utilization.is_some() || parsed.status.is_some() || parsed.resets_at.is_some()
            {
                return parsed;
            }
        }
    }
    RateLimitFields::default()
}

fn parse_usage_fields(
    obj: &Value,
    cost_fallback: Option<&Value>,
    rl: RateLimitFields,
    allow_partial: bool,
) -> Option<ContextUsage> {
    let input_tokens = obj.get("inputTokens").and_then(Value::as_u64);
    let output_tokens = obj.get("outputTokens").and_then(Value::as_u64);
    let thought_tokens = obj
        .get("thoughtTokens")
        .or_else(|| obj.get("reasoningTokens"))
        .and_then(Value::as_u64);
    let cached_read_tokens = obj.get("cachedReadTokens").and_then(Value::as_u64);
    let cached_write_tokens = obj.get("cachedWriteTokens").and_then(Value::as_u64);
    let used_opt = obj
        .get("used")
        .or_else(|| obj.get("totalTokens"))
        .and_then(Value::as_u64)
        .or(input_tokens);
    let max_tokens = obj
        .get("contextWindow")
        .and_then(Value::as_u64)
        .or_else(|| obj.get("size").and_then(Value::as_u64))
        .unwrap_or(0);
    let (cost_amount, cost_currency) = {
        let from_obj = extract_cost_fields(obj);
        if from_obj.0.is_some() {
            from_obj
        } else if let Some(fb) = cost_fallback {
            extract_cost_fields(fb)
        } else {
            (None, None)
        }
    };
    let has_rl = rl.utilization.is_some() || rl.status.is_some() || rl.resets_at.is_some();
    let has_breakdown = input_tokens.is_some()
        || output_tokens.is_some()
        || thought_tokens.is_some()
        || cached_read_tokens.is_some()
        || cached_write_tokens.is_some();
    if !allow_partial && used_opt.is_none() {
        return None;
    }
    if used_opt.is_none() && max_tokens == 0 && !has_breakdown && cost_amount.is_none() && !has_rl {
        return None;
    }
    Some(ContextUsage {
        used_tokens: used_opt.unwrap_or(0),
        max_tokens,
        input_tokens,
        output_tokens,
        thought_tokens,
        cached_read_tokens,
        cached_write_tokens,
        cost_amount,
        cost_currency,
        rate_limit_label: rl.label,
        rate_limit_status: rl.status,
        rate_limit_utilization: rl.utilization,
        rate_limit_resets_at: rl.resets_at,
    })
}

fn parse_token_breakdown(usage: &Value, cost_fallback: Option<&Value>) -> Option<ContextUsage> {
    parse_usage_fields(usage, cost_fallback, RateLimitFields::default(), false)
}

/// Extracts context token usage, per-turn breakdown, optional cumulative cost, and optional
/// provider rate-limit telemetry from ACP notifications (`usage_update`, `agent_message_chunk`
/// `_meta.usage`, `account/rateLimits/updated`) or `session/prompt` responses (`result.usage`).
#[must_use]
pub fn parse_context_usage(payload: &Value) -> Option<ContextUsage> {
    // 1) `session/update` notifications
    if let Some(update) = payload.get("params").and_then(|p| p.get("update")) {
        let kind = update.get("sessionUpdate").and_then(Value::as_str);
        if kind == Some("usage_update") {
            let rl = update
                .get("_meta")
                .map_or_default(extract_rate_limit_from_meta);
            if let Some(parsed) = parse_usage_fields(update, None, rl, true) {
                return Some(parsed);
            }
        }
        // `qwen --acp` emits per-turn token breakdown on `agent_message_chunk._meta.usage`
        if let Some(meta) = update.get("_meta") {
            if let Some(usage) = meta.get("usage").filter(|v| v.is_object())
                && let Some(mut parsed) = parse_token_breakdown(usage, Some(meta))
            {
                let rl = extract_rate_limit_from_meta(meta);
                parsed.rate_limit_label = rl.label;
                parsed.rate_limit_status = rl.status;
                parsed.rate_limit_utilization = rl.utilization;
                parsed.rate_limit_resets_at = rl.resets_at;
                return Some(parsed);
            }
            let rl = extract_rate_limit_from_meta(meta);
            if rl.utilization.is_some() || rl.status.is_some() || rl.resets_at.is_some() {
                return Some(ContextUsage {
                    rate_limit_label: rl.label,
                    rate_limit_status: rl.status,
                    rate_limit_utilization: rl.utilization,
                    rate_limit_resets_at: rl.resets_at,
                    ..ContextUsage::default()
                });
            }
        }
    }

    // 2) Codex-style `account/rateLimits/updated` notifications
    if payload.get("method").and_then(Value::as_str) == Some("account/rateLimits/updated")
        && let Some(params) = payload.get("params")
    {
        let target = params
            .get("rateLimits")
            .and_then(|r| r.get("primary").or(Some(r)))
            .unwrap_or(params);
        let rl = parse_rate_limit_obj(target);
        if rl.utilization.is_some() || rl.status.is_some() || rl.resets_at.is_some() {
            return Some(ContextUsage {
                rate_limit_label: rl.label.or_else(|| Some("Quota window".to_owned())),
                rate_limit_status: rl.status,
                rate_limit_utilization: rl.utilization,
                rate_limit_resets_at: rl.resets_at,
                ..ContextUsage::default()
            });
        }
    }

    // 3) `result.usage` on `session/prompt` response (`agy`, `claude`, `codex`, `gemini`)
    let result = payload.get("result")?;
    let usage = result.get("usage")?;
    parse_token_breakdown(usage, Some(result))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parses_usage_update_prompt_breakdown_qwen_meta_and_rate_limits() {
        let mut agg = parse_context_usage(&json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-42",
                "update": {
                    "sessionUpdate": "usage_update",
                    "used": 53_000,
                    "size": 1_048_576,
                    "cost": { "amount": 0.042, "currency": "USD" },
                    "_meta": {
                        "_claude/rateLimit": {
                            "rateLimitType": "five_hour",
                            "status": "allowed",
                            "utilization": 0.34,
                            "resetsAt": "2026-12-04T19:00:00Z"
                        }
                    }
                }
            }
        }))
        .expect("usage_update with cost and rate limit");
        assert_eq!(agg.used_tokens, 53_000);
        assert_eq!(agg.max_tokens, 1_048_576);
        assert_eq!(agg.cost_amount, Some(0.042));
        assert_eq!(agg.cost_currency.as_deref(), Some("USD"));
        assert_eq!(agg.rate_limit_label.as_deref(), Some("five_hour"));
        assert_eq!(agg.rate_limit_utilization, Some(0.34));

        // Follow-up `agy` result.usage without `size` must preserve `max_tokens`.
        let prompt_usage = parse_context_usage(&json!({
            "result": {
                "stopReason": "end_turn",
                "usage": {
                    "inputTokens": 52_100,
                    "outputTokens": 900,
                    "thoughtTokens": 400,
                    "cachedReadTokens": 31_000,
                    "cachedWriteTokens": 0,
                    "totalTokens": 53_000
                }
            }
        }))
        .expect("prompt result.usage");
        agg.merge(&prompt_usage);
        assert_eq!(agg.max_tokens, 1_048_576);
        assert_eq!(agg.input_tokens, Some(52_100));
        assert_eq!(agg.output_tokens, Some(900));
        assert_eq!(agg.thought_tokens, Some(400));
        assert_eq!(agg.cached_read_tokens, Some(31_000));

        // Qwen `agent_message_chunk._meta.usage`
        let qwen_usage = parse_context_usage(&json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-q",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": "" },
                    "_meta": {
                        "usage": {
                            "inputTokens": 14_759,
                            "outputTokens": 24,
                            "totalTokens": 14_783,
                            "thoughtTokens": 19,
                            "cachedReadTokens": 0
                        }
                    }
                }
            }
        }))
        .expect("qwen _meta.usage");
        assert_eq!(qwen_usage.used_tokens, 14_783);
        assert_eq!(qwen_usage.thought_tokens, Some(19));

        // Codex `account/rateLimits/updated`
        let codex_rl = parse_context_usage(&json!({
            "jsonrpc": "2.0",
            "method": "account/rateLimits/updated",
            "params": {
                "rateLimits": {
                    "primary": {
                        "window": "5h window",
                        "status": "allowed",
                        "usedPercent": 42,
                        "resetsAt": 1_796_400_000
                    }
                }
            }
        }))
        .expect("codex rate limit");
        assert_eq!(codex_rl.rate_limit_label.as_deref(), Some("5h window"));
        assert_eq!(codex_rl.rate_limit_utilization, Some(0.42));
        assert_eq!(codex_rl.rate_limit_resets_at.as_deref(), Some("1796400000"));
    }

    #[test]
    fn codex_used_percent_in_unit_interval_and_sizeless_usage_update() {
        let one_pct = parse_context_usage(&json!({
            "method": "account/rateLimits/updated",
            "params": { "rateLimits": { "primary": { "usedPercent": 1 } } }
        }))
        .expect("1% codex limit");
        assert_eq!(one_pct.rate_limit_utilization, Some(0.01));

        let half_pct = parse_context_usage(&json!({
            "method": "account/rateLimits/updated",
            "params": { "rateLimits": { "primary": { "used_percent": 0.5 } } }
        }))
        .expect("0.5% codex limit");
        assert_eq!(half_pct.rate_limit_utilization, Some(0.005));

        let sizeless = parse_context_usage(&json!({
            "method": "session/update",
            "params": {
                "sessionId": "s-nosize",
                "update": {
                    "sessionUpdate": "usage_update",
                    "used": 1200, "inputTokens": 900, "outputTokens": 300,
                    "thoughtTokens": 50, "cachedReadTokens": 400, "cachedWriteTokens": 10,
                    "cost": { "amount": 0.012, "currency": "USD" },
                    "_meta": { "_claude/rateLimit": { "status": "allowed", "utilization": 0.25 } }
                }
            }
        }))
        .expect("sizeless usage_update");
        assert_eq!((sizeless.used_tokens, sizeless.max_tokens), (1200, 0));
        assert_eq!(
            (
                sizeless.input_tokens,
                sizeless.output_tokens,
                sizeless.thought_tokens
            ),
            (Some(900), Some(300), Some(50))
        );
        assert_eq!(
            (sizeless.cached_read_tokens, sizeless.cached_write_tokens),
            (Some(400), Some(10))
        );
        assert_eq!(
            (sizeless.cost_amount, sizeless.rate_limit_utilization),
            (Some(0.012), Some(0.25))
        );

        let meta_only = parse_context_usage(&json!({
            "method": "session/update",
            "params": {
                "sessionId": "s-meta",
                "update": {
                    "sessionUpdate": "usage_update",
                    "_meta": { "rateLimit": { "usedPercent": 1, "status": "allowed" } }
                }
            }
        }))
        .expect("meta-only usage_update");
        assert_eq!(meta_only.rate_limit_utilization, Some(0.01));
        assert_eq!(meta_only.rate_limit_status.as_deref(), Some("allowed"));
    }
}
