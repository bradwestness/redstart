use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

pub(crate) use crate::workspace_cmd::run_git_stdout_bounded;
use crate::workspace_cmd::{GPU_COMMAND_TIMEOUT, run_command_stdout_bounded};

const MAX_FILE_BYTES: usize = 128 * 1024;
const MAX_RAW_MEDIA_BYTES: usize = 8 * 1024 * 1024;
const MAX_GIT_STATUS_BYTES: usize = 2 * 1024 * 1024;
const MAX_GIT_STATUS_FILES: usize = 2_000;
const MAX_GPU_OUTPUT_BYTES: usize = 256 * 1024;
const DEFAULT_FILE_LIMIT: usize = 1000;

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlight: Option<crate::highlight::SemanticHighlight>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceFilesResponse {
    pub cwd: String,
    pub files: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DirectoryEntry {
    pub name: String,
    pub path: String,
    pub is_git_repo: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DirectoryListResponse {
    pub current_dir: String,
    pub parent_dir: Option<String>,
    pub filter: String,
    pub exists: bool,
    pub entries: Vec<DirectoryEntry>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlight: Option<crate::highlight::SemanticHighlight>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_usage_pct: Option<f64>,
    pub mem_used_mb: Option<u64>,
    pub mem_total_mb: Option<u64>,
    pub disk_used_gb: Option<f64>,
    pub disk_total_gb: Option<f64>,
    pub gpu: Option<GpuStats>,
    pub gpus: Vec<GpuStats>,
    pub running_agents: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_interval_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub charts: Vec<crate::host_charts_svg::HostChartSvg>,
}

/// Validates that `rel_path` is a safe relative path with no traversal (`..`), drive prefixes,
/// root components, or NUL bytes. Safe for both existing and deleted git paths.
pub(crate) fn validate_relative_path(rel_path: &str) -> Result<(), String> {
    if rel_path.is_empty() || rel_path.contains('\0') {
        return Err("invalid relative path".to_owned());
    }
    let mut saw_normal = false;
    for comp in Path::new(rel_path).components() {
        match comp {
            Component::Normal(_) => saw_normal = true,
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err("path escapes workspace root".to_owned());
            }
        }
    }
    if !saw_normal {
        return Err("invalid relative path".to_owned());
    }
    Ok(())
}

/// Resolves a relative file path strictly inside `cwd`, rejecting path traversal attempts.
pub fn resolve_contained_path(cwd: &Path, rel_path: &str) -> Result<PathBuf, String> {
    validate_relative_path(rel_path)?;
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

async fn resolve_contained_path_async(cwd: &Path, rel_path: &str) -> Result<PathBuf, String> {
    validate_relative_path(rel_path)?;
    let canonical_cwd = tokio::fs::canonicalize(cwd)
        .await
        .map_err(|err| format!("invalid workspace directory: {err}"))?;
    let candidate = canonical_cwd.join(rel_path);
    let canonical_target = tokio::fs::canonicalize(&candidate)
        .await
        .map_err(|err| format!("file not found: {err}"))?;
    if !canonical_target.starts_with(&canonical_cwd) {
        return Err("path escapes workspace root".to_owned());
    }
    Ok(canonical_target)
}

async fn read_regular_file_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<(Vec<u8>, bool, u64), String> {
    let (file, meta) = crate::workspace_download::open_regular_file_hardened(path).await?;
    let size_bytes = meta.len();
    let mut buf = Vec::with_capacity(
        usize::try_from(size_bytes)
            .unwrap_or(max_bytes)
            .min(max_bytes + 1),
    );
    let limit = u64::try_from(max_bytes.saturating_add(1)).unwrap_or(u64::MAX);
    file.take(limit)
        .read_to_end(&mut buf)
        .await
        .map_err(|err| format!("failed reading file: {err}"))?;
    let truncated = buf.len() > max_bytes;
    if truncated {
        buf.truncate(max_bytes);
    }
    Ok((buf, truncated, size_bytes))
}

/// Collects git branch, ahead/behind counts, and changed file list with line stats.
pub async fn git_status_summary(cwd: &Path) -> GitStatusResponse {
    let mut status_cmd = Command::new("git");
    status_cmd
        .arg("-C")
        .arg(cwd)
        .args(["status", "--porcelain=v1", "-b"]);
    let Ok((stdout_bytes, status_truncated)) =
        run_git_stdout_bounded(status_cmd, MAX_GIT_STATUS_BYTES).await
    else {
        return empty_git_status();
    };
    let stdout = String::from_utf8_lossy(&stdout_bytes);
    let usable_status = if status_truncated {
        stdout.rsplit_once('\n').map_or("", |(head, _)| head)
    } else {
        stdout.as_ref()
    };
    let mut parsed = parse_porcelain_status(usable_status);
    if parsed.files.is_empty() {
        return parsed;
    }

    // Enrich with added/removed line counts from working tree + staged diffs.
    let mut numstats: HashMap<String, (u32, u32)> = HashMap::new();
    for args in [
        ["diff", "--numstat"].as_slice(),
        ["diff", "--cached", "--numstat"].as_slice(),
    ] {
        let mut diff_cmd = Command::new("git");
        diff_cmd.arg("-C").arg(cwd).args(args);
        if let Ok((diff_bytes, diff_truncated)) =
            run_git_stdout_bounded(diff_cmd, MAX_GIT_STATUS_BYTES).await
        {
            let text = String::from_utf8_lossy(&diff_bytes);
            let usable_diff = if diff_truncated {
                text.rsplit_once('\n').map_or("", |(head, _)| head)
            } else {
                text.as_ref()
            };
            for (path, (a, r)) in parse_numstat(usable_diff) {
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
    validate_relative_path(rel_path)?;

    let mut diff_text = String::new();
    let mut was_truncated = false;
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .args(["--literal-pathspecs", "diff", "HEAD", "--", rel_path]);
    if let Ok((bytes, truncated)) = run_git_stdout_bounded(cmd, MAX_FILE_BYTES).await {
        diff_text = String::from_utf8_lossy(&bytes).into_owned();
        was_truncated = truncated;
    }

    if diff_text.trim().is_empty() {
        let mut cmd2 = Command::new("git");
        cmd2.arg("-C")
            .arg(cwd)
            .args(["--literal-pathspecs", "diff", "--", rel_path]);
        if let Ok((bytes, truncated)) = run_git_stdout_bounded(cmd2, MAX_FILE_BYTES).await {
            diff_text = String::from_utf8_lossy(&bytes).into_owned();
            was_truncated = truncated;
        }
    }

    // For untracked files, synthesize a standard unified diff from the file contents.
    if diff_text.trim().is_empty()
        && let Ok(path) = resolve_contained_path_async(cwd, rel_path).await
        && let Ok((bytes, truncated, _)) = read_regular_file_bounded(&path, MAX_FILE_BYTES).await
    {
        was_truncated = truncated;
        diff_text = synthesize_untracked_diff(rel_path, &bytes);
    }

    let (diff, extra_truncated) = truncate_utf8(&diff_text, MAX_FILE_BYTES);
    let highlight = crate::highlight::highlight_path_async(Some(rel_path), true, &diff).await;
    Ok(GitDiffResponse {
        path: rel_path.to_owned(),
        diff,
        truncated: was_truncated || extra_truncated,
        highlight,
    })
}

/// Lists `.gitignore`-aware files inside `cwd`, optionally filtered by case-insensitive substring `query`.
pub async fn list_workspace_files(
    cwd: &Path,
    query: Option<&str>,
    limit: Option<usize>,
) -> WorkspaceFilesResponse {
    let cap = limit.unwrap_or(DEFAULT_FILE_LIMIT).clamp(1, 2000);
    let q = query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);

    let mut ls_cmd = Command::new("git");
    ls_cmd
        .arg("-C")
        .arg(cwd)
        .args(["ls-files", "--cached", "--others", "--exclude-standard"]);
    let all_files = if let Ok((stdout, _)) = run_git_stdout_bounded(ls_cmd, 2 * 1024 * 1024).await {
        String::from_utf8_lossy(&stdout)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>()
    } else {
        let cwd_owned = cwd.to_path_buf();
        tokio::task::spawn_blocking(move || walk_directory_bounded(&cwd_owned, 4, 2000))
            .await
            .unwrap_or_default()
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

fn synthesize_untracked_diff(rel_path: &str, bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let hdr = format!("diff --git a/{rel_path} b/{rel_path}\nnew file mode 100644\n");
    if is_likely_binary(rel_path, bytes) {
        return format!("{hdr}Binary files /dev/null and b/{rel_path} differ\n");
    }
    let preview = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = preview.lines().collect();
    let mut synth = format!("{hdr}--- /dev/null\n+++ b/{rel_path}\n");
    if !lines.is_empty() {
        let _ = writeln!(synth, "@@ -0,0 +1,{} @@", lines.len());
        for line in lines {
            let _ = writeln!(synth, "+{line}");
        }
    }
    synth
}

/// Reads a single file strictly contained within `cwd`, detecting binary media vs UTF-8 text.
pub async fn read_workspace_file(
    cwd: &Path,
    rel_path: &str,
) -> Result<WorkspaceFileContentResponse, String> {
    let path = resolve_contained_path_async(cwd, rel_path).await?;
    let mime_type = infer_mime_type(rel_path).to_owned();

    let (bytes, truncated, size_bytes) = read_regular_file_bounded(&path, MAX_FILE_BYTES).await?;
    if is_likely_binary(rel_path, &bytes) {
        return Ok(WorkspaceFileContentResponse {
            path: rel_path.to_owned(),
            content: String::new(),
            line_count: 0,
            truncated: false,
            is_binary: true,
            mime_type,
            size_bytes,
            highlight: None,
        });
    }

    let content = String::from_utf8_lossy(&bytes).into_owned();
    let line_count = content.lines().count();
    let highlight = crate::highlight::highlight_path_async(Some(rel_path), false, &content).await;
    Ok(WorkspaceFileContentResponse {
        path: rel_path.to_owned(),
        content,
        line_count,
        truncated,
        is_binary: false,
        mime_type,
        size_bytes,
        highlight,
    })
}

/// Reads raw bytes for media/document preview strictly inside `cwd` (capped at 8 MB).
pub async fn read_workspace_raw_file(
    cwd: &Path,
    rel_path: &str,
) -> Result<(Vec<u8>, &'static str), String> {
    let path = resolve_contained_path_async(cwd, rel_path).await?;
    let (bytes, truncated, size_bytes) =
        read_regular_file_bounded(&path, MAX_RAW_MEDIA_BYTES).await?;
    if truncated || size_bytes > MAX_RAW_MEDIA_BYTES as u64 {
        return Err("file exceeds 8 MB raw preview limit".to_owned());
    }
    Ok((bytes, infer_mime_type(rel_path)))
}

/// Collects live cross-platform workstation telemetry (Linux, macOS, Windows).
pub async fn collect_host_stats(cwd: &Path, running_agents: Vec<String>) -> HostStatsResponse {
    let cwd_owned = cwd.to_path_buf();
    let (
        hostname,
        uptime_secs,
        load_avg,
        cpu_cores,
        mem_used_mb,
        mem_total_mb,
        disk_used_gb,
        disk_total_gb,
    ) = tokio::task::spawn_blocking(move || collect_sysinfo_stats(&cwd_owned))
        .await
        .unwrap_or_else(|_| {
            (
                "workstation".to_owned(),
                None,
                None,
                std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get),
                None,
                None,
                None,
                None,
            )
        });
    let gpus = read_gpu_stats().await;
    let gpu = gpus.first().cloned();

    HostStatsResponse {
        hostname,
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        uptime_secs,
        load_avg,
        cpu_cores,
        cpu_usage_pct: None,
        mem_used_mb,
        mem_total_mb,
        disk_used_gb,
        disk_total_gb,
        gpu,
        gpus,
        running_agents,
        sample_interval_secs: None,
        sample_count: None,
        window: None,
        charts: Vec::new(),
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
        if files.len() >= MAX_GIT_STATUS_FILES {
            break;
        }
        if line.len() < 4 || !line.is_char_boundary(2) || !line.is_char_boundary(3) {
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
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                if depth < max_depth {
                    stack.push((path, depth + 1));
                }
            } else if file_type.is_file()
                && let Ok(rel) = path.strip_prefix(root)
            {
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

#[allow(clippy::type_complexity, clippy::cast_precision_loss)]
fn collect_sysinfo_stats(
    cwd: &Path,
) -> (
    String,
    Option<u64>,
    Option<[f64; 3]>,
    usize,
    Option<u64>,
    Option<u64>,
    Option<f64>,
    Option<f64>,
) {
    use sysinfo::{Disks, MemoryRefreshKind, RefreshKind, System};

    let hostname = System::host_name()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .unwrap_or_else(|| "workstation".to_owned());

    let uptime = System::uptime();
    let uptime_secs = (uptime > 0).then_some(uptime);

    let la = System::load_average();
    let load_avg = if la.one > 0.0 || la.five > 0.0 || la.fifteen > 0.0 || cfg!(unix) {
        Some([la.one, la.five, la.fifteen])
    } else {
        None
    };

    let cpu_cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);

    let sys = System::new_with_specifics(
        RefreshKind::nothing().with_memory(MemoryRefreshKind::everything()),
    );
    let total_mem_bytes = sys.total_memory();
    let used_mem_bytes = sys.used_memory();
    let mem_total_mb = (total_mem_bytes > 0).then_some(total_mem_bytes / (1024 * 1024));
    let mem_used_mb = (total_mem_bytes > 0).then_some(used_mem_bytes / (1024 * 1024));

    let canonical_cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let disks = Disks::new_with_refreshed_list();
    let best_disk = disks
        .iter()
        .filter(|d| canonical_cwd.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .or_else(|| disks.first());

    let (disk_used_gb, disk_total_gb) = best_disk.map_or((None, None), |d| {
        let total = d.total_space();
        let used = total.saturating_sub(d.available_space());
        let gib = 1024.0 * 1024.0 * 1024.0;
        (Some(used as f64 / gib), Some(total as f64 / gib))
    });

    (
        hostname,
        uptime_secs,
        load_avg,
        cpu_cores,
        mem_used_mb,
        mem_total_mb,
        disk_used_gb,
        disk_total_gb,
    )
}

pub(crate) fn parse_nvidia_smi_csv(stdout: &str) -> Vec<GpuStats> {
    let mut gpus = Vec::new();
    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split(',').map(str::trim).collect();
        if parts.len() >= 5 && !parts[0].is_empty() {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let temp_c = parts[1]
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(|v| v.round() as u32);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let util_pct = parts[2]
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(|v| v.round() as u32);
            let mem_used_mb = parts[3].parse::<u64>().ok();
            let mem_total_mb = parts[4].parse::<u64>().ok();
            gpus.push(GpuStats {
                name: parts[0].to_owned(),
                temp_c,
                util_pct,
                mem_used_mb,
                mem_total_mb,
            });
        }
    }
    gpus
}

pub(crate) async fn read_gpu_stats() -> Vec<GpuStats> {
    // 1. NVIDIA (cross-platform: Linux & Windows)
    let mut cmd = Command::new("nvidia-smi");
    cmd.args([
        "--query-gpu=name,temperature.gpu,utilization.gpu,memory.used,memory.total",
        "--format=csv,noheader,nounits",
    ]);
    if let Ok((stdout, _)) =
        run_command_stdout_bounded(cmd, MAX_GPU_OUTPUT_BYTES, GPU_COMMAND_TIMEOUT).await
    {
        let parsed = parse_nvidia_smi_csv(&String::from_utf8_lossy(&stdout));
        if !parsed.is_empty() {
            return parsed;
        }
    }

    read_platform_gpu_stats().await
}

#[cfg(target_os = "linux")]
#[allow(clippy::unused_async)]
async fn read_platform_gpu_stats() -> Vec<GpuStats> {
    let mut gpus = Vec::new();
    if let Ok(drm) = std::fs::read_dir("/sys/class/drm") {
        let mut entries: Vec<_> = drm.flatten().collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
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
                gpus.push(GpuStats {
                    name: format!("GPU ({name})"),
                    temp_c,
                    util_pct,
                    mem_used_mb: vram_used,
                    mem_total_mb: vram_total,
                });
            }
        }
    }
    gpus
}

#[cfg(target_os = "macos")]
async fn read_platform_gpu_stats() -> Vec<GpuStats> {
    let mut gpus = Vec::new();
    let mut cmd = Command::new("system_profiler");
    cmd.args(["SPDisplaysDataType", "-json"]);
    if let Ok((stdout, false)) =
        run_command_stdout_bounded(cmd, MAX_GPU_OUTPUT_BYTES, GPU_COMMAND_TIMEOUT).await
        && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&stdout)
        && let Some(items) = val.get("SPDisplaysDataType").and_then(|v| v.as_array())
    {
        for item in items {
            let Some(name) = item
                .get("sppci_model")
                .or_else(|| item.get("_name"))
                .and_then(|v| v.as_str())
            else {
                continue;
            };
            gpus.push(GpuStats {
                name: name.to_owned(),
                temp_c: None,
                util_pct: None,
                mem_used_mb: None,
                mem_total_mb: None,
            });
        }
    }
    gpus
}

#[cfg(target_os = "windows")]
async fn read_platform_gpu_stats() -> Vec<GpuStats> {
    let mut gpus = Vec::new();
    let mut cmd = Command::new("powershell");
    cmd.args([
        "-NoProfile",
        "-Command",
        "Get-CimInstance Win32_VideoController | ForEach-Object { \"$($_.Name),$($_.AdapterRAM)\" }",
    ]);
    if let Ok((stdout, _)) =
        run_command_stdout_bounded(cmd, MAX_GPU_OUTPUT_BYTES, GPU_COMMAND_TIMEOUT).await
    {
        for line in String::from_utf8_lossy(&stdout).lines() {
            let mut parts = line.splitn(2, ',');
            let name = parts.next().unwrap_or("").trim();
            if name.is_empty() {
                continue;
            }
            let mem_total_mb = parts
                .next()
                .and_then(|s| s.trim().parse::<u64>().ok())
                .filter(|b| *b > 0)
                .map(|b| b / (1024 * 1024));
            gpus.push(GpuStats {
                name: name.to_owned(),
                temp_c: None,
                util_pct: None,
                mem_used_mb: None,
                mem_total_mb,
            });
        }
    }
    gpus
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
#[allow(clippy::unused_async)]
async fn read_platform_gpu_stats() -> Vec<GpuStats> {
    Vec::new()
}

fn expand_tilde_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~"
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        return PathBuf::from(home);
    }
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(trimmed)
}

/// Lists subdirectories for folder browsing and live path autocomplete on the host.
pub async fn list_host_directories(
    raw_path: Option<&str>,
    fallback_cwd: &Path,
) -> DirectoryListResponse {
    let raw_owned = raw_path.map_or_default(str::trim).to_owned();
    let fallback_owned = fallback_cwd.to_path_buf();
    tokio::task::spawn_blocking(move || list_host_directories_sync(&raw_owned, &fallback_owned))
        .await
        .unwrap_or_else(|_| DirectoryListResponse {
            current_dir: fallback_cwd.display().to_string(),
            parent_dir: None,
            filter: String::new(),
            exists: false,
            entries: Vec::new(),
        })
}

fn list_host_directories_sync(raw_path: &str, fallback_cwd: &Path) -> DirectoryListResponse {
    let candidate = if raw_path.is_empty() {
        fallback_cwd.to_path_buf()
    } else {
        expand_tilde_path(raw_path)
    };

    let (browse_dir, filter, exists) = if candidate.is_dir() {
        (candidate, String::new(), true)
    } else if let Some(parent) = candidate.parent()
        && parent.is_dir()
    {
        let prefix = candidate
            .file_name()
            .map_or_default(|n| n.to_string_lossy().into_owned());
        (parent.to_path_buf(), prefix, false)
    } else {
        return DirectoryListResponse {
            current_dir: candidate.display().to_string(),
            parent_dir: candidate.parent().map(|p| p.display().to_string()),
            filter: String::new(),
            exists: false,
            entries: Vec::new(),
        };
    };

    let filter_lower = filter.to_lowercase();
    let show_hidden = filter.starts_with('.');
    let mut entries = Vec::new();
    if let Ok(read_dir) = std::fs::read_dir(&browse_dir) {
        for entry in read_dir.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            let is_dir = ft.is_dir() || (ft.is_symlink() && entry.path().is_dir());
            if !is_dir {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if !show_hidden && name.starts_with('.') {
                continue;
            }
            if !filter_lower.is_empty() && !name.to_lowercase().contains(&filter_lower) {
                continue;
            }
            let full_path = entry.path();
            let is_git_repo = full_path.join(".git").exists();
            entries.push(DirectoryEntry {
                name,
                path: full_path.display().to_string(),
                is_git_repo,
            });
        }
    }

    entries.sort_by(|a, b| {
        let a_prefix = !filter_lower.is_empty() && a.name.to_lowercase().starts_with(&filter_lower);
        let b_prefix = !filter_lower.is_empty() && b.name.to_lowercase().starts_with(&filter_lower);
        b_prefix
            .cmp(&a_prefix)
            .then_with(|| b.is_git_repo.cmp(&a.is_git_repo))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    entries.truncate(100);

    let parent_dir = browse_dir.parent().map(|p| p.display().to_string());
    DirectoryListResponse {
        current_dir: browse_dir.display().to_string(),
        parent_dir,
        filter,
        exists,
        entries,
    }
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
    fn caps_git_porcelain_file_list() {
        use std::fmt::Write as _;
        let mut sample = String::from("## main\n");
        for i in 0..(MAX_GIT_STATUS_FILES + 500) {
            let _ = writeln!(sample, "?? file_{i:05}.txt");
        }
        let parsed = parse_porcelain_status(&sample);
        assert!(parsed.is_repo);
        assert_eq!(parsed.files.len(), MAX_GIT_STATUS_FILES);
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

    #[test]
    fn parses_multi_gpu_nvidia_smi_csv_with_float_temps() {
        let sample = "\
NVIDIA GeForce RTX 3090, 33.66, 0, 23289, 24576
NVIDIA GeForce RTX 4060 Ti, 45.29, 50, 7605, 16380
";
        let gpus = parse_nvidia_smi_csv(sample);
        assert_eq!(gpus.len(), 2);
        assert_eq!(gpus[0].name, "NVIDIA GeForce RTX 3090");
        assert_eq!(gpus[0].temp_c, Some(34));
        assert_eq!(gpus[0].util_pct, Some(0));
        assert_eq!(gpus[0].mem_used_mb, Some(23289));
        assert_eq!(gpus[0].mem_total_mb, Some(24576));
        assert_eq!(gpus[1].name, "NVIDIA GeForce RTX 4060 Ti");
        assert_eq!(gpus[1].temp_c, Some(45));
        assert_eq!(gpus[1].util_pct, Some(50));
    }

    #[test]
    fn lists_and_autocompletes_host_directories() {
        let cwd = std::env::current_dir().expect("cwd");
        let listing = list_host_directories_sync(&cwd.display().to_string(), &cwd);
        assert!(listing.exists);
        assert_eq!(listing.filter, "");
        assert_ne!(listing.entries.len(), 0);

        let partial = cwd.join("sr").display().to_string();
        let filtered = list_host_directories_sync(&partial, &cwd);
        assert!(!filtered.exists);
        assert_eq!(filtered.filter, "sr");
        assert!(filtered.entries.iter().any(|e| e.name == "src"));
    }
}
