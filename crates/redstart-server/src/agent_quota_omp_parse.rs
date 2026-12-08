use std::collections::HashMap;

use chrono::DateTime;
use serde_json::{Map, Value};

use crate::agent_quota::{AgentQuotaBucket, AgentQuotaEntry, AgentQuotaGroup};
use crate::agent_quota_omp::omp_status_entry;
use crate::registry::AgentSpec;

pub(crate) const MAX_OMP_REPORTS: usize = 32;
pub(crate) const MAX_OMP_LIMITS_PER_REPORT: usize = 64;
pub(crate) const MAX_FIELD_CHARS: usize = 256;

fn clean_str(val: Option<&Value>) -> Option<String> {
    let trimmed = val?.as_str()?.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(MAX_FIELD_CHARS).collect())
}

fn first_note(obj: &Map<String, Value>) -> Option<String> {
    obj.get("notes")?
        .as_array()?
        .iter()
        .find_map(|v| clean_str(Some(v)))
}

fn opt_clean(obj: &Map<String, Value>, key: &str) -> Option<String> {
    clean_str(obj.get(key))
}

fn opt_finite_nonneg(obj: &Map<String, Value>, key: &str) -> Option<f64> {
    obj.get(key)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
}

fn opt_unit_frac(obj: &Map<String, Value>, key: &str) -> Option<f64> {
    opt_finite_nonneg(obj, key).map(|v| v.clamp(0.0, 1.0))
}

fn clamp_unit_fraction(v: f64) -> Option<f64> {
    (v.is_finite() && v >= 0.0).then(|| v.clamp(0.0, 1.0))
}

