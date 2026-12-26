//! Authenticated HTTP endpoints and Maud/HTMX partial for live per-agent account quota:
//! - `GET /api/agents/quota` (+ `/acp/api/agents/quota`)
//! - `GET /partials/agent-quota` (+ `/acp/partials/agent-quota`)

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use chrono::DateTime;
use maud::{Markup, html};

use crate::agent_quota::{AgentQuotaBucket, AgentQuotaEntry, AgentQuotaResponse};
use crate::auth::{CapabilitySet, RequestAuth};
use crate::fleet_agent_hub::effective_fleet_hop;
use crate::fleet_quota::collect_fleet_agent_quotas;
use crate::server::RouterState;
use crate::web::{ICON_REFRESH, lucide};
use crate::web_auth::apply_security_headers;
use crate::web_partials::encode_query_component;

/// Builds the Axum sub-router for agent account quota JSON and HTMX partial endpoints.
pub(crate) fn routes() -> Router<RouterState> {
    Router::new()
        .route("/api/agents/quota", get(agent_quota_json_handler))
        .route("/acp/api/agents/quota", get(agent_quota_json_handler))
        .route("/partials/agent-quota", get(agent_quota_partial_handler))
        .route(
            "/acp/partials/agent-quota",
            get(agent_quota_partial_handler),
        )
}

fn prefix_from_uri(uri: &Uri) -> &'static str {
    if uri.path().starts_with("/acp/") {
        "/acp"
    } else {
        ""
    }
}

fn parse_refresh_flag(query: &HashMap<String, String>) -> bool {
    query
        .get("refresh")
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

fn parse_agent_filter(query: &HashMap<String, String>) -> Option<&str> {
    query
        .get("agent")
        .or_else(|| query.get("agent_id"))
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn parse_scope_all(query: &HashMap<String, String>) -> bool {
    query
        .get("scope")
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "all" | "fleet"))
}

async fn agent_quota_json_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let scope_all = parse_scope_all(&query);
    let hop = effective_fleet_hop(&headers, &query);
    if scope_all && let Err(err) = auth.require_json(CapabilitySet::FLEET_READ) {
        return err.into_response();
    }
    let can_fleet_read = auth.has(CapabilitySet::FLEET_READ);
    let agent_filter = parse_agent_filter(&query);
    let force_refresh = parse_refresh_flag(&query);
    let snapshot = collect_fleet_agent_quotas(
        &state,
        agent_filter,
        force_refresh,
        scope_all,
        hop,
        can_fleet_read,
    )
    .await;
    Json(snapshot).into_response()
}

async fn agent_quota_partial_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !auth.is_authenticated() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let scope_all = parse_scope_all(&query);
    let hop = effective_fleet_hop(&headers, &query);
    if scope_all && let Err(err) = auth.require_json(CapabilitySet::FLEET_READ) {
        return err.into_response();
    }
    let can_fleet_read = auth.has(CapabilitySet::FLEET_READ);
    let agent_filter = parse_agent_filter(&query);
    let active_agent = query
        .get("active")
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(agent_filter);
    let force_refresh = parse_refresh_flag(&query);
    let has_multiple_agents = state.app.registry.list_specs().len() > 1;
    let snapshot = collect_fleet_agent_quotas(
        &state,
        agent_filter,
        force_refresh,
        scope_all,
        hop,
        can_fleet_read,
    )
    .await;
    let markup = render_agent_quota_partial(
        &snapshot,
        prefix_from_uri(&uri),
        agent_filter,
        active_agent,
        has_multiple_agents,
        scope_all,
    );
    let mut resp = (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        )],
        markup.into_string(),
    )
        .into_response();
    apply_security_headers(resp.headers_mut());
    resp
}

fn now_unix_secs_i64() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
    .unwrap_or(0)
}

#[must_use]
pub(crate) fn format_reset_countdown_at(raw: &str, now_secs: i64) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let target_secs = if let Ok(n) = trimmed.parse::<i64>() {
        if n > 1_000_000_000_000 { n / 1000 } else { n }
    } else {
        DateTime::parse_from_rfc3339(trimmed).ok()?.timestamp()
    };
    if target_secs <= 86_400 {
        return None;
    }
    let diff = (target_secs - now_secs).max(0);
    if diff < 60 {
        return Some("in <1m".to_owned());
    }
    let mins = diff / 60;
    let hrs = mins / 60;
    let rem_mins = mins % 60;
    if hrs >= 24 {
        Some(format!("in {}d {}h", hrs / 24, hrs % 24))
    } else if hrs > 0 {
        Some(format!("in {hrs}h {rem_mins}m"))
    } else {
        Some(format!("in {mins}m"))
    }
}

fn bucket_bar_color(remaining_pct: u32) -> &'static str {
    if remaining_pct <= 5 {
        "var(--rs-err-text)"
    } else if remaining_pct <= 15 {
        "var(--rs-caution-text)"
    } else if remaining_pct <= 30 {
        "var(--rs-warn-text)"
    } else {
        "var(--rs-ok-text)"
    }
}

