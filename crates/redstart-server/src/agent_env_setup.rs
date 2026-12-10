//! Automatic provider environment variable capture for `redstart-server setup` and static
//! detection of shell wrapper functions/aliases in user shell rc files.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::agent_env::{
    MAX_AGENT_ENV_ENTRIES, MAX_AGENT_ENV_FILE_BYTES, global_agent_env_path,
    is_blocked_child_env_key, is_valid_env_key, try_load_safe_agent_env_file,
};
use crate::env_file::{user_home_dir, validate_env_value, write_private_file};

const MAX_SHELL_RC_BYTES: u64 = 256 * 1024;

/// Exact provider / proxy / runtime env keys captured automatically during `redstart-server setup`.
const CAPTURED_ENV_KEYS: &[&str] = &[
    // Google Cloud / Vertex AI / Gemini
    "GOOGLE_CLOUD_PROJECT",
    "GOOGLE_CLOUD_PROJECT_ID",
    "GOOGLE_CLOUD_LOCATION",
    "GOOGLE_VERTEX_LOCATION",
    "GOOGLE_GEMINI_BASE_URL",
    "GOOGLE_VERTEX_BASE_URL",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_API_KEY",
    "GEMINI_API_KEY",
    "GCP_PROJECT",
    "GCLOUD_PROJECT",
    "CLOUDSDK_CONFIG",
    "CLOUD_ML_REGION",
    "ANTHROPIC_VERTEX_PROJECT_ID",
    "AWS_PROFILE",
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
    "AWS_CONFIG_FILE",
    "AWS_SHARED_CREDENTIALS_FILE",
    "AWS_BEARER_TOKEN_BEDROCK",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    // OpenAI / Anthropic / OpenRouter / Local
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "OPENAI_ORG_ID",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_BASE_URL",
    "OPENROUTER_API_KEY",
    "OLLAMA_HOST",
    // Corporate proxies & custom CA bundles
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
    "REQUESTS_CA_BUNDLE",
];

/// Env key prefixes captured automatically during `redstart-server setup`.
const CAPTURED_ENV_PREFIXES: &[&str] = &[
    "GOOGLE_GENAI_",
    "GEMINI_",
    "VERTEX_",
    "AZURE_OPENAI_",
    "ANTHROPIC_FOUNDRY_",
    "OMP_",
    "PI_",
    "QWEN_",
    "OPENCODE_",
    "GOOSE_",
];

/// A shell wrapper function or alias detected in a user shell rc file for a discovered ACP agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellWrapperHint {
    pub agent_id: String,
    pub file_path: PathBuf,
    pub line_number: usize,
    pub kind: &'static str,
}

fn is_captured_provider_key(key: &str) -> bool {
    if !is_valid_env_key(key) || is_blocked_child_env_key(key) {
        return false;
    }
    if CAPTURED_ENV_KEYS.contains(&key) {
        return true;
    }
    CAPTURED_ENV_PREFIXES
        .iter()
        .any(|prefix| key.starts_with(prefix))
}

/// Extracts well-known cloud/LLM/proxy/runtime environment variables from an iterator of `(k, v)`.
#[must_use]
pub fn capture_provider_env_from_iter<I, K, V>(vars: I) -> BTreeMap<String, String>
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<String>,
    V: Into<String>,
{
    let mut captured = BTreeMap::new();
    for (k, v) in vars {
        let key = k.into();
        let val = v.into();
        if val.trim().is_empty() || !is_captured_provider_key(&key) {
            continue;
        }
        if validate_env_value(&key, &val).is_err() {
            continue;
        }
        captured.insert(key, val);
    }
    captured
}

fn format_env_line(key: &str, value: &str) -> String {
    let needs_quotes = value.is_empty()
        || value
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | '#' | '$' | '`'));
    if !needs_quotes {
        return format!("{key}={value}");
    }
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    format!("{key}={quoted}")
}

