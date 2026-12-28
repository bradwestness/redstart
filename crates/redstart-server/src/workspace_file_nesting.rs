//! Parses `.vscode/settings.json` (`explorer.fileNesting.*`) and computes deterministic
//! single-directory file nesting groups (`parent_path -> [child_paths]`) for workspace file trees.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceFilesResponse {
    pub cwd: String,
    pub files: Vec<String>,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub nested_children: BTreeMap<String, Vec<String>>,
}

/// Loads `.vscode/settings.json` on a blocking thread and computes nested file groups for `matched`.
pub async fn compute_workspace_nested_children(
    cwd: &Path,
    matched: &[String],
) -> BTreeMap<String, Vec<String>> {
    let cwd_owned = cwd.to_path_buf();
    let cfg = tokio::task::spawn_blocking(move || load_vscode_file_nesting(&cwd_owned))
        .await
        .unwrap_or_default();
    compute_nested_children(matched, &cfg)
}

const MAX_SETTINGS_BYTES: usize = 256 * 1024;
const MAX_NESTING_PATTERNS: usize = 256;
const MAX_CHILD_PATTERNS_PER_RULE: usize = 64;
const MAX_PARENT_WALK_DEPTH: usize = 8;

/// Parsed VS Code `explorer.fileNesting.*` configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileNestingConfig {
    pub enabled: bool,
    pub patterns: BTreeMap<String, Vec<String>>,
}

/// Loads `explorer.fileNesting.*` from `.vscode/settings.json` inside `cwd` (walking up at most
/// [`MAX_PARENT_WALK_DEPTH`] levels without crossing out of the enclosing git repository root).
#[must_use]
pub fn load_vscode_file_nesting(cwd: &Path) -> FileNestingConfig {
    let Some(settings_path) = find_vscode_settings_path(cwd) else {
        return FileNestingConfig::default();
    };
    let Ok(meta) = std::fs::metadata(&settings_path) else {
        return FileNestingConfig::default();
    };
    if !meta.is_file() || meta.len() > MAX_SETTINGS_BYTES as u64 {
        return FileNestingConfig::default();
    }
    let Ok(raw) = std::fs::read_to_string(&settings_path) else {
        return FileNestingConfig::default();
    };
    parse_vscode_file_nesting_jsonc(&raw)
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
            return None;
        }
        cur = dir.parent();
    }
    None
}

/// Parses a JSONC `.vscode/settings.json` string into a [`FileNestingConfig`].
#[must_use]
pub fn parse_vscode_file_nesting_jsonc(raw: &str) -> FileNestingConfig {
    let cleaned = strip_jsonc_comments_and_trailing_commas(raw);
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&cleaned) else {
        return FileNestingConfig::default();
    };
    let enabled = map
        .get("explorer.fileNesting.enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !enabled {
        return FileNestingConfig::default();
    }
    let mut patterns = BTreeMap::new();
    if let Some(Value::Object(raw_patterns)) = map.get("explorer.fileNesting.patterns") {
        for (parent_pat, child_val) in raw_patterns.iter().take(MAX_NESTING_PATTERNS) {
            let parent_trim = parent_pat.trim();
            if parent_trim.is_empty() {
                continue;
            }
            let Some(child_raw) = child_val.as_str() else {
                continue;
            };
            let children: Vec<String> = child_raw
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .take(MAX_CHILD_PATTERNS_PER_RULE)
                .map(ToOwned::to_owned)
                .collect();
            if !children.is_empty() {
                patterns.insert(parent_trim.to_owned(), children);
            }
        }
    }
    FileNestingConfig { enabled, patterns }
}