fn bucket_remaining_pct(bucket: &AgentQuotaBucket) -> Option<u32> {
    let remaining = bucket
        .remaining_fraction
        .or_else(|| bucket.used_fraction.map(|u| 1.0 - u))?;
    let clamped = (remaining.clamp(0.0, 1.0) * 100.0).round();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Some((clamped as u32).min(100))
}

fn render_bucket_row(bucket: &AgentQuotaBucket, now_secs: i64) -> Markup {
    let remaining_pct = bucket_remaining_pct(bucket);
    let color = remaining_pct.map_or("var(--rs-accent)", bucket_bar_color);
    let reset = bucket
        .reset_time
        .as_deref()
        .and_then(|r| format_reset_countdown_at(r, now_secs));
    html! {
        div class="rs-quota-bucket" {
            div class="rs-usage-row" {
                span class="rs-usage-k" { (bucket.label) }
                span class="rs-mono" style=(format!("font-size:0.72rem;color:{color};")) {
                    @if let Some(left) = remaining_pct {
                        (format!("{left}% left"))
                        @if let Some(ref r) = reset {
                            (format!(" · resets {r}"))
                        }
                    } @else if let Some(ref r) = reset {
                        (format!("resets {r}"))
                    }
                }
            }
            @if let Some(left) = remaining_pct {
                div class="rs-usage-track" data-remaining-pct=(left) {
                    div style=(format!("width:{left}%;background:{color};height:100%;")) {}
                }
            }
        }
    }
}

fn render_agent_quota_card(
    entry: &AgentQuotaEntry,
    show_agent_header: bool,
    now_secs: i64,
) -> Markup {
    html! {
        div class="rs-quota-agent" {
            @if show_agent_header || entry.plan_type.is_some() || entry.host_name.is_some() {
                div class="rs-usage-row" style="margin-bottom:0.2rem;" {
                    div style="display:inline-flex;align-items:center;gap:0.35rem;min-width:0;" {
                        @if show_agent_header || entry.host_name.is_some() {
                            strong style="font-size:0.78rem;" { (entry.label) }
                        }
                        @if let Some(ref host) = entry.host_name {
                            span class="rs-host-pill rs-mono" style="font-size:0.66rem;" { "@" (host) }
                        }
                    }
                    @if let Some(ref plan) = entry.plan_type {
                        span class="rs-usage-tier rs-mono" { (plan) }
                    }
                }
            }
            @if entry.status == "ok" {
                @for group in &entry.groups {
                    div class="rs-quota-group" {
                        @if entry.groups.len() > 1 || !group.name.eq_ignore_ascii_case(&entry.label) {
                            div class="rs-quota-group-name" { (group.name) }
                        }
                        @for bucket in &group.buckets {
                            (render_bucket_row(bucket, now_secs))
                        }
                    }
                }
                @if entry.groups.is_empty() {
                    @if let Some(ref desc) = entry.description {
                        div class="rs-muted" style="font-size:0.74rem;" { (desc) }
                    }
                }
            } @else if let Some(ref err) = entry.error {
                div class="rs-muted" style="font-size:0.74rem;color:var(--rs-caution-text);" { (err) }
            } @else if let Some(ref desc) = entry.description {
                div class="rs-muted" style="font-size:0.74rem;" { (desc) }
            }
        }
    }
}