/// Captures exported cloud/LLM provider variables from `vars` into `<config_dir>/agent.env`
/// without overwriting any keys the user already configured there. Returns the list of newly
/// written keys (empty if nothing new was added).
pub fn sync_agent_env_file_from_iter<I, K, V>(config_dir: &Path, vars: I) -> Result<Vec<String>>
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<String>,
    V: Into<String>,
{
    let captured = capture_provider_env_from_iter(vars);
    if captured.is_empty() {
        return Ok(Vec::new());
    }
    let path = global_agent_env_path(config_dir);
    let existing = try_load_safe_agent_env_file(&path)?.unwrap_or_default();

    let mut merged = existing;
    let mut added_keys = Vec::new();
    for (k, v) in captured {
        if merged.len() >= MAX_AGENT_ENV_ENTRIES {
            break;
        }
        if !merged.contains_key(&k) {
            merged.insert(k.clone(), v);
            added_keys.push(k);
        }
    }
    if added_keys.is_empty() {
        return Ok(Vec::new());
    }

    let mut content = String::from(
        "# Redstart ACP agent environment overrides (owner-only, 0600).\n\
         # Loaded on every ACP agent spawn so background services (launchd/systemd/Task Scheduler)\n\
         # inherit cloud/LLM provider settings (Vertex, Bedrock, proxies, etc.) without editing service files.\n\
         # Optional per-agent overrides can be placed in agent.<id>.env (e.g. agent.omp.env).\n",
    );
    for (k, v) in &merged {
        let _ = writeln!(content, "{}", format_env_line(k, v));
    }
    if content.len() as u64 > MAX_AGENT_ENV_FILE_BYTES {
        bail!(
            "refusing to write oversized {} ({} bytes exceeds {MAX_AGENT_ENV_FILE_BYTES} byte limit)",
            path.display(),
            content.len()
        );
    }
    write_private_file(&path, content.as_bytes())
        .with_context(|| format!("failed writing {}", path.display()))?;
    Ok(added_keys)
}

/// Captures exported provider env vars from the current process into `<config_dir>/agent.env`.
pub fn sync_agent_env_file(config_dir: &Path) -> Result<Vec<String>> {
    sync_agent_env_file_from_iter(config_dir, std::env::vars())
}

fn match_shell_wrapper_line<'a>(
    line: &str,
    targets: &'a BTreeSet<String>,
) -> Option<(&'a str, &'static str)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("alias ") {
        let name = rest.trim_start().split(['=', ' ', '\t']).next()?;
        if let Some(found) = targets.get(name) {
            return Some((found.as_str(), "alias"));
        }
    }
    if let Some(rest) = trimmed.strip_prefix("function ") {
        let name = rest
            .trim_start()
            .split(|c: char| c.is_whitespace() || matches!(c, '(' | '{'))
            .next()?;
        if let Some(found) = targets.get(name) {
            return Some((found.as_str(), "function"));
        }
    }
    if let Some((lhs, rhs)) = trimmed.split_once("()") {
        let name = lhs.trim();
        let after = rhs.trim_start();
        if (after.is_empty() || after.starts_with('{'))
            && let Some(found) = targets.get(name)
        {
            return Some((found.as_str(), "function"));
        }
    }
    None
}

