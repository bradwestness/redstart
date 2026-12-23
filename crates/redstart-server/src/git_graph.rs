use std::path::Path;

use serde::Serialize;
use tokio::process::Command;

use crate::git_rail_layout::{SemanticRailRow, compute_commit_graph, rail_palette_vec};
use crate::git_status::{parse_name_status_z, parse_numstat_z, trim_incomplete_nul_record};
use crate::highlight::{SemanticHighlight, highlight_path_async};
use crate::workspace::{run_git_stdout_bounded, validate_relative_path};
use crate::workspace_cmd::GIT_PATCH_DIFF_FLAGS;

const DEFAULT_HISTORY_LIMIT: usize = 80;
const MAX_HISTORY_LIMIT: usize = 250;
const MAX_COMMIT_DIFF_BYTES: usize = 128 * 1024;
const MAX_COMMIT_META_BYTES: usize = 256 * 1024;
const MAX_COMMIT_STAT_FILES: usize = 2_000;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GraphEdge {
    pub from_col: usize,
    pub to_col: usize,
    pub color_idx: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GitGraphCommit {
    pub hash: String,
    pub short_hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub timestamp: i64,
    pub subject: String,
    pub refs: Vec<String>,
    pub col: usize,
    pub color_idx: usize,
    /// Active lanes passing straight through this row from top to bottom.
    pub pass_through: Vec<usize>,
    /// Edges entering this commit node from the top of the row (including collapsed duplicate lanes).
    pub in_edges: Vec<GraphEdge>,
    /// Edges leaving this commit node toward the bottom of the row (parents, merges, octopus merges).
    pub out_edges: Vec<GraphEdge>,
    /// Host-computed semantic railway tracks and node descriptor shared by Web and Android renderers.
    pub rail: SemanticRailRow,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CommitFileStat {
    pub path: String,
    pub added: u32,
    pub removed: u32,
    pub binary: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GitCommitDetailResponse {
    pub path: String,
    pub diff: String,
    pub truncated: bool,
    pub hash: String,
    pub short_hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub author_email: String,
    pub timestamp: i64,
    pub subject: String,
    pub body: String,
    pub files: Vec<CommitFileStat>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlight: Option<SemanticHighlight>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GitHistoryResponse {
    pub is_repo: bool,
    pub path: Option<String>,
    pub include_checkpoints: bool,
    pub max_lanes: usize,
    pub rail_palette: Vec<String>,
    pub commits: Vec<GitGraphCommit>,
}

#[derive(Debug, Clone)]
pub(crate) struct RawCommit {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub timestamp: i64,
    pub subject: String,
    pub refs: Vec<String>,
}

/// Fetches git commit history in topological order (for the whole repo or a specific file)
/// and computes multi-branch rail-line DAG coordinates suitable for SVG or Canvas rendering.
///
/// By default (`include_checkpoints = false`), hidden internal Redstart refs (`refs/redstart/*`)
/// are excluded from repo-wide `--all` history so automated checkpoints do not drown out real
/// branch commits.
pub async fn git_history_graph(
    cwd: &Path,
    path_filter: Option<&str>,
    limit: Option<usize>,
    include_checkpoints: bool,
) -> GitHistoryResponse {
    let capped_limit = limit
        .unwrap_or(DEFAULT_HISTORY_LIMIT)
        .clamp(1, MAX_HISTORY_LIMIT);
    let clean_path = path_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    if let Some(rel) = clean_path.as_deref()
        && validate_relative_path(rel).is_err()
    {
        return GitHistoryResponse {
            is_repo: false,
            path: clean_path,
            include_checkpoints,
            max_lanes: 0,
            rail_palette: rail_palette_vec(),
            commits: Vec::new(),
        };
    }

    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(cwd).arg("--literal-pathspecs").arg("log");
    if clean_path.is_some() {
        // Preserve merge topology for file-scoped history so parallel branches still render cleanly.
        cmd.args(["--topo-order", "--full-history", "--simplify-merges"]);
    } else if include_checkpoints {
        cmd.args(["--topo-order", "--all"]);
    } else {
        cmd.args(["--topo-order", "--exclude=refs/redstart/*", "--all"]);
    }
    cmd.arg(format!("-n{capped_limit}"))
        .arg("--pretty=format:%H%x1f%P%x1f%an%x1f%at%x1f%s%x1f%D");

    if let Some(rel) = clean_path.as_deref() {
        cmd.arg("--").arg(rel);
    }

    let Ok((stdout_bytes, _)) = run_git_stdout_bounded(cmd, 1024 * 1024).await else {
        return GitHistoryResponse {
            is_repo: false,
            path: clean_path,
            include_checkpoints,
            max_lanes: 0,
            rail_palette: rail_palette_vec(),
            commits: Vec::new(),
        };
    };

    let stdout = String::from_utf8_lossy(&stdout_bytes);
    let raw = parse_git_log_output(&stdout);
    let (max_lanes, commits) = compute_commit_graph(raw);
    GitHistoryResponse {
        is_repo: true,
        path: clean_path,
        include_checkpoints,
        max_lanes,
        rail_palette: rail_palette_vec(),
        commits,
    }
}

struct CommitMetadata {
    hash: String,
    parents: Vec<String>,
    author: String,
    author_email: String,
    timestamp: i64,
    subject: String,
    body: String,
}

fn parse_commit_metadata(raw: &str, fallback_hash: &str) -> CommitMetadata {
    let mut fields = raw.splitn(7, '\x1f');
    let hash = fields
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_hash)
        .to_owned();
    let parents = fields
        .next()
        .unwrap_or("")
        .split_whitespace()
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    let author = fields.next().unwrap_or("").trim().to_owned();
    let author_email = fields.next().unwrap_or("").trim().to_owned();
    let timestamp = fields
        .next()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(0);
    let subject = fields.next().unwrap_or("").trim().to_owned();
    let body = fields.next().unwrap_or("").trim().to_owned();
    CommitMetadata {
        hash,
        parents,
        author,
        author_email,
        timestamp,
        subject,
        body,
    }
}

pub(crate) fn build_commit_file_stats(
    numstat_bytes: &[u8],
    name_status_bytes: &[u8],
) -> Vec<CommitFileStat> {
    let mut statuses = parse_name_status_z(name_status_bytes);
    parse_numstat_z(numstat_bytes)
        .into_iter()
        .take(MAX_COMMIT_STAT_FILES)
        .map(|(path, stat)| {
            let (status, old_path) = statuses
                .remove(&path)
                .map_or((None, None), |(st, old)| (Some(st), old));
            CommitFileStat {
                path,
                added: stat.added,
                removed: stat.removed,
                binary: stat.binary,
                status,
                old_path,
            }
        })
        .collect()
}

async fn fetch_commit_file_stats(
    cwd: &Path,
    trimmed: &str,
    clean_path: Option<&str>,
) -> Vec<CommitFileStat> {
    let mut stat_cmd = Command::new("git");
    stat_cmd.arg("-C").arg(cwd).args([
        "--literal-pathspecs",
        "show",
        "-m",
        "--first-parent",
        "--numstat",
        "-z",
        "--format=",
        trimmed,
    ]);
    let mut name_status_cmd = Command::new("git");
    name_status_cmd.arg("-C").arg(cwd).args([
        "--literal-pathspecs",
        "show",
        "-m",
        "--first-parent",
        "--name-status",
        "-z",
        "--format=",
        trimmed,
    ]);
    if let Some(rel) = clean_path {
        stat_cmd.arg("--").arg(rel);
        name_status_cmd.arg("--").arg(rel);
    }
    let (stat_res, ns_res) = tokio::join!(
        run_git_stdout_bounded(stat_cmd, 512 * 1024),
        run_git_stdout_bounded(name_status_cmd, 512 * 1024),
    );
    match stat_res {
        Ok((bytes, stat_truncated)) => {
            let usable_stat = if stat_truncated {
                trim_incomplete_nul_record(&bytes)
            } else {
                bytes.as_slice()
            };
            let ns_owned;
            let usable_ns = match ns_res {
                Ok((b, ns_truncated)) => {
                    ns_owned = b;
                    if ns_truncated {
                        trim_incomplete_nul_record(&ns_owned)
                    } else {
                        ns_owned.as_slice()
                    }
                }
                Err(_) => &[],
            };
            build_commit_file_stats(usable_stat, usable_ns)
        }
        Err(_) => Vec::new(),
    }
}

/// Returns structured commit metadata, per-file diff stats, and a clean unified patch
/// for a specific commit hash (optionally scoped to `path_filter`).
pub async fn git_commit_diff(
    cwd: &Path,
    hash: &str,
    path_filter: Option<&str>,
) -> Result<GitCommitDetailResponse, String> {
    let trimmed = hash.trim();
    if trimmed.is_empty() || trimmed.len() > 64 || !trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("invalid commit hash".to_owned());
    }
    let clean_path = path_filter.map(str::trim).filter(|s| !s.is_empty());
    if let Some(rel) = clean_path {
        validate_relative_path(rel)?;
    }

    let mut meta_cmd = Command::new("git");
    meta_cmd.arg("-C").arg(cwd).args([
        "show",
        "--no-patch",
        "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s%x1f%b",
        trimmed,
    ]);
    let (meta_bytes, _) = run_git_stdout_bounded(meta_cmd, MAX_COMMIT_META_BYTES).await?;
    let meta = parse_commit_metadata(&String::from_utf8_lossy(&meta_bytes), trimmed);

    let files = fetch_commit_file_stats(cwd, trimmed, clean_path).await;

    let mut patch_cmd = Command::new("git");
    patch_cmd
        .arg("-C")
        .arg(cwd)
        .args([
            "-c",
            "core.quotePath=false",
            "--literal-pathspecs",
            "show",
            "-m",
            "--first-parent",
            "--format=",
            "--patch",
        ])
        .args(GIT_PATCH_DIFF_FLAGS)
        .arg(trimmed);
    if let Some(rel) = clean_path {
        patch_cmd.arg("--").arg(rel);
    }
    let (patch_bytes, was_truncated) =
        run_git_stdout_bounded(patch_cmd, MAX_COMMIT_DIFF_BYTES).await?;
    let text = String::from_utf8_lossy(&patch_bytes);
    let (diff, extra_truncated) = truncate_utf8_local(&text, MAX_COMMIT_DIFF_BYTES);
    let truncated = was_truncated || extra_truncated;
    let short_hash: String = meta.hash.chars().take(7).collect();
    let highlight = highlight_path_async(clean_path, true, &diff).await;

    Ok(GitCommitDetailResponse {
        path: clean_path.map_or_else(
            || meta.hash.chars().take(10).collect(),
            |p| format!("{p} ({short_hash})"),
        ),
        diff,
        truncated,
        hash: meta.hash,
        short_hash,
        parents: meta.parents,
        author: meta.author,
        author_email: meta.author_email,
        timestamp: meta.timestamp,
        subject: meta.subject,
        body: meta.body,
        files,
        highlight,
    })
}

pub(crate) fn parse_git_log_output(stdout: &str) -> Vec<RawCommit> {
    let mut commits = Vec::new();
    for line in stdout.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let mut fields = line.split('\x1f');
        let Some(hash) = fields.next().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let parents_raw = fields.next().unwrap_or("");
        let parents: Vec<String> = parents_raw
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        let author = fields.next().unwrap_or("").trim().to_owned();
        let timestamp = fields
            .next()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0);
        let subject = fields.next().unwrap_or("").trim().to_owned();
        let refs_raw = fields.next().unwrap_or("");
        let refs: Vec<String> = refs_raw
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();

        commits.push(RawCommit {
            hash: hash.to_owned(),
            parents,
            author,
            timestamp,
            subject,
            refs,
        });
    }
    commits
}

fn truncate_utf8_local(input: &str, max_bytes: usize) -> (String, bool) {
    if input.len() <= max_bytes {
        return (input.to_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    (input[..end].to_owned(), true)
}

#[cfg(test)]
#[path = "git_graph_tests.rs"]
mod tests;
