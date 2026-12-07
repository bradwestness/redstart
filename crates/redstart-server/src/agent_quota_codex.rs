use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::agent_quota::{
    AgentQuotaBucket, AgentQuotaEntry, AgentQuotaGroup, clamp_fraction, opt_str,
    sanitize_reset_time,
};
use crate::env_file::user_home_dir;
use crate::registry::AgentSpec;

const MAX_CODEX_WALK_DEPTH: usize = 5;
const MAX_CODEX_WALK_ENTRIES: usize = 400;
const MAX_CODEX_FILES_TO_SCAN: usize = 6;
const CODEX_TAIL_BYTES: u64 = 256 * 1024;
#[cfg(unix)]
const UNIX_SAFE_OPEN_FLAGS: i32 = libc::O_NONBLOCK | libc::O_NOFOLLOW;

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn format_codex_window_label(slot: &str, window_minutes: Option<u64>) -> String {
    match window_minutes {
        Some(300) => "5-hour window".to_owned(),
        Some(10_080) => "Weekly window".to_owned(),
        Some(1_440) => "Daily window".to_owned(),
        Some(mins) if mins >= 1_440 && mins % 1_440 == 0 => {
            format!("{}-day window", mins / 1_440)
        }
        Some(mins) if mins >= 60 && mins % 60 == 0 => format!("{}-hour window", mins / 60),
        Some(mins) if mins > 0 => format!("{mins}-minute window"),
        _ => match slot {
            "primary" => "Primary window".to_owned(),
            "secondary" => "Secondary window".to_owned(),
            other => other.to_owned(),
        },
    }
}

fn percent_to_fraction(v: f64) -> Option<f64> {
    if !v.is_finite() || v < 0.0 {
        return None;
    }
    Some((v / 100.0).clamp(0.0, 1.0))
}

fn parse_codex_window_bucket(
    slot: &str,
    obj: &serde_json::Map<String, Value>,
    now_secs: u64,
) -> Option<AgentQuotaBucket> {
    let used = obj
        .get("used_percent")
        .or_else(|| obj.get("usedPercent"))
        .and_then(Value::as_f64)
        .and_then(percent_to_fraction)
        .or_else(|| {
            obj.get("used_fraction")
                .or_else(|| obj.get("usedFraction"))
                .and_then(Value::as_f64)
                .and_then(clamp_fraction)
        });
    let remaining = used.map(|u| (1.0 - u).clamp(0.0, 1.0));
    let window_minutes = obj
        .get("window_minutes")
        .or_else(|| obj.get("windowMinutes"))
        .and_then(Value::as_u64);

    let reset_time = obj
        .get("resets_at")
        .or_else(|| obj.get("resetsAt"))
        .and_then(|v| {
            v.as_str()
                .map(str::to_owned)
                .or_else(|| v.as_i64().map(|n| n.to_string()))
        })
        .and_then(|s| sanitize_reset_time(Some(&s)))
        .or_else(|| {
            obj.get("resets_in_seconds")
                .or_else(|| obj.get("resetsInSeconds"))
                .and_then(Value::as_u64)
                .filter(|&secs| secs > 0)
                .map(|secs| now_secs.saturating_add(secs).to_string())
        });

    if used.is_none() && reset_time.is_none() {
        return None;
    }

    Some(AgentQuotaBucket {
        id: format!("codex-{slot}"),
        label: format_codex_window_label(slot, window_minutes),
        window: Some(slot.to_owned()),
        remaining_fraction: remaining,
        used_fraction: used,
        reset_time,
        description: None,
    })
}