/// Renders the Account Quota section inside the Web UI Usage Inspector popover.
#[must_use]
pub(crate) fn render_agent_quota_partial(
    snapshot: &AgentQuotaResponse,
    base_prefix: &str,
    agent_filter: Option<&str>,
    active_agent: Option<&str>,
    has_multiple_agents: bool,
    scope_all: bool,
) -> Markup {
    let now_secs = now_unix_secs_i64();
    let active_qs = active_agent
        .filter(|s| !s.is_empty())
        .map_or_default(|a| format!("&active={}", encode_query_component(a)));
    let scope_qs = if scope_all { "&scope=all" } else { "" };
    let refresh_url = match agent_filter {
        Some(a) if !a.is_empty() => format!(
            "{base_prefix}/partials/agent-quota?agent={}&refresh=1{active_qs}{scope_qs}",
            encode_query_component(a)
        ),
        _ => format!("{base_prefix}/partials/agent-quota?refresh=1{active_qs}{scope_qs}"),
    };
    let host_toggle_btn = (snapshot.host_count > 1).then(|| {
        let agent_qs = agent_filter
            .filter(|s| !s.is_empty())
            .map_or_default(|a| format!("agent={}&", encode_query_component(a)));
        if scope_all {
            (
                "This host",
                format!("{base_prefix}/partials/agent-quota?{agent_qs}scope=local{active_qs}"),
            )
        } else {
            (
                "All hosts",
                format!("{base_prefix}/partials/agent-quota?{agent_qs}scope=all{active_qs}"),
            )
        }
    });
    let toggle_btn = if has_multiple_agents {
        match (agent_filter, active_agent) {
            (Some(_), Some(active)) => Some((
                "All agents",
                format!(
                    "{base_prefix}/partials/agent-quota?active={}{scope_qs}",
                    encode_query_component(active)
                ),
            )),
            (None, Some(active)) => Some((
                "Current",
                format!(
                    "{base_prefix}/partials/agent-quota?agent={}&active={}{scope_qs}",
                    encode_query_component(active),
                    encode_query_component(active)
                ),
            )),
            _ => None,
        }
    } else {
        None
    };
    let show_agent_header = snapshot.agents.len() > 1;
    html! {
        div class="rs-usage-quota" {
            div class="rs-usage-row" style="margin-bottom:0.35rem;align-items:center;" {
                span class="rs-usage-k" { "Account Quota" }
                div style="display:inline-flex;align-items:center;gap:0.3rem;" {
                    @if let Some((host_label, host_url)) = host_toggle_btn {
                        button type="button"
                            class=(if scope_all { "rs-chip active" } else { "rs-chip" })
                            style="font-size:0.68rem;padding:0.08rem 0.42rem;"
                            hx-get=(host_url)
                            hx-target="#rs-usage-quota-host"
                            hx-sync="#rs-usage-quota-host:replace"
                            hx-swap="innerHTML" {
                            (host_label)
                        }
                    }
                    @if let Some((toggle_label, toggle_url)) = toggle_btn {
                        button type="button"
                            class="rs-chip"
                            style="font-size:0.68rem;padding:0.08rem 0.42rem;"
                            hx-get=(toggle_url)
                            hx-target="#rs-usage-quota-host"
                            hx-sync="#rs-usage-quota-host:replace"
                            hx-swap="innerHTML" {
                            (toggle_label)
                        }
                    }
                    button type="button"
                        class="rs-mini-icon-btn"
                        title="Refresh account quota"
                        aria-label="Refresh account quota"
                        hx-get=(refresh_url)
                        hx-target="#rs-usage-quota-host"
                        hx-sync="#rs-usage-quota-host:replace"
                        hx-swap="innerHTML" {
                        (lucide(ICON_REFRESH, 12))
                    }
                }
            }
            @if snapshot.agents.is_empty() {
                div class="rs-muted" style="font-size:0.74rem;" { "No matching agent configured." }
            } @else {
                @for entry in &snapshot.agents {
                    (render_agent_quota_card(entry, show_agent_header, now_secs))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_quota::AgentQuotaGroup;

    #[test]
    fn formats_reset_countdown_cleanly() {
        let now = 1_796_600_000_i64;
        assert_eq!(
            format_reset_countdown_at(&(now + 45).to_string(), now).as_deref(),
            Some("in <1m")
        );
        assert_eq!(
            format_reset_countdown_at(&(now + 3 * 3600 + 20 * 60).to_string(), now).as_deref(),
            Some("in 3h 20m")
        );
        assert_eq!(
            format_reset_countdown_at(&(now + 2 * 86_400 + 5 * 3600).to_string(), now).as_deref(),
            Some("in 2d 5h")
        );
        assert_eq!(format_reset_countdown_at("1970-01-01T00:00:00Z", now), None);
    }

    #[test]
    fn renders_quota_partial_with_htmx_refresh_and_bars() {
        let snap = AgentQuotaResponse {
            fetched_at: 1_796_600_000,
            host_count: 1,
            agents: vec![AgentQuotaEntry {
                agent_id: "agy".to_owned(),
                label: "Antigravity".to_owned(),
                status: "ok".to_owned(),
                source: "cli:agy".to_owned(),
                groups: vec![AgentQuotaGroup {
                    name: "Gemini Models".to_owned(),
                    description: None,
                    buckets: vec![AgentQuotaBucket {
                        id: "gemini-5h".to_owned(),
                        label: "Five Hour Limit Remaining".to_owned(),
                        window: Some("5h".to_owned()),
                        remaining_fraction: Some(0.87),
                        used_fraction: Some(0.13),
                        reset_time: None,
                        description: None,
                    }],
                }],
                fetched_at: 1_796_600_000,
                ..AgentQuotaEntry::default()
            }],
        };
        let html = render_agent_quota_partial(&snap, "", Some("agy"), Some("agy"), true, false)
            .into_string();
        assert!(html.contains("Account Quota"));
        assert!(html.contains("Gemini Models"));
        assert!(html.contains("87% left"));
        assert!(html.contains("width:87%;background:var(--rs-ok-text);"));
        assert!(html.contains("All agents"));
        assert!(!html.contains("All hosts"));
        assert!(html.contains("hx-sync=\"#rs-usage-quota-host:replace\""));
        assert!(html.contains("/partials/agent-quota?agent=agy&amp;refresh=1&amp;active=agy"));

        let mut fleet_snap = snap;
        fleet_snap.host_count = 2;
        fleet_snap.agents[0].host_id = Some("host-gpu".to_owned());
        fleet_snap.agents[0].host_name = Some("gpu-box".to_owned());
        let fleet_html =
            render_agent_quota_partial(&fleet_snap, "", Some("agy"), Some("agy"), true, true)
                .into_string();
        assert!(fleet_html.contains("This host"));
        assert!(fleet_html.contains("@gpu-box"));
        assert!(fleet_html.contains("scope=all"));
    }
}
