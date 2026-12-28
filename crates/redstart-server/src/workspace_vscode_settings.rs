//! Unified loader for workspace `.vscode/settings.json` (JSONC) and `.editorconfig` hints:
//! `explorer.fileNesting.*`, `explorer.compactFolders`, `files.associations`, `files.exclude`,
//! and `editor.tabSize` / `.editorconfig` `tab_width` & `indent_size`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::workspace_editorconfig::strip_jsonc_comments_and_trailing_commas;
pub use crate::workspace_editorconfig::{
    resolve_editorconfig_tab_size, resolve_effective_tab_size,
};

const MAX_SETTINGS_BYTES: usize = 256 * 1024;
const MAX_NESTING_PATTERNS: usize = 256;
const MAX_CHILD_PATTERNS_PER_RULE: usize = 64;
const MAX_MAP_ENTRIES: usize = 256;
const MAX_PARENT_WALK_DEPTH: usize = 8;

/// Parsed VS Code `explorer.fileNesting.*` configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileNestingConfig {
    pub enabled: bool,
    pub expand: bool,
    pub patterns: BTreeMap<String, Vec<String>>,
}

/// Workspace-level VS Code settings relevant to Redstart's file tree, syntax highlighting, and LSP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceVscodeSettings {
    pub file_nesting: FileNestingConfig,
    pub compact_folders: bool,
    pub files_associations: BTreeMap<String, String>,
    pub files_exclude: BTreeMap<String, bool>,
    pub tab_size: Option<u8>,
}

impl Default for WorkspaceVscodeSettings {
    fn default() -> Self {
        Self {
            file_nesting: FileNestingConfig::default(),
            compact_folders: true,
            files_associations: BTreeMap::new(),
            files_exclude: BTreeMap::new(),
            tab_size: None,
        }
    }
}

impl WorkspaceVscodeSettings {
    /// Resolves a `files.associations` language ID override for `rel_path`, choosing the most
    /// specific matching glob pattern.
    #[must_use]
    pub fn resolve_file_association(&self, rel_path: &str) -> Option<&str> {
        if self.files_associations.is_empty() {
            return None;
        }
        let norm = normalize_rel_path(rel_path);
        if norm.is_empty() {
            return None;
        }
        let basename = norm.rsplit('/').next().unwrap_or(&norm);
        let mut best: Option<(usize, &str)> = None;
        for (pattern, lang) in &self.files_associations {
            let trimmed = pattern.trim();
            if trimmed.is_empty() || lang.trim().is_empty() {
                continue;
            }
            let matched = if trimmed.contains('/') {
                path_glob_matches(trimmed, &norm)
            } else {
                glob_matches_ci(trimmed, basename)
            };
            if matched {
                let score = pattern_specificity(trimmed);
                if best.is_none_or(|(prev, _)| score > prev) {
                    best = Some((score, lang.as_str()));
                }
            }
        }
        best.map(|(_, lang)| lang)
    }

    /// Returns `true` when `rel_path` should be hidden by `files.exclude`.
    #[must_use]
    pub fn is_path_excluded(&self, rel_path: &str) -> bool {
        if self.files_exclude.is_empty() {
            return false;
        }
        let norm = normalize_rel_path(rel_path);
        if norm.is_empty() {
            return false;
        }
        let mut decision: Option<(usize, bool)> = None;
        for (pattern, &excluded) in &self.files_exclude {
            let trimmed = pattern.trim();
            if trimmed.is_empty() {
                continue;
            }
            if exclude_glob_matches(trimmed, &norm) {
                let score = pattern_specificity(trimmed);
                if decision.is_none_or(|(prev, _)| score >= prev) {
                    decision = Some((score, excluded));
                }
            }
        }
        decision.is_some_and(|(_, excluded)| excluded)
    }
}

/// Loads `.vscode/settings.json` inside `cwd` (walking up at most [`MAX_PARENT_WALK_DEPTH`] levels
/// without crossing out of the enclosing git repository root).
#[must_use]
pub fn load_vscode_settings(cwd: &Path) -> WorkspaceVscodeSettings {
    let Some(settings_path) = find_vscode_settings_path(cwd) else {
        return WorkspaceVscodeSettings::default();
    };
    let Ok(meta) = std::fs::metadata(&settings_path) else {
        return WorkspaceVscodeSettings::default();
    };
    if !meta.is_file() || meta.len() > MAX_SETTINGS_BYTES as u64 {
        return WorkspaceVscodeSettings::default();
    }
    let Ok(raw) = std::fs::read_to_string(&settings_path) else {
        return WorkspaceVscodeSettings::default();
    };
    parse_vscode_settings_jsonc(&raw)
}

