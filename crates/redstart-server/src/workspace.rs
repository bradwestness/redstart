use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Serialize;
use tokio::process::Command;

const MAX_FILE_BYTES: usize = 128 * 1024;
const MAX_RAW_MEDIA_BYTES: usize = 8 * 1024 * 1024;
const DEFAULT_FILE_LIMIT: usize = 250;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GitFileChange {
    pub path: String,
    pub status: String,
    pub staged: bool,
    pub added: u32,
    pub removed: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GitStatusResponse {
    pub is_repo: bool,
    pub branch: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub files: Vec<GitFileChange>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GitDiffResponse {
    pub path: String,
    pub diff: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceFilesResponse {
    pub cwd: String,
    pub files: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceFileContentResponse {
    pub path: String,
    pub content: String,
    pub line_count: usize,
    pub truncated: bool,
    pub is_binary: bool,
    pub mime_type: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct GpuStats {
    pub name: String,
    pub temp_c: Option<u32>,
    pub util_pct: Option<u32>,
    pub mem_used_mb: Option<u64>,
    pub mem_total_mb: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostStatsResponse {
    pub hostname: String,
    pub os: String,
    pub arch: String,
    pub uptime_secs: Option<u64>,
    pub load_avg: Option<[f64; 3]>,
    pub cpu_cores: usize,
    pub mem_used_mb: Option<u64>,
    pub mem_total_mb: Option<u64>,
    pub disk_used_gb: Option<f64>,
    pub disk_total_gb: Option<f64>,
    pub gpu: Option<GpuStats>,
    pub running_agents: Vec<String>,
}

/// Resolves a relative file path strictly inside `cwd`, rejecting path traversal attempts.
pub fn resolve_contained_path(cwd: &Path, rel_path: &str) -> Result<PathBuf, String> {
    if rel_path.is_empty() || rel_path.starts_with('/') || rel_path.contains('\0') {
        return Err("invalid relative path".to_owned());
    }
    let canonical_cwd =
        std::fs::canonicalize(cwd).map_err(|err| format!("invalid workspace directory: {err}"))?;
    let candidate = canonical_cwd.join(rel_path);
    let canonical_target =
        std::fs::canonicalize(&candidate).map_err(|err| format!("file not found: {err}"))?;
    if !canonical_target.starts_with(&canonical_cwd) {
        return Err("path escapes workspace root".to_owned());
    }
    Ok(canonical_target)
}

/// Collects git branch, ahead/behind counts, and changed file list with line stats.
pub async fn git_status_summary(cwd: &Path) -> GitStatusResponse {
    let Ok(out) = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["status", "--porcelain=v1", "-b"])
        .output()
        .await
    else {
        return empty_git_status();
    };
    if !out.status.success() {
        return empty_git_status();
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut parsed = parse_porcelain_status(&stdout);

    // Enrich with added/removed line counts from working tree + staged diffs.
    let mut numstats: HashMap<String, (u32, u32)> = HashMap::new();
    for args in [
        vec!["diff", "--numstat"],
        vec!["diff", "--cached", "--numstat"],
    ] {
        if let Ok(diff_out) = Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(&args)
            .output()
            .await
            && diff_out.status.success()
        {
            let text = String::from_utf8_lossy(&diff_out.stdout);
            for (path, (a, r)) in parse_numstat(&text) {
                let entry = numstats.entry(path).or_insert((0, 0));
                entry.0 = entry.0.saturating_add(a);
                entry.1 = entry.1.saturating_add(r);
            }
        }
    }

    for file in &mut parsed.files {
        if let Some((a, r)) = numstats.get(&file.path) {
            file.added = *a;
            file.removed = *r;
        }
    }
    parsed
}

/// Returns the unified diff for a single file inside `cwd` (including synthetic diff for untracked files).
pub async fn git_file_diff(cwd: &Path, rel_path: &str) -> Result<GitDiffResponse, String> {
    if rel_path.is_empty() || rel_path.starts_with('/') || rel_path.contains("..") {
        return Err("invalid file path".to_owned());
    }

    let mut diff_text = String::new();
    if let Ok(out) = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["diff", "HEAD", "--", rel_path])
        .output()
        .await
        && out.status.success()
    {
        diff_text = String::from_utf8_lossy(&out.stdout).into_owned();
    }

    if diff_text.trim().is_empty()
        && let Ok(out) = Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(["diff", "--", rel_path])
            .output()
            .await
        && out.status.success()
    {
        diff_text = String::from_utf8_lossy(&out.stdout).into_owned();
    }

    // For untracked files, synthesize a unified diff from the file contents.
    if diff_text.trim().is_empty()
        && let Ok(path) = resolve_contained_path(cwd, rel_path)
        && let Ok(bytes) = tokio::fs::read(&path).await
    {
        let preview = String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_FILE_BYTES)]);
        let mut synth = format!("--- /dev/null\n+++ b/{rel_path}\n");
        for line in preview.lines() {
            synth.push('+');
            synth.push_str(line);
            synth.push('\n');
        }
        diff_text = synth;
    }

    let (diff, truncated) = truncate_utf8(&diff_text, MAX_FILE_BYTES);
    Ok(GitDiffResponse {
        path: rel_path.to_owned(),
        diff,
        truncated,
    })
}

/// Lists `.gitignore`-aware files inside `cwd`, optionally filtered by case-insensitive substring `query`.
pub async fn list_workspace_files(
    cwd: &Path,
    query: Option<&str>,
    limit: Option<usize>,
) -> WorkspaceFilesResponse {
    let cap = limit.unwrap_or(DEFAULT_FILE_LIMIT).clamp(1, 1000);
    let q = query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);

    let all_files = if let Ok(out) = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["ls-files", "--cached", "--others", "--exclude-standard"])
        .output()
        .await
        && out.status.success()
    {
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>()
    } else {
        walk_directory_bounded(cwd, 4, 2000)
    };

    let mut matched = Vec::new();
    let mut truncated = false;
    for path in all_files {
        if let Some(ref needle) = q
            && !path.to_lowercase().contains(needle)
        {
            continue;
        }
        if matched.len() >= cap {
            truncated = true;
            break;
        }
        matched.push(path);
    }

    WorkspaceFilesResponse {
        cwd: cwd.display().to_string(),
        files: matched,
        truncated,
    }
}

