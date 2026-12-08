use serde_json::json;

use super::*;

fn omp_spec() -> AgentSpec {
    AgentSpec {
        id: "omp".to_owned(),
        label: "Oh My Pi".to_owned(),
        command: "omp".to_owned(),
        args: vec!["acp".to_owned()],
        cwd: None,
    }
}

fn sample_multi_provider_payload() -> Value {
    json!({
        "reports": [
            {
                "provider": "anthropic",
                "fetchedAt": 1_765_500_000_000_i64,
                "metadata": { "subscriptionPlan": "Max 5x", "email": "dev@example.com" },
                "resetCredits": { "availableCount": 2, "redeemableCount": 1 },
                "limits": [
                    {
                        "id": "five_hour",
                        "label": "Session (5h)",
                        "scope": { "provider": "anthropic", "windowId": "5h" },
                        "window": {
                            "id": "5h",
                            "label": "5-hour window",
                            "durationMs": 18_000_000,
                            "resetsAt": 1_765_520_000_000_i64
                        },
                        "amount": { "usedFraction": 0.25, "remainingFraction": 0.75, "unit": "percent" },
                        "status": "ok"
                    },
                    {
                        "id": "extra_usage",
                        "label": "Claude Extra Usage",
                        "scope": { "provider": "anthropic", "windowId": "extra" },
                        "amount": { "used": 12.5, "limit": 50.0, "remaining": 37.5, "unit": "usd" },
                        "status": "warning"
                    }
                ]
            },
            {
                "provider": "openai-codex",
                "fetchedAt": 1_765_500_000_000_i64,
                "metadata": { "subscriptionPlan": "Plus", "orgName": "Acme" },
                "limits": [
                    {
                        "id": "weekly",
                        "label": "Weekly",
                        "scope": { "provider": "openai-codex", "modelId": "gpt-5.4" },
                        "window": {
                            "id": "weekly",
                            "label": "Quota window",
                            "durationMs": 604_800_000,
                            "resetsAt": 0
                        },
                        "amount": { "used": 40, "unit": "percent" }
                    }
                ]
            }
        ]
    })
}

#[test]
fn parses_multi_provider_omp_usage_reports_and_reset_credits() {
    let payload = sample_multi_provider_payload();

    let entry = parse_omp_usage_result(&omp_spec(), &payload, 1_765_500_000);
    assert_eq!(entry.status, "ok");
    assert_eq!(entry.source, "acp:omp");
    assert_eq!(entry.plan_type.as_deref(), Some("Max 5x / Plus"));
    assert_eq!(entry.groups.len(), 2);

    let anth = &entry.groups[0];
    assert_eq!(anth.name, "Anthropic");
    assert_eq!(
        anth.description.as_deref(),
        Some("Max 5x · dev@example.com · 1/2 saved resets usable")
    );
    assert_eq!(anth.buckets.len(), 2);
    assert!((anth.buckets[0].remaining_fraction.unwrap() - 0.75).abs() < 1e-6);
    assert!((anth.buckets[0].used_fraction.unwrap() - 0.25).abs() < 1e-6);
    assert_eq!(anth.buckets[0].window.as_deref(), Some("5-hour window"));
    assert!(anth.buckets[0].reset_time.as_deref().is_some());

    let extra = &anth.buckets[1];
    assert!((extra.used_fraction.unwrap() - 0.25).abs() < 1e-6);
    assert!((extra.remaining_fraction.unwrap() - 0.75).abs() < 1e-6);
    assert_eq!(
        extra.description.as_deref(),
        Some("$12.50 / $50.00 · warning")
    );

    let codex = &entry.groups[1];
    assert_eq!(codex.name, "OpenAI Codex");
    assert_eq!(codex.buckets.len(), 1);
    assert_eq!(codex.buckets[0].window.as_deref(), Some("7d"));
    assert_eq!(codex.buckets[0].reset_time, None);
    assert!((codex.buckets[0].used_fraction.unwrap() - 0.40).abs() < 1e-6);
    assert!((codex.buckets[0].remaining_fraction.unwrap() - 0.60).abs() < 1e-6);
    assert_eq!(codex.buckets[0].description.as_deref(), Some("gpt-5.4"));
}

