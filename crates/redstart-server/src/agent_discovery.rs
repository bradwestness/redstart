use std::env;
use std::path::{Path, PathBuf};

use tracing::warn;

use crate::config::{ServerConfig, normalized_command_stem};
use crate::registry::AgentSpec;

/// Static metadata for a known ACP-capable CLI binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownAgentMeta {
    pub id: &'static str,
    pub label: &'static str,
    pub args: &'static [&'static str],
}

struct KnownAgent {
    id: &'static str,
    label: &'static str,
    binaries: &'static [&'static str],
    args: &'static [&'static str],
}

const KNOWN_AGENTS: &[KnownAgent] = &[
    KnownAgent {
        id: "agy",
        label: "Antigravity",
        binaries: &["agy"],
        args: &["acp"],
    },
    KnownAgent {
        id: "qwen",
        label: "Qwen Code",
        binaries: &["qwen"],
        args: &["--acp"],
    },
    KnownAgent {
        id: "claude",
        label: "Claude Code",
        binaries: &["claude-agent-acp", "claude-code-acp"],
        args: &[],
    },
    KnownAgent {
        id: "codex",
        label: "Codex",
        binaries: &["codex-acp"],
        args: &[],
    },
    KnownAgent {
        id: "gemini",
        label: "Gemini CLI",
        binaries: &["gemini"],
        args: &["--acp"],
    },
    KnownAgent {
        id: "opencode",
        label: "OpenCode",
        binaries: &["opencode"],
        args: &["acp"],
    },
    KnownAgent {
        id: "goose",
        label: "Goose",
        binaries: &["goose"],
        args: &["acp"],
    },
    KnownAgent {
        id: "omp",
        label: "Oh My Pi",
        binaries: &["omp"],
        args: &["acp"],
    },
];

/// Looks up canonical agent ID, display label, and default ACP launch arguments for a normalized
/// command stem (e.g. `"agy"`, `"qwen"`, `"claude-agent-acp"`, `"omp"`).
#[must_use]
pub fn known_agent_for_stem(stem: &str) -> Option<KnownAgentMeta> {
    KNOWN_AGENTS
        .iter()
        .find(|known| {
            known
                .binaries
                .iter()
                .any(|bin| bin.eq_ignore_ascii_case(stem))
        })
        .map(|known| KnownAgentMeta {
            id: known.id,
            label: known.label,
            args: known.args,
        })
}

/// Resolves an explicit `--command` / `REDSTART_CMD` primary agent specification using canonical
/// known-agent metadata (ID, display label, and default ACP flags).
#[must_use]
pub fn resolve_primary_agent_spec(
    config: &ServerConfig,
    effective_args: &[String],
    cwd: Option<PathBuf>,
) -> Option<AgentSpec> {
    let cmd = config
        .command
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let stem = normalized_command_stem(cmd);
    let (primary_id, primary_label) = known_agent_for_stem(&stem).map_or_else(
        || (stem.clone(), stem),
        |known| (known.id.to_owned(), known.label.to_owned()),
    );
    Some(AgentSpec {
        id: primary_id,
        label: primary_label,
        command: cmd.to_owned(),
        args: effective_args.to_vec(),
        cwd,
    })
}

/// Collects deduplicated agent specs from `--command`, `--agent`, and optional local discovery.
#[must_use]
pub fn collect_configured_agent_specs(
    config: &ServerConfig,
    effective_args: &[String],
    cwd: Option<&PathBuf>,
    auto_discover: bool,
) -> Vec<AgentSpec> {
    let mut specs = Vec::new();
    if let Some(primary) = resolve_primary_agent_spec(config, effective_args, cwd.cloned()) {
        specs.push(primary);
    }
    for raw in &config.agents {
        if let Some(spec) = AgentSpec::parse_cli(raw, cwd.cloned()) {
            if !specs.iter().any(|existing| existing.id == spec.id) {
                specs.push(spec);
            }
        } else {
            warn!(spec = %raw, "Ignoring invalid --agent specification (expected id=cmd args...)");
        }
    }
    if auto_discover {
        for discovered in discover_local_agents(cwd) {
            if !specs.iter().any(|existing| existing.id == discovered.id) {
                specs.push(discovered);
            }
        }
    }
    specs
}

/// Scans `$PATH` and standard user binary directories for installed ACP-capable CLIs.
#[must_use]
pub fn discover_local_agents(cwd: Option<&PathBuf>) -> Vec<AgentSpec> {
    let search_dirs = build_search_dirs();
    let mut found = Vec::new();
    for known in KNOWN_AGENTS {
        if let Some(bin_path) = known
            .binaries
            .iter()
            .find_map(|bin| find_executable(bin, &search_dirs))
        {
            found.push(AgentSpec {
                id: known.id.to_owned(),
                label: known.label.to_owned(),
                command: bin_path.display().to_string(),
                args: known.args.iter().map(|s| (*s).to_owned()).collect(),
                cwd: cwd.cloned(),
            });
        }
    }
    found
}

