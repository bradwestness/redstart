//! Minimal `.editorconfig` reader (`tab_width` / `indent_size`) and JSONC comment / trailing-comma
//! sanitizer shared with `workspace_vscode_settings`.

use std::path::Path;

use crate::workspace_vscode_settings::{
    glob_matches_ci, load_vscode_settings, normalize_rel_path, path_glob_matches,
};

const MAX_EDITORCONFIG_BYTES: usize = 64 * 1024;
const MAX_PARENT_WALK_DEPTH: usize = 8;

/// Resolves the effective display tab width for `rel_path`, checking per-file `.editorconfig`
/// (`tab_width` / `indent_size`) first and falling back to `.vscode/settings.json` `editor.tabSize`.
#[must_use]
pub fn resolve_effective_tab_size(cwd: &Path, rel_path: &str) -> Option<u8> {
    if let Some(ec) = resolve_editorconfig_tab_size(cwd, rel_path) {
        return Some(ec);
    }
    load_vscode_settings(cwd).tab_size
}

/// Reads `.editorconfig` files from repository/root down to `cwd` and resolves `tab_width` or
/// `indent_size` (`1..=16`) for `rel_path`.
#[must_use]
pub fn resolve_editorconfig_tab_size(cwd: &Path, rel_path: &str) -> Option<u8> {
    let norm = normalize_rel_path(rel_path);
    if norm.is_empty() {
        return None;
    }
    let mut configs = Vec::new();
    let mut cur = Some(cwd);
    for _ in 0..=MAX_PARENT_WALK_DEPTH {
        let Some(dir) = cur else {
            break;
        };
        let candidate = dir.join(".editorconfig");
        if candidate.is_file()
            && std::fs::metadata(&candidate).is_ok_and(|m| m.len() <= MAX_EDITORCONFIG_BYTES as u64)
            && let Ok(text) = std::fs::read_to_string(&candidate)
        {
            let is_root = editorconfig_is_root(&text);
            configs.push(text);
            if is_root {
                break;
            }
        }
        if dir.join(".git").exists() {
            break;
        }
        cur = dir.parent();
    }
    configs.reverse();
    let mut tab_width: Option<u8> = None;
    let mut indent_size: Option<u8> = None;
    for text in &configs {
        apply_editorconfig_text(text, &norm, &mut tab_width, &mut indent_size);
    }
    tab_width.or(indent_size)
}

fn editorconfig_is_root(text: &str) -> bool {
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') {
            break;
        }
        if let Some((k, v)) = line.split_once('=')
            && k.trim().eq_ignore_ascii_case("root")
            && v.trim().eq_ignore_ascii_case("true")
        {
            return true;
        }
    }
    false
}

fn apply_editorconfig_text(
    text: &str,
    norm_path: &str,
    tab_width: &mut Option<u8>,
    indent_size: &mut Option<u8>,
) {
    let mut active = false;
    let basename = norm_path.rsplit('/').next().unwrap_or(norm_path);
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(section) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            active = editorconfig_section_matches(section.trim(), norm_path, basename);
            continue;
        }
        if !active {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let parsed = v
            .trim()
            .parse::<u8>()
            .ok()
            .filter(|&n| (1..=16).contains(&n));
        if key.eq_ignore_ascii_case("tab_width") {
            if parsed.is_some() {
                *tab_width = parsed;
            }
        } else if key.eq_ignore_ascii_case("indent_size") && parsed.is_some() {
            *indent_size = parsed;
        }
    }
}

fn editorconfig_section_matches(section: &str, norm_path: &str, basename: &str) -> bool {
    if section == "*" {
        return true;
    }
    if let Some(open) = section.find('{')
        && let Some(rel_close) = section[open + 1..].find('}')
    {
        let close = open + 1 + rel_close;
        let prefix = &section[..open];
        let suffix = &section[close + 1..];
        return section[open + 1..close].split(',').any(|alt| {
            let expanded = format!("{prefix}{}{suffix}", alt.trim());
            editorconfig_section_matches(&expanded, norm_path, basename)
        });
    }
    if section.contains('/') {
        path_glob_matches(section, norm_path)
    } else {
        glob_matches_ci(section, basename)
    }
}

/// Strips `//` and `/* ... */` comments plus trailing commas from JSONC text while preserving
/// string literals intact.
pub(crate) fn strip_jsonc_comments_and_trailing_commas(input: &str) -> String {
    let mut no_comments = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    let mut in_str = false;
    let mut escaped = false;

    while i < chars.len() {
        let ch = chars[i];
        if in_str {
            no_comments.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if ch == '"' {
            in_str = true;
            no_comments.push(ch);
            i += 1;
            continue;
        }
        if ch == '/' && chars.get(i + 1) == Some(&'/') {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            continue;
        }
        no_comments.push(ch);
        i += 1;
    }

    strip_trailing_commas(&no_comments)
}

fn strip_trailing_commas(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut in_str = false;
    let mut escaped = false;

    while i < chars.len() {
        let ch = chars[i];
        if in_str {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if ch == '"' {
            in_str = true;
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == ',' {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if matches!(chars.get(j), Some(&'}' | &']')) {
                i += 1;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}