#[test]
fn disambiguates_duplicate_provider_accounts_and_handles_empty_reports() {
    let dup = json!({
        "reports": [
            {
                "provider": "anthropic",
                "metadata": { "email": "work@example.com" },
                "limits": [{
                    "id": "w1",
                    "label": "5h",
                    "amount": { "remainingFraction": 0.9, "unit": "percent" }
                }]
            },
            {
                "provider": "anthropic",
                "metadata": { "email": "personal@example.com" },
                "limits": [{
                    "id": "w1",
                    "label": "5h",
                    "amount": { "remainingFraction": 0.5, "unit": "percent" }
                }]
            }
        ]
    });
    let entry = parse_omp_usage_result(&omp_spec(), &dup, 1_765_500_000);
    assert_eq!(entry.status, "ok");
    assert_eq!(entry.groups[0].name, "Anthropic (work@example.com)");
    assert_eq!(entry.groups[1].name, "Anthropic (personal@example.com)");

    let empty = parse_omp_usage_result(&omp_spec(), &json!({ "reports": [] }), 1_765_500_000);
    assert_eq!(empty.status, "unavailable");
    assert_eq!(empty.source, "acp:omp");
    assert_eq!(empty.groups.len(), 0);
}

#[test]
fn enforces_report_and_limit_bounds_and_ignores_invalid_fractions() {
    let mut reports = Vec::new();
    for i in 0..(MAX_OMP_REPORTS + 5) {
        reports.push(json!({
            "provider": format!("prov-{i}"),
            "limits": [{
                "id": "l1",
                "label": "Quota",
                "amount": { "used": -5.0, "limit": 0.0, "remainingFraction": 0.42, "unit": "percent" }
            }]
        }));
    }
    let entry = parse_omp_usage_result(&omp_spec(), &json!({ "reports": reports }), 1_765_500_000);
    assert_eq!(entry.groups.len(), MAX_OMP_REPORTS);
    let b = &entry.groups[0].buckets[0];
    assert!((b.remaining_fraction.unwrap() - 0.42).abs() < 1e-6);
    assert!((b.used_fraction.unwrap() - 0.58).abs() < 1e-6);
}

#[test]
fn rejects_oversized_or_malformed_reset_times_and_maps_unsupported_rpc_error() {
    let huge = "x".repeat(512);
    let payload = json!({
        "reports": [{
            "provider": "anthropic",
            "limits": [
                {
                    "id": "bad-str",
                    "label": "Bad Reset",
                    "window": { "id": "5h", "label": "5h", "resetsAt": huge },
                    "amount": { "remainingFraction": 0.5, "unit": "percent" }
                },
                {
                    "id": "iso-ok",
                    "label": "ISO Reset",
                    "window": { "id": "5h", "label": "5h", "resetsAt": "2026-12-12T22:04:05Z" },
                    "amount": { "remainingFraction": 0.5, "unit": "percent" }
                }
            ]
        }]
    });
    let entry = parse_omp_usage_result(&omp_spec(), &payload, 1_765_500_000);
    assert_eq!(entry.groups[0].buckets[0].reset_time, None);
    assert_eq!(
        entry.groups[0].buckets[1].reset_time.as_deref(),
        Some("2026-12-12T22:04:05+00:00")
    );

    let (unsup, should_cache) = omp_rpc_error_entry(
        &omp_spec(),
        &json!({"code": -32601, "message": "Unknown ACP ext method: _omp/usage"}),
    );
    assert!(should_cache);
    assert_eq!(unsup.status, "unsupported");

    let (err_entry, _) = omp_rpc_error_entry(
        &omp_spec(),
        &json!({"code": -32603, "message": "e".repeat(600)}),
    );
    assert_eq!(err_entry.status, "error");
    assert!(err_entry.error.unwrap().len() <= MAX_FIELD_CHARS + 40);
}