/// Scans a Codex rollout JSONL chunk in reverse order and returns the newest `rate_limits` summary.
#[must_use]
pub(crate) fn parse_codex_rate_limits_from_jsonl(
    content: &str,
    now_secs: u64,
) -> Option<(Option<String>, Option<String>, Vec<AgentQuotaGroup>)> {
    for line in content.lines().rev() {
        let trimmed = line.trim();
        if !trimmed.contains("\"rate_limits\"") {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let payload = val.get("payload").and_then(Value::as_object);
        let rate_limits = payload
            .and_then(|p| p.get("rate_limits"))
            .or_else(|| val.get("rate_limits"))
            .and_then(Value::as_object);
        let Some(rl) = rate_limits else {
            continue;
        };

        let plan_type = opt_str(rl, "plan_type").or_else(|| opt_str(rl, "planType"));
        let mut buckets = Vec::new();
        if let Some(p_obj) = rl.get("primary").and_then(Value::as_object)
            && let Some(bucket) = parse_codex_window_bucket("primary", p_obj, now_secs)
        {
            buckets.push(bucket);
        }
        if let Some(s_obj) = rl.get("secondary").and_then(Value::as_object)
            && let Some(bucket) = parse_codex_window_bucket("secondary", s_obj, now_secs)
        {
            buckets.push(bucket);
        }

        let description = Some(summarize_codex_notes(rl, plan_type.as_deref()));
        let groups = if buckets.is_empty() {
            Vec::new()
        } else {
            let group_name = opt_str(rl, "limit_name").unwrap_or_else(|| "Codex".to_owned());
            vec![AgentQuotaGroup {
                name: group_name,
                description: None,
                buckets,
            }]
        };
        return Some((plan_type, description, groups));
    }
    None
}

fn summarize_codex_notes(rl: &serde_json::Map<String, Value>, plan_type: Option<&str>) -> String {
    let mut notes = Vec::new();
    if let Some(plan) = plan_type {
        notes.push(format!("Plan: {plan}"));
    }
    if let Some(credits) = rl.get("credits").and_then(Value::as_object) {
        if credits.get("unlimited").and_then(Value::as_bool) == Some(true) {
            notes.push("Unlimited credits".to_owned());
        } else if let Some(balance) = credits.get("balance").and_then(Value::as_str)
            && !balance.trim().is_empty()
        {
            notes.push(format!("Balance: {}", balance.trim()));
        } else if credits.get("has_credits").and_then(Value::as_bool) == Some(true) {
            notes.push("Credits active".to_owned());
        }
    }
    if let Some(reached) = opt_str(rl, "rate_limit_reached_type") {
        notes.push(format!("Limit reached: {reached}"));
    }
    if notes.is_empty() {
        "Read from latest local Codex session log.".to_owned()
    } else {
        notes.join(" · ")
    }
}

fn read_file_tail_utf8(
    path: &Path,
    canonical_root: &Path,
    max_bytes: u64,
) -> std::io::Result<String> {
    let pre_meta = std::fs::symlink_metadata(path)?;
    if pre_meta.file_type().is_symlink() || !pre_meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "codex session log is not a regular file",
        ));
    }
    let canonical_path = std::fs::canonicalize(path)?;
    if !canonical_path.starts_with(canonical_root) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "codex session log escapes sessions directory",
        ));
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    opts.custom_flags(UNIX_SAFE_OPEN_FLAGS);
    let mut file = opts.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "codex session log is not a regular file",
        ));
    }
    let len = meta.len();
    if len > max_bytes {
        file.seek(SeekFrom::End(
            -(i64::try_from(max_bytes).unwrap_or(i64::MAX)),
        ))?;
    }
    let mut buf = Vec::new();
    file.take(max_bytes).read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn collect_recent_codex_jsonl_files(root: &Path) -> Vec<PathBuf> {
    let Ok(root_meta) = std::fs::symlink_metadata(root) else {
        return Vec::new();
    };
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Vec::new();
    }

    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut files: Vec<(SystemTime, PathBuf)> = Vec::new();
    let mut visited = 0usize;

    while let Some((dir, depth)) = stack.pop() {
        if depth > MAX_CODEX_WALK_DEPTH || visited >= MAX_CODEX_WALK_ENTRIES {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut dir_entries: Vec<std::fs::DirEntry> = entries.flatten().collect();
        // Sort newest lexicographically first (YYYY / MM / DD / rollout-YYYY-MM-DD...) so the
        // traversal budget always prioritizes the most recent session logs.
        dir_entries.sort_by_key(|a| std::cmp::Reverse(a.file_name()));
        let mut subdirs = Vec::new();
        for entry in dir_entries {
            visited += 1;
            if visited > MAX_CODEX_WALK_ENTRIES {
                break;
            }
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                if depth < MAX_CODEX_WALK_DEPTH {
                    subdirs.push((path, depth + 1));
                }
            } else if meta.is_file() && path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                let modified = meta.modified().unwrap_or(UNIX_EPOCH);
                files.push((modified, path));
            }
        }
        for sub in subdirs.into_iter().rev() {
            stack.push(sub);
        }
    }

    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    files
        .into_iter()
        .take(MAX_CODEX_FILES_TO_SCAN)
        .map(|(_, path)| path)
        .collect()
}