/// Computes `parent_rel_path -> sorted child_rel_paths` for sibling files within each directory.
#[must_use]
pub fn compute_nested_children(
    files: &[String],
    config: &FileNestingConfig,
) -> BTreeMap<String, Vec<String>> {
    if !config.enabled || config.patterns.is_empty() || files.is_empty() {
        return BTreeMap::new();
    }

    let mut by_dir: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for raw in files {
        let norm = raw.replace('\\', "/");
        let norm = norm.trim_start_matches('/');
        if norm.is_empty() {
            continue;
        }
        let (dir, leaf) = match norm.rsplit_once('/') {
            Some((d, l)) if !l.is_empty() => (d.to_owned(), l.to_owned()),
            _ => (String::new(), norm.to_owned()),
        };
        by_dir.entry(dir).or_default().push((leaf, norm.to_owned()));
    }

    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (dir, mut siblings) in by_dir {
        if siblings.len() < 2 {
            continue;
        }
        siblings.sort_by(|a, b| {
            a.0.to_ascii_lowercase()
                .cmp(&b.0.to_ascii_lowercase())
                .then_with(|| a.0.cmp(&b.0))
        });
        siblings.dedup_by(|a, b| a.1 == b.1);
        let dir_name = dir.rsplit('/').next().unwrap_or("");
        nest_directory_siblings(&siblings, dir_name, &config.patterns, &mut out);
    }
    out
}

fn nest_directory_siblings(
    siblings: &[(String, String)],
    dir_name: &str,
    patterns: &BTreeMap<String, Vec<String>>,
    out: &mut BTreeMap<String, Vec<String>>,
) {
    // Pass 1: collect candidate children for every parent file that matches any parent pattern.
    let mut candidates: Vec<(usize, Vec<usize>)> = Vec::new();
    let mut is_candidate_child: BTreeSet<usize> = BTreeSet::new();

    for (p_idx, (parent_name, _)) in siblings.iter().enumerate() {
        let mut child_globs = Vec::new();
        for (parent_pat, child_templates) in patterns {
            if let Some(capture) = match_parent_pattern(parent_pat, parent_name) {
                let (basename, extname) = split_basename_extname(parent_name);
                for tmpl in child_templates {
                    child_globs.push(expand_child_template(
                        tmpl, &capture, basename, extname, dir_name,
                    ));
                }
            }
        }
        if child_globs.is_empty() {
            continue;
        }
        let mut matched_children = Vec::new();
        for (c_idx, (child_name, _)) in siblings.iter().enumerate() {
            if c_idx == p_idx {
                continue;
            }
            if child_globs.iter().any(|g| glob_matches_ci(g, child_name)) {
                matched_children.push(c_idx);
            }
        }
        if !matched_children.is_empty() {
            for &c in &matched_children {
                is_candidate_child.insert(c);
            }
            candidates.push((p_idx, matched_children));
        }
    }

    if candidates.is_empty() {
        return;
    }

    // Pass 2: top-level parents (not themselves claimed as children) claim first, preventing
    // cycles and deep chains; remaining parents only claim if unclaimed themselves.
    candidates.sort_by_key(|(p_idx, _)| (is_candidate_child.contains(p_idx), *p_idx));

    let mut claimed_child: HashMap<usize, usize> = HashMap::new();
    let mut active_parents: BTreeSet<usize> = BTreeSet::new();

    for (p_idx, matched_children) in candidates {
        if claimed_child.contains_key(&p_idx) {
            continue;
        }
        let mut adopted = Vec::new();
        for c_idx in matched_children {
            if active_parents.contains(&c_idx) || claimed_child.contains_key(&c_idx) {
                continue;
            }
            claimed_child.insert(c_idx, p_idx);
            adopted.push(siblings[c_idx].1.clone());
        }
        if !adopted.is_empty() {
            active_parents.insert(p_idx);
            out.insert(siblings[p_idx].1.clone(), adopted);
        }
    }
}

fn match_parent_pattern(pattern: &str, filename: &str) -> Option<String> {
    let pat_lower = pattern.to_ascii_lowercase();
    let name_lower = filename.to_ascii_lowercase();
    if let Some((prefix, suffix)) = pat_lower.split_once('*') {
        if suffix.contains('*') {
            return None;
        }
        if name_lower.len() < prefix.len() + suffix.len() {
            return None;
        }
        if name_lower.starts_with(prefix) && name_lower.ends_with(suffix) {
            let cap_start = prefix.len();
            let cap_end = filename.len() - suffix.len();
            if filename.is_char_boundary(cap_start) && filename.is_char_boundary(cap_end) {
                return Some(filename[cap_start..cap_end].to_owned());
            }
        }
        None
    } else if pat_lower == name_lower {
        Some(filename.to_owned())
    } else {
        None
    }
}

