//! Host-side language server discovery, workspace language inference, and server command specs.

use std::path::{Component, Path, PathBuf};

use redstart_protocol::lsp::detect_language_from_path;

const CONTAINMENT_ERR: &str = "file path is unavailable or escapes workspace";

/// Canonicalizes `path` if it exists and is a directory.
#[must_use]
pub(crate) fn canonicalize_dir(path: &Path) -> Option<PathBuf> {
    let canon = std::fs::canonicalize(path).ok()?;
    canon.is_dir().then_some(canon)
}

/// Resolves a canonical LSP language ID override from `.vscode/settings.json` `files.associations`.
#[must_use]
pub(crate) fn resolve_vscode_associated_language(
    root: &Path,
    abs_file: &Path,
) -> Option<&'static str> {
    let rel = abs_file
        .strip_prefix(root)
        .unwrap_or(abs_file)
        .to_string_lossy();
    let settings = crate::workspace_vscode_settings::load_vscode_settings(root);
    settings
        .resolve_file_association(&rel)
        .and_then(normalize_language_id)
}

/// Resolves the effective canonical language for a workspace/file query.
#[must_use]
pub(crate) fn resolve_language(
    root: &Path,
    abs_file: Option<&Path>,
    language_hint: Option<&str>,
) -> Option<&'static str> {
    if let Some(hint) = language_hint.and_then(normalize_language_id) {
        return Some(hint);
    }
    if let Some(file) = abs_file {
        if let Some(lang) = resolve_vscode_associated_language(root, file) {
            return Some(lang);
        }
        if let Some(lang) = detect_language_from_path(&file.to_string_lossy()) {
            return Some(lang);
        }
    }
    infer_workspace_language(root)
}

/// Strictly resolves `raw_path` inside canonical `workspace_root`, rejecting NUL bytes,
/// parent traversal (`..`), and symlinks escaping `workspace_root`.
pub(crate) fn resolve_contained_file(
    workspace_root: &Path,
    raw_path: &str,
) -> Result<PathBuf, String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(CONTAINMENT_ERR.to_owned());
    }
    let p = Path::new(trimmed);
    if p.components().any(|c| matches!(c, Component::ParentDir))
        || trimmed.split(['/', '\\']).any(|seg| seg == "..")
    {
        return Err(CONTAINMENT_ERR.to_owned());
    }
    let candidate = if p.is_absolute() {
        p.to_path_buf()
    } else {
        workspace_root.join(p)
    };
    let canon = std::fs::canonicalize(&candidate).map_err(|_| CONTAINMENT_ERR.to_owned())?;
    if !canon.starts_with(workspace_root) || !canon.is_file() {
        return Err(CONTAINMENT_ERR.to_owned());
    }
    Ok(canon)
}

/// Resolved command specification to spawn one stdio LSP child process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspServerSpec {
    pub language: &'static str,
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
}

/// Normalizes an arbitrary language alias (`"rs"`, `"ts"`, `"py"`, etc.) into a canonical LSP
/// language identifier supported by Redstart's host pool.
#[must_use]
pub fn normalize_language_id(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "rs" | "rust" => Some("rust"),
        "ts" | "tsx" | "typescript" => Some("typescript"),
        "js" | "jsx" | "javascript" => Some("javascript"),
        "py" | "python" => Some("python"),
        "go" | "golang" => Some("go"),
        "kt" | "kts" | "kotlin" => Some("kotlin"),
        "c" => Some("c"),
        "cc" | "cpp" | "cxx" | "c++" => Some("cpp"),
        "trn" | "terrane" => Some("terrane"),
        "trn.v.md" | "terrane-spec" | "verifiedmark" => Some("terrane-spec"),
        _ => None,
    }
}

