use std::collections::HashMap;

use crate::git_status::{GitFileChange, GitStatusResponse, MAX_GIT_STATUS_FILES, NumstatEntry};

/// Evaluated `.gitattributes` metadata for a single workspace path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct GitFileAttrs {
    pub generated: bool,
    pub vendored: bool,
    pub binary_or_no_diff: bool,
    pub linguist_language: Option<String>,
}

pub(crate) fn strip_repo_prefix(path: &str, prefix: &str) -> Option<String> {
    if prefix.is_empty() {
        return Some(path.to_owned());
    }
    path.strip_prefix(prefix)
        .filter(|rest| !rest.is_empty())
        .map(ToOwned::to_owned)
}

pub(crate) fn normalize_status_paths_for_prefix(files: &mut Vec<GitFileChange>, prefix: &str) {
    files.retain_mut(|file| {
        let Some(rel) = strip_repo_prefix(&file.path, prefix) else {
            return false;
        };
        file.path = rel;
        if let Some(old) = file.old_path.as_deref()
            && let Some(rel_old) = strip_repo_prefix(old, prefix)
        {
            file.old_path = Some(rel_old);
        }
        true
    });
}

pub(crate) fn count_text_lines(bytes: &[u8]) -> usize {
    if bytes.is_empty() {
        return 0;
    }
    let newlines = bytes
        .iter()
        .fold(0usize, |acc, &b| acc + usize::from(b == b'\n'));
    if bytes.last() == Some(&b'\n') {
        newlines
    } else {
        newlines.saturating_add(1)
    }
}

pub(crate) fn trim_incomplete_nul_record(bytes: &[u8]) -> &[u8] {
    match bytes.iter().rposition(|&b| b == 0) {
        Some(pos) => &bytes[..=pos],
        None => &[],
    }
}

fn parse_branch_header(rest: &str) -> (Option<String>, u32, u32) {
    let branch_part = rest.split("...").next().unwrap_or(rest).trim();
    let clean_branch = branch_part
        .strip_prefix("No commits yet on ")
        .unwrap_or(branch_part)
        .split_whitespace()
        .next()
        .unwrap_or(branch_part);
    let branch = (!clean_branch.is_empty()).then(|| clean_branch.to_owned());
    let mut ahead = 0u32;
    let mut behind = 0u32;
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
    (branch, ahead, behind)
}

fn split_xy_status(code: &str) -> (String, bool, Option<String>, Option<String>) {
    let mut chars = code.chars();
    let x = chars.next().unwrap_or(' ');
    let y = chars.next().unwrap_or(' ');
    if code == "??" {
        return ("??".to_owned(), false, None, Some("?".to_owned()));
    }
    let staged = x != ' ' && x != '?';
    let index_status = (x != ' ' && x != '?').then(|| x.to_string());
    let worktree_status = (y != ' ' && y != '?').then(|| y.to_string());
    let status = code.trim().to_owned();
    (status, staged, index_status, worktree_status)
}

fn build_file_change(code: &str, path: String, old_path: Option<String>) -> Option<GitFileChange> {
    if path.is_empty() {
        return None;
    }
    let clean_old = old_path.filter(|p| !p.is_empty() && p != &path);
    let (status, staged, index_status, worktree_status) = split_xy_status(code);
    Some(GitFileChange {
        path,
        status,
        staged,
        added: 0,
        removed: 0,
        binary: false,
        generated: false,
        vendored: false,
        old_path: clean_old,
        index_status,
        worktree_status,
    })
}