fn build_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(path_os) = env::var_os("PATH") {
        dirs.extend(env::split_paths(&path_os));
    }

    if let Some(home) = crate::env_file::user_home_dir() {
        for rel in [".local/bin", ".cargo/bin", ".npm-global/bin", ".bun/bin"] {
            let p = home.join(rel);
            if !dirs.contains(&p) {
                dirs.push(p);
            }
        }
    }

    #[cfg(windows)]
    {
        if let Some(appdata) = env::var_os("APPDATA").map(PathBuf::from) {
            let npm_bin = appdata.join("npm");
            if !dirs.contains(&npm_bin) {
                dirs.push(npm_bin);
            }
        }
        if let Some(local_appdata) = env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            let programs = local_appdata.join("Programs");
            if !dirs.contains(&programs) {
                dirs.push(programs);
            }
        }
    }

    #[cfg(not(windows))]
    {
        for extra in [
            "/home/linuxbrew/.linuxbrew/bin",
            "/opt/homebrew/bin",
            "/usr/local/bin",
        ] {
            let p = PathBuf::from(extra);
            if !dirs.contains(&p) {
                dirs.push(p);
            }
        }
    }
    dirs
}

fn candidate_filenames(binary: &str, windows: bool) -> Vec<String> {
    if !windows {
        return vec![binary.to_owned()];
    }
    let has_win_ext = Path::new(binary).extension().is_some_and(|ext| {
        ext.eq_ignore_ascii_case("exe")
            || ext.eq_ignore_ascii_case("cmd")
            || ext.eq_ignore_ascii_case("bat")
    });
    if has_win_ext {
        vec![binary.to_owned()]
    } else {
        vec![
            format!("{binary}.exe"),
            format!("{binary}.cmd"),
            format!("{binary}.bat"),
            binary.to_owned(),
        ]
    }
}

fn find_executable(binary: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let candidate = Path::new(binary);
    if candidate.is_absolute() && is_executable_file(candidate) {
        return Some(candidate.to_path_buf());
    }
    let names = candidate_filenames(binary, cfg!(windows));
    for dir in dirs {
        for name in &names {
            let full = dir.join(name);
            if is_executable_file(&full) {
                return Some(full);
            }
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_windows_executable_candidates() {
        assert_eq!(candidate_filenames("qwen", false), vec!["qwen"]);
        assert_eq!(
            candidate_filenames("qwen", true),
            vec!["qwen.exe", "qwen.cmd", "qwen.bat", "qwen"]
        );
        assert_eq!(candidate_filenames("qwen.cmd", true), vec!["qwen.cmd"]);
    }

    #[test]
    fn registers_omp_known_agent_and_bun_search_dir() {
        let omp = KNOWN_AGENTS
            .iter()
            .find(|a| a.id == "omp")
            .expect("omp known agent registered");
        assert_eq!(omp.label, "Oh My Pi");
        assert_eq!(omp.binaries, &["omp"]);
        assert_eq!(omp.args, &["acp"]);

        if let Some(home) = crate::env_file::user_home_dir() {
            let dirs = build_search_dirs();
            assert!(dirs.contains(&home.join(".bun/bin")));
        }
    }

    #[test]
    fn resolves_known_agent_metadata_and_default_args_by_stem() {
        assert_eq!(
            known_agent_for_stem("agy"),
            Some(KnownAgentMeta {
                id: "agy",
                label: "Antigravity",
                args: &["acp"],
            })
        );
        assert_eq!(
            known_agent_for_stem("qwen"),
            Some(KnownAgentMeta {
                id: "qwen",
                label: "Qwen Code",
                args: &["--acp"],
            })
        );
        assert_eq!(
            known_agent_for_stem("gemini"),
            Some(KnownAgentMeta {
                id: "gemini",
                label: "Gemini CLI",
                args: &["--acp"],
            })
        );
        assert_eq!(
            known_agent_for_stem("opencode"),
            Some(KnownAgentMeta {
                id: "opencode",
                label: "OpenCode",
                args: &["acp"],
            })
        );
        assert_eq!(
            known_agent_for_stem("goose"),
            Some(KnownAgentMeta {
                id: "goose",
                label: "Goose",
                args: &["acp"],
            })
        );
        assert_eq!(
            known_agent_for_stem("omp"),
            Some(KnownAgentMeta {
                id: "omp",
                label: "Oh My Pi",
                args: &["acp"],
            })
        );
        assert_eq!(
            known_agent_for_stem("claude-agent-acp").map(|m| (m.id, m.args)),
            Some(("claude", &[][..]))
        );
        assert_eq!(
            known_agent_for_stem("claude-code-acp").map(|m| (m.id, m.args)),
            Some(("claude", &[][..]))
        );
        assert_eq!(
            known_agent_for_stem("codex-acp").map(|m| (m.id, m.args)),
            Some(("codex", &[][..]))
        );
        assert!(known_agent_for_stem("unknown-cli").is_none());
    }
}