/// Parses `.vscode/settings.json` JSONC text into [`WorkspaceVscodeSettings`].
#[must_use]
pub fn parse_vscode_settings_jsonc(raw: &str) -> WorkspaceVscodeSettings {
    let cleaned = strip_jsonc_comments_and_trailing_commas(raw);
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(&cleaned) else {
        return WorkspaceVscodeSettings::default();
    };
    let enabled = root
        .get("explorer.fileNesting.enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let expand = root
        .get("explorer.fileNesting.expand")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let compact_folders = root
        .get("explorer.compactFolders")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let tab_size = root
        .get("editor.tabSize")
        .and_then(Value::as_u64)
        .and_then(|v| u8::try_from(v).ok())
        .filter(|&v| (1..=16).contains(&v));

    let patterns = parse_nesting_patterns(root.get("explorer.fileNesting.patterns"));
    let files_associations = parse_string_map(root.get("files.associations"));
    let files_exclude = parse_bool_map(root.get("files.exclude"));

    WorkspaceVscodeSettings {
        file_nesting: FileNestingConfig {
            enabled,
            expand,
            patterns,
        },
        compact_folders,
        files_associations,
        files_exclude,
        tab_size,
    }
}

fn parse_nesting_patterns(val: Option<&Value>) -> BTreeMap<String, Vec<String>> {
    let mut patterns = BTreeMap::new();
    let Some(Value::Object(pat_obj)) = val else {
        return patterns;
    };
    for (parent_pat, child_val) in pat_obj.iter().take(MAX_NESTING_PATTERNS) {
        let key = parent_pat.trim();
        let Some(raw_children) = child_val.as_str() else {
            continue;
        };
        if key.is_empty() {
            continue;
        }
        let children: Vec<String> = raw_children
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .take(MAX_CHILD_PATTERNS_PER_RULE)
            .map(ToOwned::to_owned)
            .collect();
        if !children.is_empty() {
            patterns.insert(key.to_owned(), children);
        }
    }
    patterns
}

fn parse_string_map(val: Option<&Value>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(Value::Object(obj)) = val else {
        return out;
    };
    for (k, v) in obj.iter().take(MAX_MAP_ENTRIES) {
        let key = k.trim();
        let Some(val_str) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        if !key.is_empty() {
            out.insert(key.to_owned(), val_str.to_owned());
        }
    }
    out
}

fn parse_bool_map(val: Option<&Value>) -> BTreeMap<String, bool> {
    let mut out = BTreeMap::new();
    let Some(Value::Object(obj)) = val else {
        return out;
    };
    for (k, v) in obj.iter().take(MAX_MAP_ENTRIES) {
        let key = k.trim();
        let Some(flag) = v.as_bool() else {
            continue;
        };
        if !key.is_empty() {
            out.insert(key.to_owned(), flag);
        }
    }
    out
}

fn find_vscode_settings_path(cwd: &Path) -> Option<PathBuf> {
    let mut cur = Some(cwd);
    for _ in 0..=MAX_PARENT_WALK_DEPTH {
        let dir = cur?;
        let candidate = dir.join(".vscode").join("settings.json");
        if candidate.is_file() {
            return Some(candidate);
        }
        if dir.join(".git").exists() {
            break;
        }
        cur = dir.parent();
    }
    None
}

pub(crate) fn normalize_rel_path(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches('/').to_owned()
}

fn pattern_specificity(pattern: &str) -> usize {
    pattern
        .chars()
        .filter(|&c| c != '*' && c != '?')
        .count()
        .saturating_add(usize::from(pattern.contains('/')) * 4)
}

/// Evaluates VS Code `files.exclude` patterns against a normalized relative path.
fn exclude_glob_matches(pattern: &str, norm_path: &str) -> bool {
    let trimmed = pattern
        .trim()
        .replace('\\', "/")
        .trim_start_matches('/')
        .trim_end_matches('/')
        .to_owned();
    if trimmed.is_empty() {
        return false;
    }
    if path_glob_matches(&trimmed, norm_path) {
        return true;
    }
    // In VS Code `files.exclude`, a directory pattern like `**/.trn` or `dist` also excludes
    // all files underneath that directory (`plates/std/.trn/math.trn`, `dist/app.js`).
    let mut acc = String::new();
    for seg in norm_path.split('/').filter(|s| !s.is_empty()) {
        if !acc.is_empty() {
            acc.push('/');
        }
        acc.push_str(seg);
        if path_glob_matches(&trimmed, &acc) {
            return true;
        }
    }
    false
}

/// Linear-time case-insensitive path glob supporting `**`, `*`, and `?`.
pub(crate) fn path_glob_matches(pattern: &str, path: &str) -> bool {
    let pat_norm = pattern.replace('\\', "/");
    let pattern_parts: Vec<&str> = pat_norm
        .trim_start_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let target_parts: Vec<&str> = path
        .trim_start_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pat: Option<usize> = None;
    let mut star_txt = 0usize;

    while ti < target_parts.len() {
        if pi < pattern_parts.len() && pattern_parts[pi] == "**" {
            star_pat = Some(pi);
            star_txt = ti;
            pi += 1;
        } else if pi < pattern_parts.len() && glob_matches_ci(pattern_parts[pi], target_parts[ti]) {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star_pat {
            pi = sp + 1;
            star_txt += 1;
            ti = star_txt;
        } else {
            return false;
        }
    }
    while pi < pattern_parts.len() && pattern_parts[pi] == "**" {
        pi += 1;
    }
    pi == pattern_parts.len()
}

/// Linear-time iterative case-insensitive wildcard (`*`, `?`) matcher (no regex backtracking).
pub(crate) fn glob_matches_ci(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let t: Vec<char> = text.to_ascii_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pat: Option<usize> = None;
    let mut star_txt = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == t[ti] || p[pi] == '?') {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pat = Some(pi);
            star_txt = ti;
            pi += 1;
        } else if let Some(sp) = star_pat {
            pi = sp + 1;
            star_txt += 1;
            ti = star_txt;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}