/// Parses `git status --porcelain=v1 -b -uall -z` NUL-delimited output.
pub(crate) fn parse_porcelain_z_status(bytes: &[u8]) -> GitStatusResponse {
    let mut branch: Option<String> = None;
    let mut ahead = 0u32;
    let mut behind = 0u32;
    let mut files = Vec::new();

    let mut records = bytes.split(|&b| b == 0).peekable();
    while let Some(raw_rec) = records.next() {
        if raw_rec.is_empty() {
            continue;
        }
        let rec = String::from_utf8_lossy(raw_rec);
        if let Some(rest) = rec.strip_prefix("## ") {
            let (b, a, bh) = parse_branch_header(rest);
            branch = b;
            ahead = a;
            behind = bh;
            continue;
        }
        if files.len() >= MAX_GIT_STATUS_FILES {
            break;
        }
        if rec.len() < 4 || !rec.is_char_boundary(2) || !rec.is_char_boundary(3) {
            continue;
        }
        let code = &rec[..2];
        let dest_path = rec[3..].to_owned();
        // In `-z` porcelain v1, rename/copy records emit `XY NEW_PATH\0OLD_PATH\0`.
        let is_rename_or_copy = code.contains('R') || code.contains('C');
        let old_path = if is_rename_or_copy {
            records
                .next()
                .map(|b| String::from_utf8_lossy(b).into_owned())
        } else {
            None
        };
        if let Some(change) = build_file_change(code, dest_path, old_path) {
            files.push(change);
        }
    }

    GitStatusResponse {
        is_repo: true,
        branch,
        ahead,
        behind,
        files,
    }
}

/// Parses newline-delimited `git status --porcelain=v1 -b` output.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn parse_porcelain_status(output: &str) -> GitStatusResponse {
    let mut branch: Option<String> = None;
    let mut ahead = 0u32;
    let mut behind = 0u32;
    let mut files = Vec::new();

    for line in output.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            let (b, a, bh) = parse_branch_header(rest);
            branch = b;
            ahead = a;
            behind = bh;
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
        let (path, old_path) = if let Some((old_raw, new_raw)) = raw_path.rsplit_once(" -> ") {
            (
                new_raw.trim_matches('"').to_owned(),
                Some(old_raw.trim_matches('"').to_owned()),
            )
        } else {
            (raw_path.trim_matches('"').to_owned(), None)
        };
        if let Some(change) = build_file_change(code, path, old_path) {
            files.push(change);
        }
    }

    GitStatusResponse {
        is_repo: true,
        branch,
        ahead,
        behind,
        files,
    }
}

/// Parses `git diff --numstat -z` NUL-delimited output, resolving renames and binary entries.
pub(crate) fn parse_numstat_z(bytes: &[u8]) -> Vec<(String, NumstatEntry)> {
    let mut out = Vec::new();
    let mut tokens = bytes.split(|&b| b == 0);
    while let Some(raw_tok) = tokens.next() {
        if raw_tok.is_empty() {
            continue;
        }
        let tok = String::from_utf8_lossy(raw_tok);
        let mut cols = tok.splitn(3, '\t');
        let (Some(a_str), Some(r_str), Some(path_part)) = (cols.next(), cols.next(), cols.next())
        else {
            continue;
        };
        let a_trim = a_str.trim();
        let r_trim = r_str.trim();
        let binary = a_trim == "-" || r_trim == "-";
        let added = a_trim.parse::<u32>().unwrap_or(0);
        let removed = r_trim.parse::<u32>().unwrap_or(0);
        let stat = NumstatEntry {
            added,
            removed,
            binary,
        };
        if path_part.is_empty() {
            // Rename/copy format in `-z`: `ADDED\tREMOVED\t\0OLD_PATH\0NEW_PATH\0`.
            let Some(_old_bytes) = tokens.next() else {
                break;
            };
            let Some(new_bytes) = tokens.next() else {
                break;
            };
            let new_path = String::from_utf8_lossy(new_bytes).into_owned();
            if !new_path.is_empty() {
                out.push((new_path, stat));
            }
        } else {
            out.push((path_part.to_owned(), stat));
        }
    }
    out
}

/// Parses newline-delimited `git diff --numstat` output (including `{old => new}` renames).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn parse_numstat(output: &str) -> Vec<(String, NumstatEntry)> {
    let mut out = Vec::new();
    for line in output.lines() {
        let mut cols = line.splitn(3, '\t');
        let (Some(a_str), Some(r_str), Some(raw_path)) = (cols.next(), cols.next(), cols.next())
        else {
            continue;
        };
        let a_trim = a_str.trim();
        let r_trim = r_str.trim();
        let binary = a_trim == "-" || r_trim == "-";
        let added = a_trim.parse::<u32>().unwrap_or(0);
        let removed = r_trim.parse::<u32>().unwrap_or(0);
        let resolved = resolve_numstat_rename_path(raw_path.trim());
        if !resolved.is_empty() {
            out.push((
                resolved,
                NumstatEntry {
                    added,
                    removed,
                    binary,
                },
            ));
        }
    }
    out
}