/// Infers a MIME type from a file path's extension.
#[must_use]
pub fn infer_mime_type(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "pdf" => "application/pdf",
        "md" | "markdown" => "text/markdown; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "html" | "htm" => "text/html; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "zip" | "jar" | "apk" => "application/zip",
        "wasm" => "application/wasm",
        _ => "text/plain; charset=utf-8",
    }
}

fn is_likely_binary(path: &str, bytes: &[u8]) -> bool {
    let mime = infer_mime_type(path);
    if mime.starts_with("image/") && mime != "image/svg+xml" {
        return true;
    }
    if mime.starts_with("audio/")
        || mime.starts_with("video/")
        || mime == "application/pdf"
        || mime == "application/zip"
        || mime == "application/wasm"
    {
        return true;
    }
    let sample = &bytes[..bytes.len().min(8192)];
    sample.contains(&0)
}

/// Reads a single file strictly contained within `cwd`, detecting binary media vs UTF-8 text.
pub async fn read_workspace_file(
    cwd: &Path,
    rel_path: &str,
) -> Result<WorkspaceFileContentResponse, String> {
    let path = resolve_contained_path(cwd, rel_path)?;
    let meta = tokio::fs::metadata(&path)
        .await
        .map_err(|err| format!("failed reading metadata: {err}"))?;
    let size_bytes = meta.len();
    let mime_type = infer_mime_type(rel_path).to_owned();

    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|err| format!("failed reading file: {err}"))?;
    if is_likely_binary(rel_path, &bytes) {
        return Ok(WorkspaceFileContentResponse {
            path: rel_path.to_owned(),
            content: String::new(),
            line_count: 0,
            truncated: false,
            is_binary: true,
            mime_type,
            size_bytes,
        });
    }

    let truncated = bytes.len() > MAX_FILE_BYTES;
    let slice = &bytes[..bytes.len().min(MAX_FILE_BYTES)];
    let content = String::from_utf8_lossy(slice).into_owned();
    let line_count = content.lines().count();
    Ok(WorkspaceFileContentResponse {
        path: rel_path.to_owned(),
        content,
        line_count,
        truncated,
        is_binary: false,
        mime_type,
        size_bytes,
    })
}

