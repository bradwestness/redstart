use std::env;
use std::path::{Path, PathBuf};

use crate::registry::AgentSpec;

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
];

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
        for rel in [".local/bin", ".cargo/bin", ".npm-global/bin"] {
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
}