/// Canonical pool key language (e.g. `c` and `cpp` share `clangd`; `javascript` shares
/// `typescript` server so we don't spawn duplicate language servers for the same workspace).
#[must_use]
pub const fn pool_language_key(language: &'static str) -> &'static str {
    match language.as_bytes() {
        b"javascript" => "typescript",
        b"c" => "cpp",
        b"terrane-spec" => "terrane",
        _ => language,
    }
}

/// Infers the primary programming language of a workspace from standard root project markers.
#[must_use]
pub fn infer_workspace_language(workspace_root: &Path) -> Option<&'static str> {
    const MARKERS: &[(&str, &str)] = &[
        ("Cargo.toml", "rust"),
        ("deno.json", "typescript"),
        ("deno.jsonc", "typescript"),
        ("tsconfig.json", "typescript"),
        ("package.json", "typescript"),
        ("pyproject.toml", "python"),
        ("setup.py", "python"),
        ("requirements.txt", "python"),
        ("go.mod", "go"),
        ("build.gradle.kts", "kotlin"),
        ("settings.gradle.kts", "kotlin"),
        ("compile_commands.json", "cpp"),
        ("CMakeLists.txt", "cpp"),
        ("_plate.trn.v.md", "terrane"),
    ];
    for &(marker, lang) in MARKERS {
        if workspace_root.join(marker).exists() {
            return Some(lang);
        }
    }
    if has_terrane_plates_dir(workspace_root) {
        return Some("terrane");
    }
    None
}

fn has_terrane_plates_dir(workspace_root: &Path) -> bool {
    let plates = workspace_root.join("plates");
    let Ok(entries) = std::fs::read_dir(&plates) else {
        return false;
    };
    entries
        .take(32)
        .filter_map(Result::ok)
        .any(|entry| entry.path().join("_plate.trn.v.md").is_file())
}

/// Discovers an installed stdio language server for `(language, workspace_root)` using optional
/// `REDSTART_LSP_<LANG>` environment overrides first, then standard `PATH` executables.
#[must_use]
pub fn discover_lsp_server(language: &'static str, workspace_root: &Path) -> Option<LspServerSpec> {
    let pool_lang = pool_language_key(language);
    if let Some(override_spec) = env_override_spec(pool_lang) {
        return Some(override_spec);
    }
    match pool_lang {
        "rust" => find_candidate("rust", &[("rust-analyzer", &[])]),
        "typescript" => {
            let prefer_deno = workspace_root.join("deno.json").exists()
                || workspace_root.join("deno.jsonc").exists();
            if prefer_deno {
                find_candidate(
                    "typescript",
                    &[
                        ("deno", &["lsp"]),
                        ("typescript-language-server", &["--stdio"]),
                    ],
                )
            } else {
                find_candidate(
                    "typescript",
                    &[
                        ("typescript-language-server", &["--stdio"]),
                        ("deno", &["lsp"]),
                    ],
                )
            }
        }
        "python" => find_candidate(
            "python",
            &[
                ("basedpyright-langserver", &["--stdio"]),
                ("pyright-langserver", &["--stdio"]),
                ("ruff", &["server"]),
                ("pylsp", &[]),
            ],
        ),
        "go" => find_candidate("go", &[("gopls", &[])]),
        "kotlin" => find_candidate("kotlin", &[("kotlin-language-server", &[])]),
        "cpp" => find_candidate("cpp", &[("clangd", &[])]),
        "terrane" => find_terrane_lsp(workspace_root),
        _ => None,
    }
}

fn find_terrane_lsp(workspace_root: &Path) -> Option<LspServerSpec> {
    if let Some(spec) = find_candidate("terrane", &[("terrane", &["lsp"])]) {
        return Some(spec);
    }
    let bin_name = if cfg!(windows) {
        "terrane.exe"
    } else {
        "terrane"
    };
    let mut fallbacks = vec![
        workspace_root
            .join(".terrane")
            .join("bootstrap")
            .join("bin")
            .join(bin_name),
    ];
    if let Some(home) = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
    {
        fallbacks.push(
            home.join(".terrane")
                .join("current")
                .join("bin")
                .join(bin_name),
        );
        fallbacks.push(home.join(".terrane").join("bin").join(bin_name));
    }
    for candidate in fallbacks {
        if is_executable(&candidate) {
            return Some(LspServerSpec {
                language: "terrane",
                name: "terrane lsp".to_owned(),
                command: candidate.to_string_lossy().into_owned(),
                args: vec!["lsp".to_owned()],
            });
        }
    }
    None
}

