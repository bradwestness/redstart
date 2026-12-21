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
    if let Some(file) = abs_file
        && let Some(lang) = detect_language_from_path(&file.to_string_lossy())
    {
        return Some(lang);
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
    ];
    for &(marker, lang) in MARKERS {
        if workspace_root.join(marker).exists() {
            return Some(lang);
        }
    }
    None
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
        _ => None,
    }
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