/// Reads raw bytes for media/document preview strictly inside `cwd` (capped at 8 MB).
pub async fn read_workspace_raw_file(
    cwd: &Path,
    rel_path: &str,
) -> Result<(Vec<u8>, &'static str), String> {
    let path = resolve_contained_path(cwd, rel_path)?;
    let meta = tokio::fs::metadata(&path)
        .await
        .map_err(|err| format!("failed reading metadata: {err}"))?;
    if meta.len() > MAX_RAW_MEDIA_BYTES as u64 {
        return Err("file exceeds 8 MB raw preview limit".to_owned());
    }
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|err| format!("failed reading file: {err}"))?;
    Ok((bytes, infer_mime_type(rel_path)))
}

/// Collects live workstation telemetry (CPU load, RAM, disk, optional GPU, running agents).
pub async fn collect_host_stats(cwd: &Path, running_agents: Vec<String>) -> HostStatsResponse {
    let hostname = read_hostname();
    let uptime_secs = read_proc_uptime();
    let load_avg = read_proc_loadavg();
    let (mem_used_mb, mem_total_mb) = read_proc_meminfo();
    let (disk_used_gb, disk_total_gb) = read_disk_usage(cwd).await;
    let gpu = read_gpu_stats().await;
    let cpu_cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);

    HostStatsResponse {
        hostname,
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        uptime_secs,
        load_avg,
        cpu_cores,
        mem_used_mb,
        mem_total_mb,
        disk_used_gb,
        disk_total_gb,
        gpu,
        running_agents,
    }
}

fn empty_git_status() -> GitStatusResponse {
    GitStatusResponse {
        is_repo: false,
        branch: None,
        ahead: 0,
        behind: 0,
        files: Vec::new(),
    }
}

pub(crate) fn parse_porcelain_status(output: &str) -> GitStatusResponse {
    let mut branch: Option<String> = None;
    let mut ahead = 0u32;
    let mut behind = 0u32;
    let mut files = Vec::new();

    for line in output.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            let branch_part = rest.split("...").next().unwrap_or(rest).trim();
            let clean_branch = branch_part
                .strip_prefix("No commits yet on ")
                .unwrap_or(branch_part)
                .split_whitespace()
                .next()
                .unwrap_or(branch_part);
            if !clean_branch.is_empty() {
                branch = Some(clean_branch.to_owned());
            }
            if let Some(bracket_start) = rest.find('[')
                && let Some(bracket_end) = rest[bracket_start..].find(']')
            {
                let inner = &rest[bracket_start + 1..bracket_start + bracket_end];
                for part in inner.split(',') {
                    let trimmed = part.trim();
                    if let Some(n) = trimmed.strip_prefix("ahead ") {
                        ahead = n.trim().parse().unwrap_or(0);
                    } else if let Some(n) = trimmed.strip_prefix("behind ") {
                        behind = n.trim().parse().unwrap_or(0);
                    }
                }
            }
            continue;
        }
        if line.len() < 4 {
            continue;
        }
        let code = &line[..2];
        let raw_path = line[3..].trim();
        let path = raw_path
            .rsplit(" -> ")
            .next()
            .unwrap_or(raw_path)
            .trim_matches('"')
            .to_owned();
        if path.is_empty() {
            continue;
        }
        let staged = !code.starts_with(' ') && code != "??";
        let status = if code == "??" {
            "??".to_owned()
        } else {
            code.trim().to_owned()
        };
        files.push(GitFileChange {
            path,
            status,
            staged,
            added: 0,
            removed: 0,
        });
    }

    GitStatusResponse {
        is_repo: true,
        branch,
        ahead,
        behind,
        files,
    }
}