fn resolve_numstat_rename_path(raw: &str) -> String {
    if let Some(open) = raw.find('{')
        && let Some(rel_close) = raw[open..].find('}')
    {
        let close = open + rel_close;
        let inner = &raw[open + 1..close];
        if let Some((_, new_part)) = inner.split_once(" => ") {
            let prefix = &raw[..open];
            let suffix = &raw[close + 1..];
            let joined = format!("{prefix}{new_part}{suffix}");
            return joined.replace("//", "/");
        }
    }
    if let Some((_, new_part)) = raw.split_once(" => ") {
        return new_part.trim().to_owned();
    }
    raw.to_owned()
}

/// Parses `git show --name-status -z --format=` NUL-delimited output into
/// `dest_path -> (normalized_status, Option<old_path>)`.
pub(crate) fn parse_name_status_z(bytes: &[u8]) -> HashMap<String, (String, Option<String>)> {
    let mut out = HashMap::new();
    let mut tokens = bytes.split(|&b| b == 0);
    while let Some(raw_status) = tokens.next() {
        if raw_status.is_empty() {
            continue;
        }
        let status_str = String::from_utf8_lossy(raw_status);
        let status_trim = status_str.trim();
        let Some(first_ch) = status_trim.chars().next() else {
            continue;
        };
        let norm_status = first_ch.to_string();
        if matches!(first_ch, 'R' | 'C') {
            let Some(old_raw) = tokens.next() else {
                break;
            };
            let Some(new_raw) = tokens.next() else {
                break;
            };
            let old_path = String::from_utf8_lossy(old_raw).into_owned();
            let new_path = String::from_utf8_lossy(new_raw).into_owned();
            if !new_path.is_empty() {
                out.insert(
                    new_path,
                    (norm_status, (!old_path.is_empty()).then_some(old_path)),
                );
            }
        } else {
            let Some(path_raw) = tokens.next() else {
                break;
            };
            let path = String::from_utf8_lossy(path_raw).into_owned();
            if !path.is_empty() {
                out.insert(path, (norm_status, None));
            }
        }
    }
    out
}

/// Parses `git check-attr --stdin -z ...` NUL-delimited triples (`<path>\0<attr>\0<value>\0`)
/// into per-path [`GitFileAttrs`] covering `linguist-generated`, `linguist-vendored`,
/// `linguist-language`, `binary`, and `diff`.
pub(crate) fn parse_check_attr_z(bytes: &[u8]) -> HashMap<String, GitFileAttrs> {
    let mut out: HashMap<String, GitFileAttrs> = HashMap::new();
    let mut fields = bytes.split(|&b| b == 0);
    while let Some(raw_path) = fields.next() {
        if raw_path.is_empty() {
            continue;
        }
        let Some(raw_attr) = fields.next() else {
            break;
        };
        let Some(raw_val) = fields.next() else {
            break;
        };
        let path = String::from_utf8_lossy(raw_path).into_owned();
        let val = String::from_utf8_lossy(raw_val);
        let is_truthy = val.eq_ignore_ascii_case("true") || val.eq_ignore_ascii_case("set");
        let is_falsy = val.eq_ignore_ascii_case("false") || val.eq_ignore_ascii_case("unset");
        let entry = out.entry(path).or_default();
        match raw_attr {
            b"linguist-generated" => entry.generated = is_truthy,
            b"linguist-vendored" => entry.vendored = is_truthy,
            b"binary" => {
                if is_truthy {
                    entry.binary_or_no_diff = true;
                }
            }
            b"diff" => {
                if is_falsy {
                    entry.binary_or_no_diff = true;
                }
            }
            b"linguist-language" => {
                let trimmed = val.trim();
                if !trimmed.is_empty()
                    && !trimmed.eq_ignore_ascii_case("unspecified")
                    && !trimmed.eq_ignore_ascii_case("unset")
                    && !trimmed.eq_ignore_ascii_case("set")
                {
                    entry.linguist_language = Some(trimmed.to_owned());
                }
            }
            _ => {}
        }
    }
    out
}
