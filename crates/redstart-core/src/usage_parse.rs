use redstart_protocol::{ContextUsage, parse_context_usage};
use serde_json::{Map, Value, json};

/// Normalized session context/token/cost/rate-limit usage exported over `UniFFI`.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoreContextUsage {
    pub used_tokens: Option<u64>,
    pub max_tokens: Option<u64>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub thought_tokens: Option<u64>,
    pub cached_read_tokens: Option<u64>,
    pub cached_write_tokens: Option<u64>,
    pub cost_amount: Option<f64>,
    pub cost_currency: Option<String>,
    pub rate_limit_label: Option<String>,
    pub rate_limit_status: Option<String>,
    pub rate_limit_utilization: Option<f64>,
    pub rate_limit_resets_at: Option<String>,
}

fn first_u64(obj: &Map<String, Value>, keys: &[&str]) -> Option<u64> {
    keys.iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_u64))
}

fn first_f64(obj: &Map<String, Value>, keys: &[&str]) -> Option<f64> {
    keys.iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_f64))
        .filter(|v| v.is_finite() && *v >= 0.0)
}

fn first_str(obj: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| match obj.get(*k) {
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            }
        }
        Some(Value::Number(n)) => n.as_i64().map(|v| v.to_string()),
        _ => None,
    })
}

fn normalize_util(raw: f64, is_percent: bool) -> Option<f64> {
    if !raw.is_finite() || raw < 0.0 {
        return None;
    }
    let scaled = if is_percent || (raw > 1.0 && raw <= 100.0) {
        raw / 100.0
    } else {
        raw
    };
    Some(scaled.clamp(0.0, 1.0))
}

fn has_explicit_used_token_key(obj: &Map<String, Value>) -> bool {
    [
        "used",
        "used_tokens",
        "usedTokens",
        "totalTokens",
        "total_tokens",
        "inputTokens",
        "input_tokens",
    ]
    .iter()
    .any(|k| obj.get(*k).and_then(Value::as_u64).is_some())
}

fn parse_via_protocol(val: &Value) -> Option<ContextUsage> {
    if let Some(parsed) = parse_context_usage(val) {
        return Some(parsed);
    }
    let obj = val.as_object()?;
    let mut wrapped = obj.clone();
    wrapped
        .entry("sessionUpdate".to_owned())
        .or_insert_with(|| Value::String("usage_update".to_owned()));
    parse_context_usage(&json!({ "params": { "update": Value::Object(wrapped) } }))
}

fn parse_flat_usage(obj: &Map<String, Value>) -> CoreContextUsage {
    let input_tokens = first_u64(obj, &["input_tokens", "inputTokens"]);
    CoreContextUsage {
        used_tokens: first_u64(obj, &["used_tokens", "usedTokens", "used", "total_tokens"])
            .or(input_tokens),
        max_tokens: first_u64(
            obj,
            &[
                "max_tokens",
                "maxTokens",
                "context_window",
                "contextWindow",
                "size",
            ],
        )
        .filter(|m| *m > 0),
        input_tokens,
        output_tokens: first_u64(obj, &["output_tokens", "outputTokens"]),
        thought_tokens: first_u64(
            obj,
            &[
                "thought_tokens",
                "thoughtTokens",
                "reasoning_tokens",
                "reasoningTokens",
            ],
        ),
        cached_read_tokens: first_u64(obj, &["cached_read_tokens", "cachedReadTokens"]),
        cached_write_tokens: first_u64(obj, &["cached_write_tokens", "cachedWriteTokens"]),
        cost_amount: first_f64(obj, &["cost_amount", "costAmount"]),
        cost_currency: first_str(obj, &["cost_currency", "costCurrency"]),
        rate_limit_label: first_str(obj, &["rate_limit_label", "rateLimitLabel"]),
        rate_limit_status: first_str(obj, &["rate_limit_status", "rateLimitStatus"]),
        rate_limit_utilization: first_f64(obj, &["rate_limit_utilization", "rateLimitUtilization"])
            .and_then(|v| normalize_util(v, false))
            .or_else(|| {
                first_f64(obj, &["rate_limit_used_percent", "rateLimitUsedPercent"])
                    .and_then(|v| normalize_util(v, true))
            }),
        rate_limit_resets_at: first_str(obj, &["rate_limit_resets_at", "rateLimitResetsAt"]),
    }
}

