//! Pure validation, parsing, and response types for Quick Remote-Agnostic Git Actions.

use std::fmt;

use serde::Serialize;

use crate::git_status::GitStatusResponse;

const MAX_BRANCH_NAME_LEN: usize = 160;
const MAX_REMOTE_NAME_LEN: usize = 96;
const MAX_REL_PATH_LEN: usize = 1024;
const MAX_REMOTE_URLS: usize = 4;

#[derive(Debug)]
pub enum GitActionError {
    BadRequest(String),
    NotRepo(String),
    Conflict(String),
    GitFailed(String),
}

impl fmt::Display for GitActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest(m) | Self::NotRepo(m) | Self::Conflict(m) | Self::GitFailed(m) => {
                f.write_str(m)
            }
        }
    }
}

impl std::error::Error for GitActionError {}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GitBranchEntry {
    pub name: String,
    pub is_current: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GitStashEntry {
    pub ref_name: String,
    pub index: u32,
    pub message: String,
    pub age: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GitRepoMetaResponse {
    pub is_repo: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub detached: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    pub remotes: Vec<String>,
    pub ahead: u32,
    pub behind: u32,
    pub branches: Vec<GitBranchEntry>,
    pub stashes: Vec<GitStashEntry>,
    pub staged_count: usize,
    pub unstaged_count: usize,
    pub untracked_count: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RemoteActionUrl {
    pub url: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GitActionResponse {
    pub ok: bool,
    pub action: String,
    pub summary: String,
    pub output: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote_urls: Vec<RemoteActionUrl>,
    pub status: GitStatusResponse,
}

/// Validates a repository-relative file path before passing it after `--` to `git`.
pub fn validate_git_rel_path(raw: &str) -> Result<String, GitActionError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_REL_PATH_LEN {
        return Err(GitActionError::BadRequest(
            "File path must be between 1 and 1024 characters.".to_owned(),
        ));
    }
    if trimmed.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7f) {
        return Err(GitActionError::BadRequest(
            "File path contains invalid control characters.".to_owned(),
        ));
    }
    let normalized = trimmed.replace('\\', "/");
    if normalized.starts_with('/')
        || normalized.starts_with(':')
        || (normalized.len() >= 2
            && normalized.as_bytes()[0].is_ascii_alphabetic()
            && normalized.as_bytes()[1] == b':')
    {
        return Err(GitActionError::BadRequest(
            "File path must be a relative workspace path.".to_owned(),
        ));
    }
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg == ".git" {
            return Err(GitActionError::BadRequest(format!(
                "Invalid file path segment in '{trimmed}'."
            )));
        }
    }
    Ok(normalized)
}

/// Validates a Git branch name (rejecting option injection, traversal, and invalid ref syntax).
pub fn validate_branch_name(raw: &str) -> Result<String, GitActionError> {
    let name = raw.trim();
    if name.is_empty() || name.len() > MAX_BRANCH_NAME_LEN {
        return Err(GitActionError::BadRequest(
            "Branch name must be between 1 and 160 characters.".to_owned(),
        ));
    }
    if name.starts_with('-')
        || name.starts_with('/')
        || name.ends_with('/')
        || name.starts_with('.')
        || name.ends_with('.')
        || std::path::Path::new(name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lock"))
        || name == "@"
        || name.contains("..")
        || name.contains("//")
        || name.contains("@{")
        || name.contains("/.")
    {
        return Err(GitActionError::BadRequest(format!(
            "Invalid Git branch name: '{name}'."
        )));
    }
    if name.bytes().any(|b| {
        b <= 0x20 || b == 0x7f || matches!(b, b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\')
    }) {
        return Err(GitActionError::BadRequest(format!(
            "Branch name contains disallowed characters: '{name}'."
        )));
    }
    Ok(name.to_owned())
}

/// Validates a Git remote name (e.g. `origin`, `upstream`).
pub fn validate_remote_name(raw: &str) -> Result<String, GitActionError> {
    let name = raw.trim();
    if name.is_empty() || name.len() > MAX_REMOTE_NAME_LEN || name.starts_with('-') {
        return Err(GitActionError::BadRequest(
            "Invalid Git remote name.".to_owned(),
        ));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(GitActionError::BadRequest(format!(
            "Remote name contains disallowed characters: '{name}'."
        )));
    }
    Ok(name.to_owned())
}

/// Strictly validates a stash reference of the form `stash@{N}`.
pub fn validate_stash_ref(raw: &str) -> Result<String, GitActionError> {
    let trimmed = raw.trim();
    let Some(inner) = trimmed
        .strip_prefix("stash@{")
        .and_then(|s| s.strip_suffix('}'))
    else {
        return Err(GitActionError::BadRequest(
            "Invalid stash reference (expected stash@{N}).".to_owned(),
        ));
    };
    if inner.is_empty() || inner.len() > 6 || !inner.bytes().all(|b| b.is_ascii_digit()) {
        return Err(GitActionError::BadRequest(
            "Invalid stash index (expected stash@{N}).".to_owned(),
        ));
    }
    Ok(trimmed.to_owned())
}

/// Parses `git for-each-ref` lines formatted as `%(HEAD)\t%(refname:short)\t%(upstream:short)\t%(upstream:track)`.
#[must_use]
pub fn parse_branches_output(stdout: &str) -> Vec<GitBranchEntry> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let mut parts = line.split('\t');
        let head = parts.next().unwrap_or("").trim();
        let name = parts.next().unwrap_or("").trim();
        if name.is_empty() {
            continue;
        }
        let upstream = parts
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let track = parts.next().unwrap_or("");
        let (ahead, behind) = parse_track_counts(track);
        out.push(GitBranchEntry {
            name: name.to_owned(),
            is_current: head == "*",
            upstream,
            ahead,
            behind,
        });
    }
    out
}

fn parse_track_counts(track: &str) -> (u32, u32) {
    let mut ahead = 0u32;
    let mut behind = 0u32;
    let inner = track.trim().trim_start_matches('[').trim_end_matches(']');
    for part in inner.split(',') {
        let p = part.trim();
        if let Some(rest) = p.strip_prefix("ahead ") {
            ahead = rest.trim().parse().unwrap_or(0);
        } else if let Some(rest) = p.strip_prefix("behind ") {
            behind = rest.trim().parse().unwrap_or(0);
        }
    }
    (ahead, behind)
}

/// Parses `git stash list --format=%gd%x09%cr%x09%gs`.
#[must_use]
pub fn parse_stashes_output(stdout: &str) -> Vec<GitStashEntry> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let mut parts = line.splitn(3, '\t');
        let ref_name = parts.next().unwrap_or("").trim();
        if validate_stash_ref(ref_name).is_err() {
            continue;
        }
        let age = parts.next().unwrap_or("").trim().to_owned();
        let message = parts.next().unwrap_or("").trim().to_owned();
        let index = ref_name
            .strip_prefix("stash@{")
            .and_then(|s| s.strip_suffix('}'))
            .and_then(|n| n.parse::<u32>().ok())
            .unwrap_or(0);
        out.push(GitStashEntry {
            ref_name: ref_name.to_owned(),
            index,
            message,
            age,
        });
    }
    out
}