pub(crate) fn parse_numstat(output: &str) -> Vec<(String, (u32, u32))> {
    let mut out = Vec::new();
    for line in output.lines() {
        let mut cols = line.splitn(3, '\t');
        let (Some(a_str), Some(r_str), Some(path)) = (cols.next(), cols.next(), cols.next()) else {
            continue;
        };
        let added = a_str.trim().parse::<u32>().unwrap_or(0);
        let removed = r_str.trim().parse::<u32>().unwrap_or(0);
        if !path.trim().is_empty() {
            out.push((path.trim().to_owned(), (added, removed)));
        }
    }
    out
}

fn walk_directory_bounded(root: &Path, max_depth: usize, max_entries: usize) -> Vec<String> {
    const IGNORED: &[&str] = &[
        ".git",
        "target",
        "node_modules",
        ".gradle",
        "build",
        ".idea",
        "__pycache__",
        ".venv",
    ];
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if out.len() >= max_entries {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if out.len() >= max_entries {
                break;
            }
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if IGNORED.contains(&name.as_str()) {
                continue;
            }
            if path.is_dir() {
                if depth < max_depth {
                    stack.push((path, depth + 1));
                }
            } else if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out.sort();
    out
}

fn truncate_utf8(input: &str, max_bytes: usize) -> (String, bool) {
    if input.len() <= max_bytes {
        return (input.to_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    (input[..end].to_owned(), true)
}

fn read_hostname() -> String {
    if let Ok(name) = std::fs::read_to_string("/etc/hostname") {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "workstation".to_owned())
}

fn read_proc_uptime() -> Option<u64> {
    let raw = std::fs::read_to_string("/proc/uptime").ok()?;
    let secs: f64 = raw.split_whitespace().next()?.parse().ok()?;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Some(secs.max(0.0) as u64)
}

fn read_proc_loadavg() -> Option<[f64; 3]> {
    let raw = std::fs::read_to_string("/proc/loadavg").ok()?;
    let mut parts = raw.split_whitespace();
    let l1: f64 = parts.next()?.parse().ok()?;
    let l5: f64 = parts.next()?.parse().ok()?;
    let l15: f64 = parts.next()?.parse().ok()?;
    Some([l1, l5, l15])
}

fn read_proc_meminfo() -> (Option<u64>, Option<u64>) {
    let Ok(raw) = std::fs::read_to_string("/proc/meminfo") else {
        return (None, None);
    };
    let mut total_kb: Option<u64> = None;
    let mut avail_kb: Option<u64> = None;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kb = rest.split_whitespace().next().and_then(|v| v.parse().ok());
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kb = rest.split_whitespace().next().and_then(|v| v.parse().ok());
        }
    }
    match (total_kb, avail_kb) {
        (Some(total), Some(avail)) => {
            (Some(total.saturating_sub(avail) / 1024), Some(total / 1024))
        }
        (Some(total), None) => (None, Some(total / 1024)),
        _ => (None, None),
    }
}

async fn read_disk_usage(cwd: &Path) -> (Option<f64>, Option<f64>) {
    let Ok(out) = Command::new("df").arg("-k").arg(cwd).output().await else {
        return (None, None);
    };
    if !out.status.success() {
        return (None, None);
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let Some(line) = text.lines().nth(1) else {
        return (None, None);
    };
    let cols: Vec<&str> = line.split_whitespace().collect();
    if cols.len() < 4 {
        return (None, None);
    }
    let total_kb: Option<f64> = cols[1].parse().ok();
    let used_kb: Option<f64> = cols[2].parse().ok();
    match (used_kb, total_kb) {
        (Some(u), Some(t)) => (Some(u / (1024.0 * 1024.0)), Some(t / (1024.0 * 1024.0))),
        _ => (None, None),
    }
}

async fn read_gpu_stats() -> Option<GpuStats> {
    if let Ok(out) = Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,temperature.gpu,utilization.gpu,memory.used,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .await
        && out.status.success()
    {
        let line = String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_owned();
        let parts: Vec<&str> = line.split(',').map(str::trim).collect();
        if parts.len() >= 5 && !parts[0].is_empty() {
            return Some(GpuStats {
                name: parts[0].to_owned(),
                temp_c: parts[1].parse().ok(),
                util_pct: parts[2].parse().ok(),
                mem_used_mb: parts[3].parse().ok(),
                mem_total_mb: parts[4].parse().ok(),
            });
        }
    }

    // Fallback: AMD/DRM sysfs temperature & VRAM on Linux (e.g., Bazzite / Radeon).
    let drm = std::fs::read_dir("/sys/class/drm").ok()?;
    for entry in drm.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("card") || name.contains('-') {
            continue;
        }
        let dev = entry.path().join("device");
        let vram_total = std::fs::read_to_string(dev.join("mem_info_vram_total"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(|b| b / (1024 * 1024));
        let vram_used = std::fs::read_to_string(dev.join("mem_info_vram_used"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(|b| b / (1024 * 1024));
        let util_pct = std::fs::read_to_string(dev.join("gpu_busy_percent"))
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok());
        let temp_c = std::fs::read_dir(dev.join("hwmon"))
            .ok()
            .and_then(|mut it| {
                let hw = it.next()?.ok()?.path();
                let milli = std::fs::read_to_string(hw.join("temp1_input"))
                    .ok()?
                    .trim()
                    .parse::<u32>()
                    .ok()?;
                Some(milli / 1000)
            });
        if vram_total.is_some() || temp_c.is_some() || util_pct.is_some() {
            return Some(GpuStats {
                name: format!("GPU ({name})"),
                temp_c,
                util_pct,
                mem_used_mb: vram_used,
                mem_total_mb: vram_total,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_git_porcelain_v1_branch_ahead_behind_and_files() {
        let sample = "\
## main...origin/main [ahead 2, behind 1]
 M crates/redstart-server/src/server.rs
A  crates/redstart-server/src/workspace.rs
?? notes.md
R  old.rs -> new.rs
";
        let parsed = parse_porcelain_status(sample);
        assert!(parsed.is_repo);
        assert_eq!(parsed.branch.as_deref(), Some("main"));
        assert_eq!(parsed.ahead, 2);
        assert_eq!(parsed.behind, 1);
        assert_eq!(parsed.files.len(), 4);
        assert_eq!(parsed.files[0].path, "crates/redstart-server/src/server.rs");
        assert!(!parsed.files[0].staged);
        assert_eq!(
            parsed.files[1].path,
            "crates/redstart-server/src/workspace.rs"
        );
        assert!(parsed.files[1].staged);
        assert_eq!(parsed.files[2].status, "??");
        assert_eq!(parsed.files[3].path, "new.rs");
    }

    #[test]
    fn parses_git_numstat_output() {
        let sample = "14\t3\tsrc/main.rs\n-\t-\tassets/logo.png\n";
        let stats = parse_numstat(sample);
        assert_eq!(stats.len(), 2);
        assert_eq!(stats[0], ("src/main.rs".to_owned(), (14, 3)));
        assert_eq!(stats[1], ("assets/logo.png".to_owned(), (0, 0)));
    }

    #[test]
    fn rejects_path_traversal_outside_workspace() {
        let cwd = std::env::current_dir().expect("cwd");
        assert!(resolve_contained_path(&cwd, "../../etc/passwd").is_err());
        assert!(resolve_contained_path(&cwd, "/etc/passwd").is_err());
    }
}