fn format_provider_name(raw: &str) -> String {
    let low = raw.trim().to_ascii_lowercase();
    match low.as_str() {
        "anthropic" => return "Anthropic".to_owned(),
        "openai-codex" => return "OpenAI Codex".to_owned(),
        "openai" => return "OpenAI".to_owned(),
        "google-gemini-cli" => return "Google Gemini CLI".to_owned(),
        "google-antigravity" => return "Google Antigravity".to_owned(),
        "google-vertex" => return "Google Vertex".to_owned(),
        "github-copilot" => return "GitHub Copilot".to_owned(),
        "xai" | "xai-oauth" => return "xAI".to_owned(),
        "cursor" => return "Cursor".to_owned(),
        _ => {}
    }
    low.split(['-', '_', ' '])
        .filter(|s| !s.is_empty())
        .map(|seg| {
            let mut ch = seg.chars();
            ch.next().map_or_else(String::new, |f| {
                format!("{}{}", f.to_uppercase(), ch.as_str())
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn format_duration_ms(ms: u64) -> Option<String> {
    let mins = ms / 60_000;
    if mins == 0 {
        None
    } else if mins.is_multiple_of(1_440) {
        Some(format!("{}d", mins / 1_440))
    } else if mins.is_multiple_of(60) {
        Some(format!("{}h", mins / 60))
    } else {
        Some(format!("{mins}m"))
    }
}

fn format_epoch_reset(raw_num: i64) -> Option<String> {
    let secs = if raw_num > 1_000_000_000_000 {
        raw_num / 1000
    } else {
        raw_num
    };
    (secs > 86_400)
        .then(|| DateTime::from_timestamp(secs, 0).map(|dt| dt.to_rfc3339()))
        .flatten()
}

fn parse_omp_reset_time(window: Option<&Map<String, Value>>) -> Option<String> {
    let val = window?.get("resetsAt")?;
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if trimmed.is_empty() || trimmed.len() > 64 {
            return None;
        }
        if let Ok(n) = trimmed.parse::<i64>() {
            return format_epoch_reset(n);
        }
        let dt = DateTime::parse_from_rfc3339(trimmed).ok()?;
        return (dt.timestamp() > 86_400).then(|| dt.to_rfc3339());
    }
    #[allow(clippy::cast_possible_truncation)]
    let raw_num = val.as_i64().or_else(|| {
        val.as_f64()
            .filter(|f| f.is_finite() && *f > 0.0 && *f < 1e16)
            .map(|f| f.round() as i64)
    })?;
    format_epoch_reset(raw_num)
}

fn compute_limit_fractions(amount: &Map<String, Value>) -> (Option<f64>, Option<f64>) {
    let is_pct = opt_clean(amount, "unit").is_some_and(|u| u.eq_ignore_ascii_case("percent"));
    let used_val = opt_finite_nonneg(amount, "used");
    let limit_val = opt_finite_nonneg(amount, "limit").filter(|l| *l > 0.0);
    let rem_val = opt_finite_nonneg(amount, "remaining");
    let explicit_used = opt_unit_frac(amount, "usedFraction");
    let explicit_rem = opt_unit_frac(amount, "remainingFraction");

    let used = explicit_used
        .or_else(|| {
            used_val
                .zip(limit_val)
                .and_then(|(u, l)| clamp_unit_fraction(u / l))
        })
        .or_else(|| {
            is_pct
                .then_some(used_val)
                .flatten()
                .and_then(|u| clamp_unit_fraction(u / 100.0))
        })
        .or_else(|| explicit_rem.map(|r| (1.0 - r).clamp(0.0, 1.0)));
    let remaining = explicit_rem
        .or_else(|| {
            rem_val
                .zip(limit_val)
                .and_then(|(r, l)| clamp_unit_fraction(r / l))
        })
        .or_else(|| used.map(|u| (1.0 - u).clamp(0.0, 1.0)));
    (
        remaining,
        used.or_else(|| remaining.map(|r| (1.0 - r).clamp(0.0, 1.0))),
    )
}

fn format_amount_detail(amount: &Map<String, Value>) -> Option<String> {
    let unit = opt_clean(amount, "unit")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let used = opt_finite_nonneg(amount, "used")?;
    let limit = opt_finite_nonneg(amount, "limit").filter(|l| *l > 0.0);
    match unit.as_str() {
        "usd" => Some(match limit {
            Some(l) => format!("${used:.2} / ${l:.2}"),
            None => format!("${used:.2} used"),
        }),
        "requests" | "credits" | "tokens" | "minutes" => Some(match limit {
            Some(l) => format!("{used:.0} / {l:.0} {unit}"),
            None => format!("{used:.0} {unit}"),
        }),
        _ => None,
    }
}

fn parse_omp_limit_bucket(idx: usize, obj: &Map<String, Value>) -> Option<AgentQuotaBucket> {
    let amount = obj.get("amount").and_then(Value::as_object)?;
    let (remaining, used) = compute_limit_fractions(amount);
    let window_obj = obj.get("window").and_then(Value::as_object);
    let scope_obj = obj.get("scope").and_then(Value::as_object);

    let id = opt_clean(obj, "id").unwrap_or_else(|| format!("limit-{idx}"));
    let win_label = window_obj.and_then(|w| opt_clean(w, "label"));
    let label = opt_clean(obj, "label")
        .or_else(|| win_label.clone())
        .unwrap_or_else(|| id.clone());

    let window = win_label
        .filter(|w| !w.eq_ignore_ascii_case("quota window") && !w.eq_ignore_ascii_case(&label))
        .or_else(|| {
            window_obj
                .and_then(|w| w.get("durationMs").and_then(Value::as_u64))
                .and_then(format_duration_ms)
        })
        .or_else(|| scope_obj.and_then(|s| opt_clean(s, "windowId")));

    let reset_time = parse_omp_reset_time(window_obj);

    let mut desc_parts: Vec<String> = Vec::new();
    if let Some(detail) = format_amount_detail(amount) {
        desc_parts.push(detail);
    }
    if let Some(model) = scope_obj.and_then(|s| opt_clean(s, "modelId"))
        && !label
            .to_ascii_lowercase()
            .contains(&model.to_ascii_lowercase())
    {
        desc_parts.push(model);
    }
    if let Some(status) = opt_clean(obj, "status")
        && matches!(
            status.to_ascii_lowercase().as_str(),
            "warning" | "exhausted"
        )
    {
        desc_parts.push(status);
    }
    if desc_parts.is_empty()
        && let Some(note) = first_note(obj)
    {
        desc_parts.push(note);
    }
    let description = (!desc_parts.is_empty()).then(|| desc_parts.join(" · "));

    if remaining.is_none() && used.is_none() && description.is_none() && reset_time.is_none() {
        return None;
    }

    Some(AgentQuotaBucket {
        id,
        label,
        window,
        remaining_fraction: remaining,
        used_fraction: used,
        reset_time,
        description,
    })
}

fn format_reset_credits_summary(report: &Map<String, Value>) -> Option<String> {
    let rc = report.get("resetCredits").and_then(Value::as_object)?;
    let avail = rc.get("availableCount").and_then(Value::as_u64)?;
    if avail == 0 {
        return None;
    }
    let noun = if avail == 1 { "reset" } else { "resets" };
    match rc.get("redeemableCount").and_then(Value::as_u64) {
        Some(redeem) if redeem != avail => Some(format!("{redeem}/{avail} saved {noun} usable")),
        _ => Some(format!("{avail} saved {noun}")),
    }
}

fn parse_omp_report_group(
    report: &Map<String, Value>,
    provider_counts: &HashMap<String, usize>,
) -> Option<(AgentQuotaGroup, Option<String>)> {
    let raw_provider = opt_clean(report, "provider").unwrap_or_else(|| "provider".to_owned());
    let provider_key = raw_provider.to_ascii_lowercase();
    let meta = report.get("metadata").and_then(Value::as_object);
    let plan = meta.and_then(|m| opt_clean(m, "subscriptionPlan"));
    let account_tag = meta.and_then(|m| {
        opt_clean(m, "email")
            .or_else(|| opt_clean(m, "orgName"))
            .or_else(|| opt_clean(m, "projectId"))
            .or_else(|| opt_clean(m, "accountId"))
    });

    let mut name = format_provider_name(&raw_provider);
    if provider_counts.get(&provider_key).copied().unwrap_or(0) > 1
        && let Some(ref acct) = account_tag
    {
        name = format!("{name} ({acct})");
    }

    let buckets: Vec<AgentQuotaBucket> = report
        .get("limits")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_OMP_LIMITS_PER_REPORT)
                .enumerate()
                .filter_map(|(idx, v)| v.as_object().and_then(|o| parse_omp_limit_bucket(idx, o)))
                .collect()
        });

    let mut desc_parts: Vec<String> = Vec::new();
    if let Some(ref p) = plan {
        desc_parts.push(p.clone());
    }
    if provider_counts.get(&provider_key).copied().unwrap_or(0) <= 1
        && let Some(acct) = account_tag
    {
        desc_parts.push(acct);
    }
    if let Some(rc) = format_reset_credits_summary(report) {
        desc_parts.push(rc);
    }
    if desc_parts.is_empty()
        && let Some(note) = first_note(report)
    {
        desc_parts.push(note);
    }
    let description = (!desc_parts.is_empty()).then(|| desc_parts.join(" · "));

    if buckets.is_empty() && description.is_none() {
        return None;
    }

    Some((
        AgentQuotaGroup {
            name,
            description,
            buckets,
        },
        plan,
    ))
}

/// Parses an `_omp/usage` ACP JSON-RPC `result` object into a normalized [`AgentQuotaEntry`].
#[must_use]
pub(crate) fn parse_omp_usage_result(
    spec: &AgentSpec,
    result: &Value,
    fetched_at: u64,
) -> AgentQuotaEntry {
    let reports: Vec<&Map<String, Value>> = result
        .get("reports")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_OMP_REPORTS)
                .filter_map(Value::as_object)
                .collect()
        });

    let mut provider_counts: HashMap<String, usize> = HashMap::new();
    for r in &reports {
        let key = opt_clean(r, "provider")
            .unwrap_or_else(|| "provider".to_owned())
            .to_ascii_lowercase();
        *provider_counts.entry(key).or_insert(0) += 1;
    }

    let mut groups = Vec::with_capacity(reports.len());
    let mut plans: Vec<String> = Vec::new();
    for report in reports {
        if let Some((group, plan)) = parse_omp_report_group(report, &provider_counts) {
            if let Some(p) = plan
                && !plans
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(&p))
            {
                plans.push(p);
            }
            groups.push(group);
        }
    }

    if groups.is_empty() {
        let mut entry = omp_status_entry(
            spec,
            "unavailable",
            Some(
                "No provider quota reports returned by Oh My Pi (API key or Vertex ADC providers do not expose rolling quota windows; per-turn token usage still appears during active sessions)."
                    .to_owned(),
            ),
            None,
        );
        entry.fetched_at = fetched_at;
        return entry;
    }

    AgentQuotaEntry {
        plan_type: (!plans.is_empty()).then(|| plans.join(" / ")),
        groups,
        fetched_at,
        ..omp_status_entry(spec, "ok", None, None)
    }
}
