//! Computes deterministic single-directory VS Code file nesting groups (`parent -> [children]`)
//! and applies `.vscode/settings.json` options (`files.exclude`, `explorer.compactFolders`,
//! `explorer.fileNesting.*`) to `/workspace/files` responses.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use serde::Serialize;

pub use crate::workspace_vscode_settings::FileNestingConfig;
use crate::workspace_vscode_settings::{
    WorkspaceVscodeSettings, glob_matches_ci, load_vscode_settings, normalize_rel_path,
};

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_true(v: &bool) -> bool {
    *v
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_zero(v: &usize) -> bool {
    *v == 0
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceFilesResponse {
    pub cwd: String,
    pub files: Vec<String>,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub nested_children: BTreeMap<String, Vec<String>>,
    #[serde(skip_serializing_if = "is_true")]
    pub compact_folders: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub nested_expand_default: bool,
    #[serde(skip_serializing_if = "is_zero")]
    pub excluded_count: usize,
}

/// Resolved per-file display and syntax hints from `.vscode/settings.json`, `.editorconfig`,
/// and `.gitattributes`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileDisplayHints {
    pub language_hint: Option<String>,
    pub tab_size: Option<u8>,
    pub suppress_diff: bool,
}

/// Resolves language override (`files.associations` > `linguist-language`), tab width
/// (`.editorconfig` > `editor.tabSize`), and `.gitattributes` `binary`/`-diff` suppression.
pub async fn resolve_file_display_hints(cwd: &Path, rel_path: &str) -> FileDisplayHints {
    let cwd_owned = cwd.to_path_buf();
    let rel_owned = rel_path.to_owned();
    let vscode_fut = tokio::task::spawn_blocking(move || {
        let settings = load_vscode_settings(&cwd_owned);
        let assoc = settings
            .resolve_file_association(&rel_owned)
            .map(ToOwned::to_owned);
        let ec_tab =
            crate::workspace_vscode_settings::resolve_editorconfig_tab_size(&cwd_owned, &rel_owned);
        (assoc, ec_tab.or(settings.tab_size))
    });
    let (vscode_res, git_attrs) = tokio::join!(
        vscode_fut,
        crate::git_status::fetch_git_single_file_attrs(cwd, rel_path),
    );
    let (assoc, tab_size) = vscode_res.unwrap_or((None, None));
    FileDisplayHints {
        language_hint: assoc.or(git_attrs.linguist_language),
        tab_size,
        suppress_diff: git_attrs.binary_or_no_diff,
    }
}

/// Loads `explorer.fileNesting.*` from `.vscode/settings.json` inside `cwd`.
#[must_use]
pub fn load_vscode_file_nesting(cwd: &Path) -> FileNestingConfig {
    load_vscode_settings(cwd).file_nesting
}

/// Filters `all_files` against `query`, `files.exclude`, and `cap`, then computes file nesting
/// groups and explorer metadata from `.vscode/settings.json`.
pub async fn build_workspace_files_response(
    cwd: &Path,
    all_files: Vec<String>,
    query: Option<&str>,
    cap: usize,
    include_excluded: bool,
) -> WorkspaceFilesResponse {
    let cwd_owned = cwd.to_path_buf();
    let settings = tokio::task::spawn_blocking(move || load_vscode_settings(&cwd_owned))
        .await
        .unwrap_or_default();
    assemble_workspace_files_response(cwd, all_files, query, cap, include_excluded, &settings)
}

pub(crate) fn assemble_workspace_files_response(
    cwd: &Path,
    all_files: Vec<String>,
    query: Option<&str>,
    cap: usize,
    include_excluded: bool,
    settings: &WorkspaceVscodeSettings,
) -> WorkspaceFilesResponse {
    let q = query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    let mut matched = Vec::new();
    let mut truncated = false;
    let mut excluded_count = 0usize;

    for path in all_files {
        let excluded = settings.is_path_excluded(&path);
        if excluded {
            excluded_count = excluded_count.saturating_add(1);
            if !include_excluded {
                continue;
            }
        }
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

    let nested_children = compute_nested_children(&matched, &settings.file_nesting);
    WorkspaceFilesResponse {
        cwd: cwd.display().to_string(),
        files: matched,
        truncated,
        nested_children,
        compact_folders: settings.compact_folders,
        nested_expand_default: settings.file_nesting.enabled && settings.file_nesting.expand,
        excluded_count,
    }
}

/// Computes single-directory sibling file nesting (`parent_path -> sorted child_paths`) matching
/// VS Code's `explorer.fileNesting.patterns` semantics (`${capture}`, `${basename}`, `${extname}`,
/// `${dirname}`, and `*` wildcards).
#[must_use]
pub fn compute_nested_children(
    files: &[String],
    config: &FileNestingConfig,
) -> BTreeMap<String, Vec<String>> {
    if !config.enabled || config.patterns.is_empty() || files.len() < 2 {
        return BTreeMap::new();
    }

    let mut by_dir: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for raw in files {
        let norm = normalize_rel_path(raw);
        if norm.is_empty() {
            continue;
        }
        let (dir, name) = split_dir_and_name(&norm);
        by_dir
            .entry(dir.to_owned())
            .or_default()
            .push((name.to_owned(), norm));
    }

    let mut result: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (dir, mut entries) in by_dir {
        if entries.len() < 2 {
            continue;
        }
        entries.sort_by(|a, b| {
            a.0.to_ascii_lowercase()
                .cmp(&b.0.to_ascii_lowercase())
                .then_with(|| a.0.cmp(&b.0))
        });
        entries.dedup_by(|a, b| a.1 == b.1);
        let dir_name = dir.rsplit('/').next().unwrap_or("");
        nest_directory(&entries, dir_name, &config.patterns, &mut result);
    }
    result
}

fn nest_directory(
    entries: &[(String, String)],
    dir_name: &str,
    patterns: &BTreeMap<String, Vec<String>>,
    out: &mut BTreeMap<String, Vec<String>>,
) {
    let mut candidates: Vec<(usize, String, Vec<String>)> = Vec::new();
    let mut name_to_paths: HashMap<String, Vec<String>> = HashMap::new();
    for (name, full_path) in entries {
        name_to_paths
            .entry(name.to_ascii_lowercase())
            .or_default()
            .push(full_path.clone());
    }

    for (name, full_path) in entries {
        let mut best_spec = 0usize;
        let mut matched_children: BTreeSet<String> = BTreeSet::new();
        for (parent_pat, child_pats) in patterns {
            let Some((capture, spec)) = match_parent_pattern(parent_pat, name) else {
                continue;
            };
            let (basename, extname) = split_basename_extname(name);
            for child_pat in child_pats {
                let expanded =
                    expand_child_pattern(child_pat, &capture, basename, extname, dir_name);
                if expanded.is_empty() {
                    continue;
                }
                if !expanded.contains('*') {
                    if let Some(paths) = name_to_paths.get(&expanded.to_ascii_lowercase()) {
                        for p in paths {
                            if p != full_path {
                                matched_children.insert(p.clone());
                            }
                        }
                    }
                    continue;
                }
                for (sib_name, sib_path) in entries {
                    if sib_path != full_path && glob_matches_ci(&expanded, sib_name) {
                        matched_children.insert(sib_path.clone());
                    }
                }
            }
            if spec > best_spec {
                best_spec = spec;
            }
        }
        if !matched_children.is_empty() {
            candidates.push((
                best_spec,
                full_path.clone(),
                matched_children.into_iter().collect(),
            ));
        }
    }

    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let mut claimed: BTreeSet<String> = BTreeSet::new();
    let mut parents: BTreeSet<String> = BTreeSet::new();
    for (_spec, parent_path, raw_children) in candidates {
        if claimed.contains(&parent_path) {
            continue;
        }
        let mut children = Vec::new();
        for child in raw_children {
            if child == parent_path || claimed.contains(&child) || parents.contains(&child) {
                continue;
            }
            claimed.insert(child.clone());
            children.push(child);
        }
        if !children.is_empty() {
            children.sort_by_key(|a| a.to_ascii_lowercase());
            parents.insert(parent_path.clone());
            out.insert(parent_path, children);
        }
    }
}

fn split_dir_and_name(norm: &str) -> (&str, &str) {
    match norm.rsplit_once('/') {
        Some((dir, name)) => (dir, name),
        None => ("", norm),
    }
}

fn split_basename_extname(filename: &str) -> (&str, &str) {
    match filename.rsplit_once('.') {
        Some((base, ext)) if !base.is_empty() => (base, ext),
        _ => (filename, ""),
    }
}

fn match_parent_pattern(pattern: &str, filename: &str) -> Option<(String, usize)> {
    let pat_lower = pattern.to_ascii_lowercase();
    let name_lower = filename.to_ascii_lowercase();
    if let Some(star) = pat_lower.find('*') {
        let prefix = &pat_lower[..star];
        let suffix = &pat_lower[star + 1..];
        if suffix.contains('*') {
            return glob_matches_ci(&pat_lower, &name_lower)
                .then(|| (String::new(), prefix.len() + suffix.len()));
        }
        if name_lower.len() < prefix.len() + suffix.len() {
            return None;
        }
        if name_lower.starts_with(prefix) && name_lower.ends_with(suffix) {
            let cap_end = filename.len().saturating_sub(suffix.len());
            let capture = filename
                .get(prefix.len()..cap_end)
                .unwrap_or_default()
                .to_owned();
            return Some((capture, prefix.len() + suffix.len() + 1));
        }
        None
    } else if pat_lower == name_lower {
        Some((String::new(), pattern.len() + 1000))
    } else {
        None
    }
}

fn expand_child_pattern(
    child_pat: &str,
    capture: &str,
    basename: &str,
    extname: &str,
    dirname: &str,
) -> String {
    child_pat
        .replace("${capture}", capture)
        .replace("${basename}", basename)
        .replace("${extname}", extname)
        .replace("${dirname}", dirname)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace_vscode_settings::{
        parse_vscode_settings_jsonc, resolve_effective_tab_size,
    };

    #[test]
    fn parses_jsonc_and_nests_sibling_files_like_vscode() {
        let raw = r#"{
            // Floorplan + Cargo nesting
            "explorer.fileNesting.enabled": true,
            "explorer.fileNesting.expand": true,
            "explorer.compactFolders": false,
            "editor.tabSize": 2,
            "files.associations": {
                "*.cs.v.md": "markdown",
                "Containerfile*": "dockerfile"
            },
            "files.exclude": {
                "**/.trn": true,
                "**/keep.trn": false
            },
            "explorer.fileNesting.patterns": {
                "*.cs.v.md": "${capture}.g.cs, ${capture}.*.g.cs",
                "Cargo.toml": "Cargo.lock",
            },
        }"#;
        let settings = parse_vscode_settings_jsonc(raw);
        assert!(settings.file_nesting.enabled);
        assert!(settings.file_nesting.expand);
        assert!(!settings.compact_folders);
        assert_eq!(settings.tab_size, Some(2));
        assert_eq!(
            settings.resolve_file_association("src/App.cs.v.md"),
            Some("markdown")
        );
        assert_eq!(
            settings.resolve_file_association("deploy/Containerfile.prod"),
            Some("dockerfile")
        );
        assert!(settings.is_path_excluded("plates/std/.trn/math.trn"));
        assert!(!settings.is_path_excluded("plates/std/math.trn.v.md"));

        let files = vec![
            "Cargo.toml".to_owned(),
            "Cargo.lock".to_owned(),
            "src/App.cs.v.md".to_owned(),
            "src/App.g.cs".to_owned(),
            "src/App.Extra.g.cs".to_owned(),
            "plates/std/.trn/math.trn".to_owned(),
        ];
        let resp = assemble_workspace_files_response(
            Path::new("/repo"),
            files,
            None,
            1000,
            false,
            &settings,
        );
        assert_eq!(resp.excluded_count, 1);
        assert!(!resp.files.iter().any(|f| f.contains("/.trn/")));
        assert!(!resp.compact_folders);
        assert!(resp.nested_expand_default);
        assert_eq!(
            resp.nested_children.get("Cargo.toml"),
            Some(&vec!["Cargo.lock".to_owned()])
        );
        assert_eq!(
            resp.nested_children.get("src/App.cs.v.md"),
            Some(&vec![
                "src/App.Extra.g.cs".to_owned(),
                "src/App.g.cs".to_owned(),
            ])
        );
    }

    #[test]
    fn disabled_file_nesting_returns_empty_and_resolves_editorconfig_tab_size() {
        let disabled = parse_vscode_settings_jsonc(
            r#"{"explorer.fileNesting.enabled": false, "explorer.fileNesting.patterns": {"*.ts": "${capture}.js"}}"#,
        );
        assert!(
            compute_nested_children(
                &["a.ts".to_owned(), "a.js".to_owned()],
                &disabled.file_nesting
            )
            .is_empty()
        );

        let unique = format!(
            "redstart-ec-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        );
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(dir.join(".vscode")).expect("mkdir");
        std::fs::write(
            dir.join(".vscode/settings.json"),
            r#"{"editor.tabSize": 4}"#,
        )
        .expect("write settings");
        std::fs::write(
            dir.join(".editorconfig"),
            "root = true\n[*.{go,mk}]\ntab_width = 8\n[*.yml]\nindent_size = 2\n",
        )
        .expect("write editorconfig");
        assert_eq!(resolve_effective_tab_size(&dir, "cmd/main.go"), Some(8));
        assert_eq!(resolve_effective_tab_size(&dir, "ci.yml"), Some(2));
        assert_eq!(resolve_effective_tab_size(&dir, "src/lib.rs"), Some(4));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