/// Statically scans common shell rc files under `home_dir` for wrapper functions or aliases
/// matching any discovered ACP agent binary/ID.
#[must_use]
pub fn detect_shell_rc_wrappers_in(home_dir: &Path, agent_ids: &[String]) -> Vec<ShellWrapperHint> {
    let targets: BTreeSet<String> = agent_ids
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if targets.is_empty() {
        return Vec::new();
    }

    let rc_candidates = [
        home_dir.join(".zshrc"),
        home_dir.join(".zprofile"),
        home_dir.join(".bashrc"),
        home_dir.join(".bash_profile"),
        home_dir.join(".config/fish/config.fish"),
    ];

    let mut hints = Vec::new();
    let mut seen_agents = BTreeSet::new();
    for path in rc_candidates {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_SHELL_RC_BYTES {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        for (idx, line) in text.lines().enumerate() {
            if let Some((agent_id, kind)) = match_shell_wrapper_line(line, &targets)
                && seen_agents.insert((agent_id.to_owned(), path.clone()))
            {
                hints.push(ShellWrapperHint {
                    agent_id: agent_id.to_owned(),
                    file_path: path.clone(),
                    line_number: idx + 1,
                    kind,
                });
            }
        }
    }
    hints
}

/// Statically scans the current user's shell rc files for wrapper functions/aliases matching
/// `agent_ids`.
#[must_use]
pub fn detect_shell_rc_wrappers(agent_ids: &[String]) -> Vec<ShellWrapperHint> {
    let Some(home) = user_home_dir() else {
        return Vec::new();
    };
    detect_shell_rc_wrappers_in(&home, agent_ids)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::agent_env::load_agent_env_overrides_from;

    static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(tag: &str) -> Self {
            let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!("redstart-{tag}-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).expect("mkdir");
            Self(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sync_captures_provider_env_without_clobbering_existing_entries() {
        let dir = TestDir::new("env-sync");
        write_private_file(
            &global_agent_env_path(dir.path()),
            b"GOOGLE_CLOUD_LOCATION=europe-west4\nCUSTOM_KEEP=1\n",
        )
        .expect("write existing");

        let added = sync_agent_env_file_from_iter(
            dir.path(),
            [
                ("GOOGLE_CLOUD_PROJECT", "my-proj"),
                ("GOOGLE_CLOUD_LOCATION", "global"),
                ("REDSTART_TOKEN", "never-capture"),
                ("UNRELATED_SHELL_VAR", "ignore"),
                ("HTTPS_PROXY", "http://127.0.0.1:8080"),
            ],
        )
        .expect("sync");
        assert_eq!(added, vec!["GOOGLE_CLOUD_PROJECT", "HTTPS_PROXY"]);

        let loaded = load_agent_env_overrides_from(dir.path(), None);
        assert_eq!(
            loaded.get("GOOGLE_CLOUD_PROJECT").map(String::as_str),
            Some("my-proj")
        );
        assert_eq!(
            loaded.get("GOOGLE_CLOUD_LOCATION").map(String::as_str),
            Some("europe-west4")
        );
        assert_eq!(loaded.get("CUSTOM_KEEP").map(String::as_str), Some("1"));
        assert!(!loaded.contains_key("REDSTART_TOKEN"));
        assert!(!loaded.contains_key("UNRELATED_SHELL_VAR"));
    }

    #[test]
    fn detects_shell_rc_wrapper_functions_and_aliases() {
        let dir = TestDir::new("env-rc");
        fs::write(
            dir.path().join(".zshrc"),
            "# comment\nomp() { GOOGLE_CLOUD_PROJECT=x command omp \"$@\"; }\nalias opencode='GOOGLE_CLOUD_LOCATION=global opencode'\nfunction claude {\n  command claude \"$@\"\n}\n",
        )
        .expect("write zshrc");

        let hints = detect_shell_rc_wrappers_in(
            dir.path(),
            &[
                "omp".to_owned(),
                "opencode".to_owned(),
                "claude".to_owned(),
                "agy".to_owned(),
            ],
        );
        assert_eq!(hints.len(), 3);
        assert_eq!(hints[0].agent_id, "omp");
        assert_eq!(hints[0].kind, "function");
        assert_eq!(hints[0].line_number, 2);
        assert_eq!(hints[1].agent_id, "opencode");
        assert_eq!(hints[1].kind, "alias");
        assert_eq!(hints[2].agent_id, "claude");
        assert_eq!(hints[2].kind, "function");
    }

    #[cfg(unix)]
    #[test]
    fn sync_refuses_to_clobber_group_writable_or_symlinked_agent_env() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = TestDir::new("env-sync-safe");
        let path = global_agent_env_path(dir.path());
        fs::write(&path, "CUSTOM_SECRET=keep-me\n").expect("write");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o664)).expect("chmod 664");

        let err = sync_agent_env_file_from_iter(dir.path(), [("GOOGLE_CLOUD_PROJECT", "new-proj")])
            .expect_err("0664 file must not be silently overwritten");
        assert!(err.to_string().contains("writable"));
        assert_eq!(
            fs::read_to_string(&path).expect("read"),
            "CUSTOM_SECRET=keep-me\n"
        );

        fs::remove_file(&path).expect("rm");
        let target = dir.path().join("dotfiles-agent.env");
        write_private_file(&target, b"DOTFILES_KEY=keep\n").expect("write target");
        std::os::unix::fs::symlink(&target, &path).expect("symlink");

        assert!(
            sync_agent_env_file_from_iter(dir.path(), [("GOOGLE_CLOUD_PROJECT", "new-proj")])
                .is_err()
        );
        assert!(
            fs::symlink_metadata(&path)
                .expect("meta")
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            fs::read_to_string(&target).expect("read target"),
            "DOTFILES_KEY=keep\n"
        );
    }

    #[test]
    fn sync_enforces_max_entries_and_file_size_bounds() {
        let dir = TestDir::new("env-sync-bounds");
        let many: Vec<(String, String)> = (0..(MAX_AGENT_ENV_ENTRIES + 20))
            .map(|i| (format!("OMP_VAR_{i:04}"), format!("v-{i}")))
            .collect();
        let added = sync_agent_env_file_from_iter(dir.path(), many).expect("capped sync");
        assert_eq!(added.len(), MAX_AGENT_ENV_ENTRIES);
        assert_eq!(
            load_agent_env_overrides_from(dir.path(), None).len(),
            MAX_AGENT_ENV_ENTRIES
        );

        let dir2 = TestDir::new("env-sync-oversize");
        let huge = "x".repeat(usize::try_from(MAX_AGENT_ENV_FILE_BYTES).unwrap() + 128);
        assert!(sync_agent_env_file_from_iter(dir2.path(), [("OMP_HUGE", huge)]).is_err());
        assert!(!global_agent_env_path(dir2.path()).exists());
    }

    #[test]
    fn captures_google_genai_and_gemini_cli_env_vars() {
        let captured = capture_provider_env_from_iter([
            ("GOOGLE_GENAI_USE_VERTEXAI", "true"),
            ("GOOGLE_GENAI_USE_GCA", "false"),
            ("GOOGLE_GEMINI_BASE_URL", "https://proxy.example"),
            ("GOOGLE_VERTEX_BASE_URL", "https://vertex.example"),
            ("GEMINI_MODEL", "gemini-2.5-pro"),
            ("GEMINI_CLI_USE_COMPUTE_ADC", "true"),
            ("UNRELATED_VAR", "ignore"),
        ]);
        assert_eq!(
            captured
                .get("GOOGLE_GENAI_USE_VERTEXAI")
                .map(String::as_str),
            Some("true")
        );
        assert_eq!(
            captured.get("GOOGLE_GEMINI_BASE_URL").map(String::as_str),
            Some("https://proxy.example")
        );
        assert_eq!(
            captured.get("GOOGLE_VERTEX_BASE_URL").map(String::as_str),
            Some("https://vertex.example")
        );
        assert_eq!(
            captured.get("GEMINI_MODEL").map(String::as_str),
            Some("gemini-2.5-pro")
        );
        assert_eq!(
            captured
                .get("GEMINI_CLI_USE_COMPUTE_ADC")
                .map(String::as_str),
            Some("true")
        );
        assert!(!captured.contains_key("UNRELATED_VAR"));
    }
}