/// Parses either a full ACP usage notification/result, a raw `usage_update` or `_meta.usage`
/// snapshot object, or a flat `ContextUsage` JSON object into `CoreContextUsage`.
#[uniffi::export]
#[must_use]
pub fn core_parse_context_usage(raw_json: &str) -> Option<CoreContextUsage> {
    let val = serde_json::from_str::<Value>(raw_json.trim()).ok()?;
    let proto = parse_via_protocol(&val);
    let obj = val.as_object();
    let flat = obj.map(parse_flat_usage);

    let proto_has_used = proto.as_ref().is_some_and(|u| {
        u.used_tokens > 0 || u.max_tokens > 0 || obj.is_some_and(has_explicit_used_token_key)
    });
    let merged = CoreContextUsage {
        used_tokens: proto
            .as_ref()
            .filter(|_| proto_has_used)
            .map(|u| u.used_tokens)
            .or_else(|| flat.as_ref().and_then(|f| f.used_tokens)),
        max_tokens: proto
            .as_ref()
            .map(|u| u.max_tokens)
            .filter(|m| *m > 0)
            .or_else(|| flat.as_ref().and_then(|f| f.max_tokens)),
        input_tokens: proto
            .as_ref()
            .and_then(|u| u.input_tokens)
            .or_else(|| flat.as_ref().and_then(|f| f.input_tokens)),
        output_tokens: proto
            .as_ref()
            .and_then(|u| u.output_tokens)
            .or_else(|| flat.as_ref().and_then(|f| f.output_tokens)),
        thought_tokens: proto
            .as_ref()
            .and_then(|u| u.thought_tokens)
            .or_else(|| flat.as_ref().and_then(|f| f.thought_tokens)),
        cached_read_tokens: proto
            .as_ref()
            .and_then(|u| u.cached_read_tokens)
            .or_else(|| flat.as_ref().and_then(|f| f.cached_read_tokens)),
        cached_write_tokens: proto
            .as_ref()
            .and_then(|u| u.cached_write_tokens)
            .or_else(|| flat.as_ref().and_then(|f| f.cached_write_tokens)),
        cost_amount: proto
            .as_ref()
            .and_then(|u| u.cost_amount)
            .or_else(|| flat.as_ref().and_then(|f| f.cost_amount)),
        cost_currency: proto
            .as_ref()
            .and_then(|u| u.cost_currency.clone())
            .or_else(|| flat.as_ref().and_then(|f| f.cost_currency.clone())),
        rate_limit_label: proto
            .as_ref()
            .and_then(|u| u.rate_limit_label.clone())
            .or_else(|| flat.as_ref().and_then(|f| f.rate_limit_label.clone())),
        rate_limit_status: proto
            .as_ref()
            .and_then(|u| u.rate_limit_status.clone())
            .or_else(|| flat.as_ref().and_then(|f| f.rate_limit_status.clone())),
        rate_limit_utilization: proto
            .as_ref()
            .and_then(|u| u.rate_limit_utilization)
            .or_else(|| flat.as_ref().and_then(|f| f.rate_limit_utilization)),
        rate_limit_resets_at: proto
            .as_ref()
            .and_then(|u| u.rate_limit_resets_at.clone())
            .or_else(|| flat.as_ref().and_then(|f| f.rate_limit_resets_at.clone())),
    };
    let has_any = merged.used_tokens.is_some()
        || merged.max_tokens.is_some()
        || merged.input_tokens.is_some()
        || merged.output_tokens.is_some()
        || merged.thought_tokens.is_some()
        || merged.cached_read_tokens.is_some()
        || merged.cached_write_tokens.is_some()
        || merged.cost_amount.is_some()
        || merged.rate_limit_utilization.is_some()
        || merged.rate_limit_status.is_some()
        || merged.rate_limit_resets_at.is_some();
    has_any.then_some(merged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_raw_acp_usage_update_with_nested_cost_and_rate_limit() {
        let raw = r#"{
            "sessionUpdate": "usage_update",
            "used": 53000,
            "size": 1048576,
            "cost": { "amount": 0.042, "currency": "USD" },
            "_meta": {
                "_claude/rateLimit": {
                    "rateLimitType": "five_hour",
                    "status": "allowed",
                    "usedPercent": 42,
                    "resetsAt": "2026-12-04T19:00:00Z"
                }
            }
        }"#;
        let parsed = core_parse_context_usage(raw).expect("usage_update parsed");
        assert_eq!(parsed.used_tokens, Some(53_000));
        assert_eq!(parsed.max_tokens, Some(1_048_576));
        assert_eq!(parsed.cost_amount, Some(0.042));
        assert_eq!(parsed.cost_currency.as_deref(), Some("USD"));
        assert_eq!(parsed.rate_limit_label.as_deref(), Some("five_hour"));
        assert_eq!(parsed.rate_limit_status.as_deref(), Some("allowed"));
        assert!((parsed.rate_limit_utilization.unwrap() - 0.42).abs() < 1e-9);
        assert_eq!(
            parsed.rate_limit_resets_at.as_deref(),
            Some("2026-12-04T19:00:00Z")
        );
    }

    #[test]
    fn parses_raw_meta_usage_breakdown_with_total_tokens_and_reasoning() {
        let raw = r#"{
            "inputTokens": 1200,
            "outputTokens": 350,
            "totalTokens": 1550,
            "contextWindow": 200000,
            "reasoningTokens": 80,
            "cachedReadTokens": 900,
            "cachedWriteTokens": 100,
            "cost": { "amount": 0.015, "currency": "USD" }
        }"#;
        let parsed = core_parse_context_usage(raw).expect("_meta.usage parsed");
        assert_eq!(parsed.used_tokens, Some(1_550));
        assert_eq!(parsed.max_tokens, Some(200_000));
        assert_eq!(parsed.input_tokens, Some(1_200));
        assert_eq!(parsed.output_tokens, Some(350));
        assert_eq!(parsed.thought_tokens, Some(80));
        assert_eq!(parsed.cached_read_tokens, Some(900));
        assert_eq!(parsed.cached_write_tokens, Some(100));
        assert_eq!(parsed.cost_amount, Some(0.015));
        assert_eq!(parsed.cost_currency.as_deref(), Some("USD"));
    }

    #[test]
    fn parses_flat_snapshot_usage_and_rate_limit_only_payloads() {
        let flat = r#"{
            "used_tokens": 12000,
            "max_tokens": 128000,
            "cost_amount": 0.25,
            "cost_currency": "USD",
            "rate_limit_label": "5h",
            "rate_limit_status": "allowed_warning",
            "rate_limit_utilization": 85.0
        }"#;
        let parsed = core_parse_context_usage(flat).expect("flat usage parsed");
        assert_eq!(parsed.used_tokens, Some(12_000));
        assert_eq!(parsed.max_tokens, Some(128_000));
        assert_eq!(parsed.cost_amount, Some(0.25));
        assert!((parsed.rate_limit_utilization.unwrap() - 0.85).abs() < 1e-9);

        let rl_only = r#"{
            "_meta": {
                "rateLimit": {
                    "window": "weekly",
                    "status": "allowed",
                    "used_percent": 33.5
                }
            }
        }"#;
        let rl = core_parse_context_usage(rl_only).expect("rate limit only parsed");
        assert_eq!(rl.used_tokens, None);
        assert_eq!(rl.max_tokens, None);
        assert_eq!(rl.rate_limit_label.as_deref(), Some("weekly"));
        assert!((rl.rate_limit_utilization.unwrap() - 0.335).abs() < 1e-9);

        assert_eq!(core_parse_context_usage("{}"), None);
        assert_eq!(core_parse_context_usage("not-json"), None);
    }
}
