use std::path::Path;

use serde::Serialize;
use tokio::process::Command;

use crate::git_rail_layout::{SemanticRailRow, compute_commit_graph, rail_palette_vec};
use crate::highlight::{SemanticHighlight, highlight_path_async};
use crate::workspace::{run_git_stdout_bounded, validate_relative_path};

const DEFAULT_HISTORY_LIMIT: usize = 80;
const MAX_HISTORY_LIMIT: usize = 250;
const MAX_COMMIT_DIFF_BYTES: usize = 128 * 1024;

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
pub async fn git_history_graph(
    cwd: &Path,
    path_filter: Option<&str>,
    limit: Option<usize>,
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
    } else {
        cmd.args(["--topo-order", "--all"]);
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

fn parse_numstat_output(raw: &str) -> Vec<CommitFileStat> {
    let mut stats = Vec::new();
    for line in raw.lines() {
        let mut parts = line.splitn(3, '\t');
        let Some(added_raw) = parts.next() else {
            continue;
        };
        let Some(removed_raw) = parts.next() else {
            continue;
        };
        let Some(path_raw) = parts.next().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let binary = added_raw == "-" || removed_raw == "-";
        let added = added_raw.parse::<u32>().unwrap_or(0);
        let removed = removed_raw.parse::<u32>().unwrap_or(0);
        stats.push(CommitFileStat {
            path: path_raw.to_owned(),
            added,
            removed,
            binary,
        });
    }
    stats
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

    let meta_out = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args([
            "show",
            "--no-patch",
            "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s%x1f%b",
            trimmed,
        ])
        .output()
        .await
        .map_err(|err| format!("failed to run git show metadata: {err}"))?;
    if !meta_out.status.success() {
        return Err(String::from_utf8_lossy(&meta_out.stderr).trim().to_owned());
    }
    let meta = parse_commit_metadata(&String::from_utf8_lossy(&meta_out.stdout), trimmed);

    let mut stat_cmd = Command::new("git");
    stat_cmd.arg("-C").arg(cwd).args([
        "--literal-pathspecs",
        "show",
        "-m",
        "--first-parent",
        "--numstat",
        "--format=",
        trimmed,
    ]);
    if let Some(rel) = clean_path {
        stat_cmd.arg("--").arg(rel);
    }
    let files = match run_git_stdout_bounded(stat_cmd, 512 * 1024).await {
        Ok((bytes, _)) => parse_numstat_output(&String::from_utf8_lossy(&bytes)),
        Err(_) => Vec::new(),
    };

    let mut patch_cmd = Command::new("git");
    patch_cmd.arg("-C").arg(cwd).args([
        "--literal-pathspecs",
        "show",
        "-m",
        "--first-parent",
        "--format=",
        "--patch",
        "--no-color",
        trimmed,
    ]);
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
mod tests {
    use super::*;

    fn mk(hash: &str, parents: &[&str], refs: &[&str]) -> RawCommit {
        RawCommit {
            hash: hash.to_owned(),
            parents: parents.iter().map(|s| (*s).to_owned()).collect(),
            author: "Alex".to_owned(),
            timestamp: 1_700_000_000,
            subject: format!("Commit {hash}"),
            refs: refs.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn parses_git_log_records_with_refs_and_multiple_parents() {
        let sample = "aaaa1111\x1fbbbb2222 cccc3333\x1fBrad\x1f1700000100\x1fMerge branch feat\x1fHEAD -> main, tag: v1.0\n";
        let parsed = parse_git_log_output(sample);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].hash, "aaaa1111");
        assert_eq!(parsed[0].parents, vec!["bbbb2222", "cccc3333"]);
        assert_eq!(parsed[0].refs, vec!["HEAD -> main", "tag: v1.0"]);
    }

    #[test]
    fn lays_out_complex_octopus_merge_and_parallel_branches_without_collisions() {
        // Complex DAG:
        // M (octopus merge of A, B, C)
        // A -> base
        // B -> base
        // C -> root2 (disconnected subtree!)
        // base -> root1
        // root1 (no parents)
        // root2 (no parents)
        let raw = vec![
            mk("M", &["A", "B", "C"], &["HEAD -> main"]),
            mk("A", &["base"], &["feat-a"]),
            mk("B", &["base"], &["feat-b"]),
            mk("C", &["root2"], &["feat-c"]),
            mk("base", &["root1"], &[]),
            mk("root1", &[], &[]),
            mk("root2", &[], &[]),
        ];

        let (max_lanes, commits) = compute_commit_graph(raw);
        assert!(
            max_lanes >= 3,
            "expected at least 3 lanes for octopus merge, got {max_lanes}"
        );
        assert_eq!(commits.len(), 7);

        // Octopus merge M should have 3 distinct outgoing edges (0->0, 0->1, 0->2)
        let m = &commits[0];
        assert_eq!(m.col, 0);
        assert_eq!(m.out_edges.len(), 3);
        assert_eq!(m.out_edges[0].to_col, 0);
        assert_eq!(m.out_edges[1].to_col, 1);
        assert_eq!(m.out_edges[2].to_col, 2);

        // A and B both converge on `base`; `B` should route into A's lane (`base`).
        let b = &commits[2];
        assert_eq!(b.out_edges.len(), 1);
        assert_eq!(b.out_edges[0].to_col, 0);

        // Both roots terminate cleanly with 0 outgoing edges.
        assert_eq!(commits[5].out_edges.len(), 0);
        assert_eq!(commits[6].out_edges.len(), 0);
    }

    #[test]
    fn parses_commit_metadata_and_numstats() {
        let meta_raw = "430be5bd268c16d5\x1faaaa1111 bbbb2222\x1fAlex Dev\x1falex@example.com\x1f1796248716\x1fLink to SDK\x1fBody line 1\nBody line 2\n";
        let meta = parse_commit_metadata(meta_raw, "fallback");
        assert_eq!(meta.hash, "430be5bd268c16d5");
        assert_eq!(meta.parents, vec!["aaaa1111", "bbbb2222"]);
        assert_eq!(meta.author, "Alex Dev");
        assert_eq!(meta.author_email, "alex@example.com");
        assert_eq!(meta.timestamp, 1_796_248_716);
        assert_eq!(meta.subject, "Link to SDK");
        assert_eq!(meta.body, "Body line 1\nBody line 2");

        let numstat = "12\t3\tdocs/plugin-authoring.md\n-\t-\tassets/logo.png\n";
        let stats = parse_numstat_output(numstat);
        assert_eq!(stats.len(), 2);
        assert_eq!(
            stats[0],
            CommitFileStat {
                path: "docs/plugin-authoring.md".to_owned(),
                added: 12,
                removed: 3,
                binary: false,
            }
        );
        assert_eq!(
            stats[1],
            CommitFileStat {
                path: "assets/logo.png".to_owned(),
                added: 0,
                removed: 0,
                binary: true,
            }
        );
    }
}