pub(crate) fn codex_sessions_dir() -> Option<PathBuf> {
    if let Ok(codex_home) = std::env::var("CODEX_HOME")
        && !codex_home.trim().is_empty()
    {
        return Some(PathBuf::from(codex_home.trim()).join("sessions"));
    }
    user_home_dir().map(|home| home.join(".codex").join("sessions"))
}

pub(crate) fn probe_codex_from_dir(spec: &AgentSpec, sessions_dir: &Path) -> AgentQuotaEntry {
    let now = now_unix_secs();
    if let Ok(root_meta) = std::fs::symlink_metadata(sessions_dir)
        && !root_meta.file_type().is_symlink()
        && root_meta.is_dir()
        && let Ok(canonical_root) = std::fs::canonicalize(sessions_dir)
    {
        for path in collect_recent_codex_jsonl_files(sessions_dir) {
            let Ok(tail) = read_file_tail_utf8(&path, &canonical_root, CODEX_TAIL_BYTES) else {
                continue;
            };
            if let Some((plan_type, description, groups)) =
                parse_codex_rate_limits_from_jsonl(&tail, now)
            {
                return AgentQuotaEntry {
                    agent_id: spec.id.clone(),
                    label: spec.label.clone(),
                    status: "ok".to_owned(),
                    source: "local:codex_sessions".to_owned(),
                    plan_type,
                    description,
                    groups,
                    error: None,
                    fetched_at: now,
                    cached: false,
                };
            }
        }
    }
    AgentQuotaEntry {
        agent_id: spec.id.clone(),
        label: spec.label.clone(),
        status: "unavailable".to_owned(),
        source: "local:codex_sessions".to_owned(),
        plan_type: None,
        description: Some("No local Codex session rate-limit logs found yet.".to_owned()),
        groups: Vec::new(),
        error: None,
        fetched_at: now,
        cached: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_codex_rate_limits_with_windows_and_plan() {
        let jsonl = concat!(
            r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"plan_type":"pro","primary":{"used_percent":35.0,"window_minutes":300,"resets_in_seconds":7200},"secondary":{"used_percent":12.5,"window_minutes":10080,"resets_at":1800000000}}}}"#,
            "\n"
        );
        let (plan, desc, groups) =
            parse_codex_rate_limits_from_jsonl(jsonl, 1_799_000_000).expect("parsed");
        assert_eq!(plan.as_deref(), Some("pro"));
        assert!(desc.unwrap_or_default().contains("Plan: pro"));
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].buckets.len(), 2);
        assert_eq!(groups[0].buckets[0].label, "5-hour window");
        assert!((groups[0].buckets[0].used_fraction.unwrap() - 0.35).abs() < 1e-6);
        assert!((groups[0].buckets[0].remaining_fraction.unwrap() - 0.65).abs() < 1e-6);
        assert_eq!(
            groups[0].buckets[0].reset_time.as_deref(),
            Some("1799007200")
        );
        assert_eq!(groups[0].buckets[1].label, "Weekly window");
    }

    #[test]
    fn parses_codex_enterprise_credits_without_windows() {
        let jsonl = r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":null,"secondary":null,"credits":{"has_credits":true,"unlimited":false,"balance":null},"plan_type":"ent26"}}}"#;
        let (plan, desc, groups) =
            parse_codex_rate_limits_from_jsonl(jsonl, 1_799_000_000).expect("parsed");
        assert_eq!(plan.as_deref(), Some("ent26"));
        assert_eq!(desc.as_deref(), Some("Plan: ent26 · Credits active"));
        assert_eq!(groups, Vec::new());
    }

    #[test]
    fn probe_codex_from_dir_reads_newest_rollout_file() {
        let dir =
            std::env::temp_dir().join(format!("redstart-codex-quota-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sub = dir.join("2026").join("12").join("06");
        std::fs::create_dir_all(&sub).unwrap();
        let file = sub.join("rollout-test.jsonl");
        std::fs::write(
            &file,
            r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"plan_type":"plus","primary":{"used_percent":40,"window_minutes":300,"resets_in_seconds":3600}}}}"#,
        )
        .unwrap();
        let spec = AgentSpec {
            id: "codex".to_owned(),
            label: "Codex".to_owned(),
            command: "codex-acp".to_owned(),
            args: Vec::new(),
            cwd: None,
        };
        let entry = probe_codex_from_dir(&spec, &dir);
        assert_eq!(entry.status, "ok");
        assert_eq!(entry.plan_type.as_deref(), Some("plus"));
        assert_eq!(entry.groups.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_small_used_percent_without_100x_inflation() {
        let jsonl = r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"plan_type":"plus","primary":{"used_percent":1.0,"window_minutes":300},"secondary":{"usedPercent":0.5,"window_minutes":10080}}}}"#;
        let (_, _, groups) =
            parse_codex_rate_limits_from_jsonl(jsonl, 1_799_000_000).expect("parsed");
        let p = &groups[0].buckets[0];
        let s = &groups[0].buckets[1];
        assert!((p.used_fraction.unwrap() - 0.01).abs() < 1e-6);
        assert!((p.remaining_fraction.unwrap() - 0.99).abs() < 1e-6);
        assert!((s.used_fraction.unwrap() - 0.005).abs() < 1e-6);
        assert!((s.remaining_fraction.unwrap() - 0.995).abs() < 1e-6);
    }

    #[test]
    fn finds_newest_date_dir_even_with_over_400_older_entries() {
        let dir = std::env::temp_dir().join(format!(
            "redstart-codex-many-{}",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let old_dir = dir.join("2025").join("01").join("01");
        std::fs::create_dir_all(&old_dir).unwrap();
        for i in 0..450 {
            let p = old_dir.join(format!("rollout-{i:04}.jsonl"));
            std::fs::write(
                &p,
                r#"{"payload":{"rate_limits":{"plan_type":"old","primary":{"used_percent":99}}}}"#,
            )
            .unwrap();
        }
        let new_dir = dir.join("2026").join("12").join("06");
        std::fs::create_dir_all(&new_dir).unwrap();
        std::fs::write(
            new_dir.join("rollout-latest.jsonl"),
            r#"{"payload":{"rate_limits":{"plan_type":"fresh","primary":{"used_percent":5}}}}"#,
        )
        .unwrap();
        let spec = AgentSpec {
            id: "codex".to_owned(),
            label: "Codex".to_owned(),
            command: "codex-acp".to_owned(),
            args: Vec::new(),
            cwd: None,
        };
        let entry = probe_codex_from_dir(&spec, &dir);
        assert_eq!(entry.status, "ok");
        assert_eq!(entry.plan_type.as_deref(), Some("fresh"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_root_and_symlinked_rollout_file() {
        let base = std::env::temp_dir().join(format!(
            "redstart-codex-symlink-{}",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let _ = std::fs::remove_dir_all(&base);
        let real_sessions = base.join("real");
        let link_sessions = base.join("link");
        let outside = base.join("outside.jsonl");
        std::fs::create_dir_all(&real_sessions).unwrap();
        std::fs::write(
            &outside,
            r#"{"payload":{"rate_limits":{"plan_type":"leaked","primary":{"used_percent":10}}}}"#,
        )
        .unwrap();
        std::os::unix::fs::symlink(&outside, real_sessions.join("rollout-link.jsonl")).unwrap();
        std::os::unix::fs::symlink(&real_sessions, &link_sessions).unwrap();

        let spec = AgentSpec {
            id: "codex".to_owned(),
            label: "Codex".to_owned(),
            command: "codex-acp".to_owned(),
            args: Vec::new(),
            cwd: None,
        };
        assert_eq!(
            probe_codex_from_dir(&spec, &link_sessions).status,
            "unavailable"
        );
        assert_eq!(
            probe_codex_from_dir(&spec, &real_sessions).status,
            "unavailable"
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