fn env_override_spec(pool_lang: &'static str) -> Option<LspServerSpec> {
    let env_key = format!("REDSTART_LSP_{}", pool_lang.to_ascii_uppercase());
    let raw = std::env::var(&env_key).ok()?;
    let parts = split_cmd_line(raw.trim())?;
    let (cmd, args) = parts.split_first()?;
    if cmd.trim().is_empty() {
        return None;
    }
    let name = Path::new(cmd)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(cmd)
        .to_owned();
    Some(LspServerSpec {
        language: pool_lang,
        name,
        command: cmd.clone(),
        args: args.to_vec(),
    })
}

fn split_cmd_line(input: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in input.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            None if ch == '\'' || ch == '"' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            Some(_) | None => current.push(ch),
        }
    }
    if quote.is_some() {
        return None;
    }
    if !current.is_empty() {
        out.push(current);
    }
    (!out.is_empty()).then_some(out)
}

fn find_candidate(language: &'static str, candidates: &[(&str, &[&str])]) -> Option<LspServerSpec> {
    for &(bin, args) in candidates {
        if let Some(resolved) = find_on_path(bin) {
            let name = if args.is_empty() {
                bin.to_owned()
            } else {
                format!("{bin} {}", args[0])
            };
            return Some(LspServerSpec {
                language,
                name,
                command: resolved.to_string_lossy().into_owned(),
                args: args.iter().map(|s| (*s).to_owned()).collect(),
            });
        }
    }
    None
}

fn find_on_path(binary: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        if is_executable(&candidate) {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            for ext in ["exe", "cmd", "bat"] {
                let with_ext = dir.join(format!("{binary}.{ext}"));
                if with_ext.is_file() {
                    return Some(with_ext);
                }
            }
        }
    }
    None
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_and_pools_terrane_languages_and_workspaces() {
        assert_eq!(
            detect_language_from_path("plates/std/.trn/math.trn"),
            Some("terrane")
        );
        assert_eq!(
            detect_language_from_path("plates/std/math.trn.v.md"),
            Some("terrane-spec")
        );
        assert_eq!(normalize_language_id("trn"), Some("terrane"));
        assert_eq!(normalize_language_id("terrane"), Some("terrane"));
        assert_eq!(normalize_language_id("terrane-spec"), Some("terrane-spec"));
        assert_eq!(normalize_language_id("verifiedmark"), Some("terrane-spec"));
        assert_eq!(pool_language_key("terrane-spec"), "terrane");
        assert_eq!(pool_language_key("terrane"), "terrane");

        let make_temp_dir = |label: &str| -> std::path::PathBuf {
            let unique = format!(
                "redstart-lsp-test-{label}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos())
            );
            let dir = std::env::temp_dir().join(unique);
            std::fs::create_dir_all(&dir).expect("mkdir");
            dir
        };

        let single_plate = make_temp_dir("single");
        std::fs::write(single_plate.join("_plate.trn.v.md"), "# app\n").expect("write");
        assert_eq!(infer_workspace_language(&single_plate), Some("terrane"));
        let _ = std::fs::remove_dir_all(&single_plate);

        let multi_plate = make_temp_dir("multi");
        let std_dir = multi_plate.join("plates").join("std");
        std::fs::create_dir_all(&std_dir).expect("mkdir");
        std::fs::write(std_dir.join("_plate.trn.v.md"), "# std\n").expect("write");
        assert_eq!(infer_workspace_language(&multi_plate), Some("terrane"));
        let _ = std::fs::remove_dir_all(&multi_plate);
    }

    #[test]
    fn discovers_workspace_bootstrap_terrane_lsp_binary() {
        let unique = format!(
            "redstart-lsp-test-bin-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        );
        let dir = std::env::temp_dir().join(unique);
        let bin_dir = dir.join(".terrane").join("bootstrap").join("bin");
        std::fs::create_dir_all(&bin_dir).expect("mkdir");
        let bin_name = if cfg!(windows) {
            "terrane.exe"
        } else {
            "terrane"
        };
        let bin_path = bin_dir.join(bin_name);
        std::fs::write(&bin_path, "#!/bin/sh\nexit 0\n").expect("write");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&bin_path).expect("meta").permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&bin_path, perms).expect("chmod");
        }
        let spec = find_terrane_lsp(&dir).expect("terrane lsp discovered");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(spec.language, "terrane");
        assert_eq!(spec.name, "terrane lsp");
        assert_eq!(spec.args, vec!["lsp".to_owned()]);
    }
}
