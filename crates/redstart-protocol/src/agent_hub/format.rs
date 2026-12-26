//! Text sanitization, display label normalization, and compact telemetry formatters for
//! the Visual Session Tree & Live DAG Agent Hub.

use crate::pty_status::is_unsafe_terminal_char;

use super::{AgentHubTelemetrySummary, MAX_AGENT_HUB_BADGE_CHARS};

/// Strips unsafe control/bidi characters, collapses whitespace runs, and bounds length.
#[must_use]
pub fn sanitize_hub_text(raw: &str, max_chars: usize) -> Option<String> {
    let mut out = String::new();
    let mut count = 0usize;
    let mut prev_ws = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !prev_ws && !out.is_empty() {
                if count >= max_chars {
                    break;
                }
                out.push(' ');
                count += 1;
                prev_ws = true;
            }
            continue;
        }
        if is_unsafe_terminal_char(ch) {
            continue;
        }
        if count >= max_chars {
            break;
        }
        out.push(ch);
        count += 1;
        prev_ws = false;
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Maps canonical ACP agent IDs (and `remote_<host>_<agent>_<hash>` tunnel IDs) to
/// human-readable display names, falling back to the raw ID when unknown.
#[must_use]
pub fn agent_display_label(agent_id: &str) -> &str {
    let canonical = {
        let mut parts = agent_id.split('_');
        match (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) {
            (Some("remote"), Some(_), Some(agent_part), Some(_), None) => agent_part,
            _ => agent_id,
        }
    };
    match canonical {
        "agy" | "antigravity" => "Antigravity",
        "qwen" | "qwen-code" => "Qwen Code",
        "claude" | "claude-code" => "Claude Code",
        "codex" => "Codex",
        "gemini" => "Gemini",
        "opencode" => "OpenCode",
        "goose" => "Goose",
        "omp" | "oh-my-pi" => "Oh My Pi",
        _ => agent_id,
    }
}

/// Formats a millisecond duration compactly (`3.2s`, `45s`, `12m 31s`, `50h 10m`).
#[must_use]
pub fn format_duration_compact(duration_ms: u64) -> String {
    if duration_ms < 10_000 {
        let tenths = (duration_ms + 50) / 100;
        return format!("{}.{}s", tenths / 10, tenths % 10);
    }
    let whole_secs = (duration_ms / 1000) + u64::from(duration_ms % 1000 >= 500);
    if whole_secs < 60 {
        format!("{whole_secs}s")
    } else if whole_secs < 3600 {
        let mins = whole_secs / 60;
        let secs = whole_secs % 60;
        if secs == 0 {
            format!("{mins}m")
        } else {
            format!("{mins}m {secs}s")
        }
    } else {
        let hours = whole_secs / 3600;
        let mins = (whole_secs % 3600) / 60;
        if mins == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h {mins}m")
        }
    }
}

/// Formats a compact human-readable telemetry badge (e.g. `"claude-sonnet · 1.2k out · 48 tok/s · 2m 15s"`).
#[must_use]
pub fn format_telemetry_compact(t: &AgentHubTelemetrySummary) -> String {
    let mut parts = Vec::new();
    if let Some(model) = t
        .model_id
        .as_deref()
        .and_then(|m| sanitize_hub_text(m, MAX_AGENT_HUB_BADGE_CHARS))
    {
        parts.push(model);
    }
    if t.turns > 0 {
        parts.push(if t.turns == 1 {
            "1 turn".to_owned()
        } else {
            format!("{} turns", t.turns)
        });
    }
    let total_tok = t.input_tokens.saturating_add(t.output_tokens);
    if total_tok > 0 {
        parts.push(format!("{} tok", format_compact_count(total_tok)));
    }
    if let Some(tps) = t.tokens_per_sec.filter(|v| v.is_finite() && *v > 0.0) {
        parts.push(format!("{tps:.0} t/s"));
    }
    if t.duration_ms > 0 {
        parts.push(format_duration_compact(t.duration_ms));
    }
    if t.tool_calls > 0 {
        parts.push(format!("{} tools", t.tool_calls));
    }
    parts.join(" · ")
}

fn format_compact_count(n: u64) -> String {
    if n >= 1_000_000 {
        let tenths = (n + 50_000) / 100_000;
        format!("{}.{}M", tenths / 10, tenths % 10)
    } else if n >= 1_000 {
        let tenths = (n + 50) / 100;
        format!("{}.{}k", tenths / 10, tenths % 10)
    } else {
        n.to_string()
    }
}