fn is_safe_remote_http_url(url: &str) -> bool {
    if url
        .bytes()
        .any(|b| b <= 0x20 || b == 0x7f || matches!(b, b'"' | b'\'' | b'<' | b'>'))
    {
        return false;
    }
    if let Some(rest) = url.strip_prefix("https://") {
        return !rest.is_empty() && !rest.starts_with('/') && !rest.contains('@');
    }
    if let Some(rest) = url.strip_prefix("http://") {
        let host_port = rest.split('/').next().unwrap_or("");
        if host_port.contains('@') {
            return false;
        }
        let host = if let Some(bracketed) = host_port.strip_prefix('[') {
            bracketed.split(']').next().unwrap_or("")
        } else {
            host_port.split(':').next().unwrap_or("")
        };
        return matches!(
            host.to_ascii_lowercase().as_str(),
            "localhost" | "127.0.0.1" | "::1"
        );
    }
    false
}

fn label_for_remote_url(url: &str, context_lower: &str) -> String {
    let lower = url.to_ascii_lowercase();
    if lower.contains("/merge_requests/") || context_lower.contains("merge request") {
        "Create Merge Request".to_owned()
    } else if lower.contains("/pull/new")
        || lower.contains("/pulls/new")
        || lower.contains("/pull-requests/new")
        || context_lower.contains("pull request")
    {
        "Create Pull Request".to_owned()
    } else if lower.contains("/compare/") {
        "Compare & Open PR".to_owned()
    } else {
        "Open Remote Link".to_owned()
    }
}