fn split_basename_extname(filename: &str) -> (&str, &str) {
    match filename.rsplit_once('.') {
        Some((base, ext)) if !base.is_empty() => (base, ext),
        _ => (filename, ""),
    }
}

fn expand_child_template(
    template: &str,
    capture: &str,
    basename: &str,
    extname: &str,
    dirname: &str,
) -> String {
    template
        .replace("${capture}", capture)
        .replace("${basename}", basename)
        .replace("${extname}", extname)
        .replace("${dirname}", dirname)
}

/// Linear-time iterative case-insensitive wildcard (`*`) matcher (no regex backtracking).
fn glob_matches_ci(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let t: Vec<char> = text.to_ascii_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pat: Option<usize> = None;
    let mut star_txt = 0usize;

    while ti < t.len() {
        if pi < p.len() && p[pi] == t[ti] {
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

fn strip_jsonc_comments_and_trailing_commas(input: &str) -> String {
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
            let mut look = i + 1;
            while look < chars.len() && chars[look].is_whitespace() {
                look += 1;
            }
            if matches!(chars.get(look), Some('}' | ']')) {
                i += 1;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_jsonc_and_nests_sibling_files_like_vscode() {
        let raw = r#"{
            // VS Code file nesting config
            "explorer.fileNesting.enabled": true,
            "explorer.fileNesting.patterns": {
                "*.cs.v.md": "${capture}.g.cs, ${capture}.*.g.cs",
                "Cargo.toml": "Cargo.lock",
                "*.ts": "${capture}.js, ${capture}.d.ts",
            },
        }"#;
        let cfg = parse_vscode_file_nesting_jsonc(raw);
        assert!(cfg.enabled);
        let files = vec![
            "Cargo.toml".to_owned(),
            "Cargo.lock".to_owned(),
            "src/Plan.cs.v.md".to_owned(),
            "src/Plan.g.cs".to_owned(),
            "src/Plan.Meta.g.cs".to_owned(),
            "other/Plan.g.cs".to_owned(),
            "web/app.ts".to_owned(),
            "web/app.js".to_owned(),
            "web/app.d.ts".to_owned(),
        ];
        let nested = compute_nested_children(&files, &cfg);
        assert_eq!(
            nested.get("Cargo.toml"),
            Some(&vec!["Cargo.lock".to_owned()])
        );
        assert_eq!(
            nested.get("src/Plan.cs.v.md"),
            Some(&vec![
                "src/Plan.g.cs".to_owned(),
                "src/Plan.Meta.g.cs".to_owned()
            ])
        );
        assert_eq!(
            nested.get("web/app.ts"),
            Some(&vec!["web/app.d.ts".to_owned(), "web/app.js".to_owned()])
        );
        // Must NOT nest files across different directories.
        assert!(!nested.values().flatten().any(|p| p == "other/Plan.g.cs"));
    }

    #[test]
    fn disabled_file_nesting_returns_empty_and_prevents_cycles() {
        let disabled = parse_vscode_file_nesting_jsonc(
            r#"{"explorer.fileNesting.enabled": false, "explorer.fileNesting.patterns": {"*.ts": "${capture}.js"}}"#,
        );
        assert!(!disabled.enabled);
        assert!(
            compute_nested_children(&["a.ts".to_owned(), "a.js".to_owned()], &disabled).is_empty()
        );

        let cyclic = parse_vscode_file_nesting_jsonc(
            r#"{"explorer.fileNesting.enabled": true, "explorer.fileNesting.patterns": {"*.a": "${capture}.b", "*.b": "${capture}.a"}}"#,
        );
        let nested = compute_nested_children(&["x.a".to_owned(), "x.b".to_owned()], &cyclic);
        assert_eq!(nested.len(), 1);
        assert_eq!(nested.get("x.a"), Some(&vec!["x.b".to_owned()]));
    }
}
