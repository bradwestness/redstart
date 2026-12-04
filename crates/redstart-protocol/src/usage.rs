use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Context window / token usage and optional cumulative session cost reported by an ACP agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextUsage {
    pub used_tokens: u64,
    pub max_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_amount: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_currency: Option<String>,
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

/// Extracts context token usage and optional cumulative cost from a `usage_update` notification
/// or `session/prompt` result.
#[must_use]
pub fn parse_context_usage(payload: &Value) -> Option<ContextUsage> {
    // 1) `session/update` with `sessionUpdate == "usage_update"` (`used` / `size` / optional `cost`)
    if let Some(update) = payload.get("params").and_then(|p| p.get("update"))
        && update.get("sessionUpdate").and_then(Value::as_str) == Some("usage_update")
    {
        let used = update.get("used").and_then(Value::as_u64)?;
        let size = update.get("size").and_then(Value::as_u64)?;
        if size > 0 {
            let (cost_amount, cost_currency) = extract_cost_fields(update);
            return Some(ContextUsage {
                used_tokens: used,
                max_tokens: size,
                cost_amount,
                cost_currency,
            });
        }
    }

    // 2) `result.usage` on `session/prompt` response (`totalTokens` / `contextWindow` or `inputTokens`)
    let result = payload.get("result")?;
    let usage = result.get("usage")?;
    let used = usage
        .get("totalTokens")
        .and_then(Value::as_u64)
        .or_else(|| usage.get("inputTokens").and_then(Value::as_u64))?;
    let max = usage
        .get("contextWindow")
        .and_then(Value::as_u64)
        .or_else(|| usage.get("size").and_then(Value::as_u64))
        .unwrap_or(0);
    let (cost_amount, cost_currency) = {
        let from_usage = extract_cost_fields(usage);
        if from_usage.0.is_some() {
            from_usage
        } else {
            extract_cost_fields(result)
        }
    };
    Some(ContextUsage {
        used_tokens: used,
        max_tokens: max,
        cost_amount,
        cost_currency,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parses_usage_update_and_prompt_result_with_optional_cost() {
        let prompt_usage = parse_context_usage(&json!({
            "result": { "usage": { "totalTokens": null, "inputTokens": 420, "contextWindow": null, "size": 1000 } }
        }))
        .expect("usage");
        assert_eq!(prompt_usage.used_tokens, 420);
        assert_eq!(prompt_usage.max_tokens, 1000);
        assert_eq!(prompt_usage.cost_amount, None);

        let update_usage = parse_context_usage(&json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-42",
                "update": {
                    "sessionUpdate": "usage_update",
                    "used": 53_000,
                    "size": 200_000,
                    "cost": { "amount": 0.042, "currency": "USD" }
                }
            }
        }))
        .expect("usage_update with cost");
        assert_eq!(update_usage.used_tokens, 53_000);
        assert_eq!(update_usage.max_tokens, 200_000);
        assert_eq!(update_usage.cost_amount, Some(0.042));
        assert_eq!(update_usage.cost_currency.as_deref(), Some("USD"));
    }
}