/// Extracts safe, forge-agnostic `remote:` create-PR / create-MR URLs printed by `git push`.
#[must_use]
pub fn extract_remote_pr_urls(output: &str) -> Vec<RemoteActionUrl> {
    let mut results = Vec::new();
    let mut prev_context = String::new();
    for raw_line in output.lines() {
        let trimmed = raw_line.trim();
        let Some(after_remote) = trimmed.strip_prefix("remote:") else {
            prev_context.clear();
            continue;
        };
        let content = after_remote.trim();
        let context_lower = format!(
            "{} {}",
            prev_context.to_ascii_lowercase(),
            content.to_ascii_lowercase()
        );
        for token in content.split_whitespace() {
            let candidate = token
                .trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';'))
                .trim_end_matches('.');
            if !is_safe_remote_http_url(candidate) {
                continue;
            }
            if results
                .iter()
                .any(|existing: &RemoteActionUrl| existing.url == candidate)
            {
                continue;
            }
            results.push(RemoteActionUrl {
                url: candidate.to_owned(),
                label: label_for_remote_url(candidate, &context_lower),
            });
            if results.len() >= MAX_REMOTE_URLS {
                return results;
            }
        }
        content.clone_into(&mut prev_context);
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_paths_branches_remotes_and_stash_refs() {
        assert_eq!(validate_git_rel_path("src/main.rs").unwrap(), "src/main.rs");
        assert_eq!(
            validate_git_rel_path("app/[id]/page.tsx").unwrap(),
            "app/[id]/page.tsx"
        );
        assert!(validate_git_rel_path("../secret").is_err());
        assert!(validate_git_rel_path("/etc/passwd").is_err());
        assert!(validate_git_rel_path(".git/config").is_err());
        assert!(validate_git_rel_path(":(icase)foo").is_err());
        assert!(validate_git_rel_path(":/secret.txt").is_err());
        assert!(validate_git_rel_path(":!foo").is_err());

        assert_eq!(
            validate_branch_name("feat/quick-git-actions").unwrap(),
            "feat/quick-git-actions"
        );
        assert!(validate_branch_name("-c").is_err());
        assert!(validate_branch_name("a..b").is_err());
        assert!(validate_branch_name("bad branch").is_err());
        assert!(validate_branch_name("foo.lock").is_err());

        assert_eq!(validate_remote_name("origin").unwrap(), "origin");
        assert!(validate_remote_name("--upload-pack=sh").is_err());

        assert_eq!(validate_stash_ref("stash@{0}").unwrap(), "stash@{0}");
        assert!(validate_stash_ref("stash@{0};rm").is_err());
        assert!(validate_stash_ref("HEAD~1").is_err());
    }

    #[test]
    fn extracts_github_gitlab_forgejo_remote_urls_and_rejects_unsafe_schemes() {
        let output = "\
remote: Create a pull request for 'feat/foo' on GitHub by visiting:\n\
remote:      https://github.com/acme/repo/pull/new/feat/foo\n\
remote: To create a merge request for feat/foo, visit:\n\
remote:   https://gitlab.example.com/acme/repo/-/merge_requests/new?merge_request%5Bsource_branch%5D=feat%2Ffoo\n\
remote: Create a new pull request for 'feat/foo':\n\
remote:   https://git.home.ts.net/acme/repo/compare/main...feat/foo\n\
remote:   http://evil.example/steal\n\
remote:   javascript:alert(1)\n\
remote:   https://user:pass@github.com/acme/repo/pull/new/foo\n";
        let urls = extract_remote_pr_urls(output);
        assert_eq!(urls.len(), 3);
        assert_eq!(urls[0].label, "Create Pull Request");
        assert_eq!(
            urls[0].url,
            "https://github.com/acme/repo/pull/new/feat/foo"
        );
        assert_eq!(urls[1].label, "Create Merge Request");
        assert_eq!(urls[2].label, "Create Pull Request");
        assert_eq!(
            urls[2].url,
            "https://git.home.ts.net/acme/repo/compare/main...feat/foo"
        );
    }
}
