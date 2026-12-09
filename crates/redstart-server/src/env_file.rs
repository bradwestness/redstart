use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

/// Fields persisted into the owner-only `server.env` configuration file.
#[derive(Debug, Clone, Copy)]
pub struct EnvFileFields<'a> {
    pub token: Option<&'a str>,
    pub cwd: &'a str,
    pub bind: Option<&'a str>,
    pub public_url: Option<&'a str>,
    pub web_url: Option<&'a str>,
    pub tailscale_auth: Option<&'a str>,
}

/// Returns the user's home directory, preferring `USERPROFILE` on Windows and `HOME` on Unix.
#[must_use]
pub fn user_home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let raw = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(windows))]
    let raw = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));

    raw.filter(|s| !s.is_empty()).map(PathBuf::from)
}

/// Returns the default owner-only server environment file path across Linux, macOS, and Windows.
pub fn default_env_path() -> Result<PathBuf> {
    #[cfg(windows)]
    {
        if let Ok(appdata) = std::env::var("APPDATA")
            && !appdata.trim().is_empty()
        {
            return Ok(PathBuf::from(appdata).join("redstart").join("server.env"));
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.trim().is_empty()
    {
        return Ok(PathBuf::from(xdg).join("redstart").join("server.env"));
    }
    if let Some(home) = user_home_dir() {
        return Ok(home.join(".config").join("redstart").join("server.env"));
    }
    bail!(
        "cannot determine config directory (HOME / XDG_CONFIG_HOME / APPDATA are unset); pass --env-file explicitly"
    )
}

/// Expands a leading `~`, `~/`, or `~\` path against the current user's home directory.
#[must_use]
pub fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~"
        && let Some(home) = user_home_dir()
    {
        return home;
    }
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
        && let Some(home) = user_home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(trimmed)
}

/// Ensures an environment file value does not contain line breaks or NUL bytes.
pub fn validate_env_value(label: &str, value: &str) -> Result<()> {
    if value.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0')) {
        bail!("{label} must not contain newline or NUL characters");
    }
    Ok(())
}

/// Formats a value for systemd/POSIX `EnvironmentFile` syntax (quoting when needed).
fn format_env_value(value: &str) -> String {
    let needs_quotes = value.is_empty()
        || value
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | '#' | '$' | '`'));
    if !needs_quotes {
        return value.to_owned();
    }
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn unquote_env_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                if let Some(next) = chars.next() {
                    out.push(next);
                } else {
                    out.push('\\');
                }
            } else {
                out.push(ch);
            }
        }
        return out;
    }
    if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        return trimmed[1..trimmed.len() - 1].to_owned();
    }
    trimmed.to_owned()
}

/// Parses a single `KEY=VALUE` line from an env file, returning `None` for comments, blanks,
/// malformed lines, or empty keys/values.
#[must_use]
pub(crate) fn parse_env_line(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let (k, v) = trimmed.split_once('=')?;
    let key = k.trim();
    let val = unquote_env_value(v);
    if key.is_empty() || val.is_empty() {
        return None;
    }
    Some((key.to_owned(), val))
}

/// Loads all non-empty `KEY=VALUE` entries from a `server.env` file.
#[must_use]
pub fn load_env_file(path: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(text) = fs::read_to_string(path) else {
        return map;
    };
    for line in text.lines() {
        if let Some((key, val)) = parse_env_line(line) {
            map.insert(key, val);
        }
    }
    map
}

/// Reads a single `KEY=VALUE` entry from a specific env file path.
#[must_use]
pub fn read_env_value_from(path: &Path, key: &str) -> Option<String> {
    load_env_file(path).remove(key)
}

/// Reads a single `KEY=VALUE` entry from the default saved `server.env` (if present).
#[must_use]
pub fn read_saved_env_value(key: &str) -> Option<String> {
    default_env_path()
        .ok()
        .and_then(|path| read_env_value_from(&path, key))
}

/// Writes `server.env` with owner-only permissions (`0600` on Unix, SID-restricted ACL on Windows).
pub fn write_env_file(path: &Path, fields: &EnvFileFields<'_>) -> Result<()> {
    validate_env_value("REDSTART_CWD", fields.cwd)?;
    if let Some(tok) = fields.token {
        validate_env_value("REDSTART_TOKEN", tok)?;
    }
    if let Some(bind) = fields.bind {
        validate_env_value("REDSTART_BIND", bind)?;
    }
    if let Some(url) = fields.public_url {
        validate_env_value("REDSTART_PUBLIC_URL", url)?;
    }
    if let Some(web) = fields.web_url {
        validate_env_value("REDSTART_WEB_URL", web)?;
    }
    if let Some(ts_auth) = fields.tailscale_auth {
        validate_env_value("REDSTART_TAILSCALE_AUTH", ts_auth)?;
    }

    let mut content = String::from("# Redstart server environment (owner-readable only)\n");
    if let Some(tok) = fields.token {
        let _ = writeln!(content, "REDSTART_TOKEN={}", format_env_value(tok));
    }
    let _ = writeln!(content, "REDSTART_CWD={}", format_env_value(fields.cwd));
    if let Some(bind) = fields.bind {
        let _ = writeln!(content, "REDSTART_BIND={}", format_env_value(bind));
    }
    if let Some(url) = fields.public_url {
        let _ = writeln!(content, "REDSTART_PUBLIC_URL={}", format_env_value(url));
    }
    if let Some(web) = fields.web_url {
        let _ = writeln!(content, "REDSTART_WEB_URL={}", format_env_value(web));
    }
    if let Some(ts_auth) = fields.tailscale_auth {
        let _ = writeln!(
            content,
            "REDSTART_TAILSCALE_AUTH={}",
            format_env_value(ts_auth)
        );
    }
    write_private_file(path, content.as_bytes())
}

/// Atomically writes a file with strict owner-only permissions on Unix (`0600`) and Windows (SID ACL).
pub fn write_private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed creating {}", parent.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
                .with_context(|| format!("failed setting 0700 on {}", parent.display()))?;
        }
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("private");
        let mut nonce = [0u8; 8];
        getrandom::fill(&mut nonce).map_err(|err| anyhow::anyhow!("CSPRNG error: {err}"))?;
        let suffix = u64::from_le_bytes(nonce);
        let tmp_path = parent.join(format!(".{file_name}.tmp-{suffix:016x}"));

        let write_res = (|| -> Result<()> {
            let mut f = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&tmp_path)
                .with_context(|| format!("failed creating temp file {}", tmp_path.display()))?;
            f.set_permissions(fs::Permissions::from_mode(0o600))
                .with_context(|| format!("failed setting 0600 on {}", tmp_path.display()))?;
            f.write_all(bytes)
                .with_context(|| format!("failed writing {}", tmp_path.display()))?;
            f.sync_all()
                .with_context(|| format!("failed syncing {}", tmp_path.display()))?;
            fs::rename(&tmp_path, path)
                .with_context(|| format!("failed replacing {}", path.display()))?;
            Ok(())
        })();
        if write_res.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        write_res
    }

    #[cfg(windows)]
    {
        // Create/truncate empty file first, lock down ACL to current user SID, then write secrets.
        fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(path)
            .with_context(|| format!("failed creating {}", path.display()))?;
        restrict_windows_acl_to_current_user(path)?;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(path)
            .with_context(|| format!("failed opening {} for write", path.display()))?;
        f.write_all(bytes)
            .with_context(|| format!("failed writing {}", path.display()))?;
        f.sync_all()
            .with_context(|| format!("failed syncing {}", path.display()))?;
        Ok(())
    }

    #[cfg(not(any(unix, windows)))]
    {
        fs::write(path, bytes).with_context(|| format!("failed writing {}", path.display()))?;
        Ok(())
    }
}

#[cfg(windows)]
fn current_windows_sid() -> Result<String> {
    let out = std::process::Command::new("whoami")
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .context("failed running `whoami /user` to resolve current user SID")?;
    if !out.status.success() {
        bail!("`whoami /user` exited with {}", out.status);
    }
    let line = String::from_utf8_lossy(&out.stdout);
    let sid = line
        .trim()
        .rsplit(',')
        .next()
        .map(|s| s.trim().trim_matches('"'))
        .filter(|s| s.starts_with("S-1-"))
        .ok_or_else(|| anyhow::anyhow!("could not parse SID from `whoami /user`: {line}"))?;
    Ok(sid.to_owned())
}

#[cfg(windows)]
fn restrict_windows_acl_to_current_user(path: &Path) -> Result<()> {
    let sid = current_windows_sid()?;
    let grant = format!("*{sid}:(F)");
    let status = std::process::Command::new("icacls")
        .args([
            &path.display().to_string(),
            "/inheritance:r",
            "/grant:r",
            &grant,
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .with_context(|| format!("failed running icacls on {}", path.display()))?;
    if !status.success() {
        bail!("icacls failed setting owner-only ACL on {}", path.display());
    }
    Ok(())
}

/// Derives the human-facing Web UI base URL from a WebSocket pairing URL and optional saved web URL.
///
/// Correctly distinguishes:
/// - Tailscale dedicated port (`wss://host.ts.net:8444/acp` -> `https://host.ts.net:8444/`)
/// - Tailscale sub-path on port 443 (`wss://host.ts.net/acp` -> `https://host.ts.net/acp/ui`)
/// - Localhost (`ws://127.0.0.1:9123/acp` -> `http://127.0.0.1:9123/`)
#[must_use]
pub fn derive_web_url(ws_url: &str, saved_web_url: Option<&str>) -> String {
    if let Some(saved) = saved_web_url.map(str::trim).filter(|s| !s.is_empty()) {
        return saved.to_owned();
    }
    let http_url = ws_url
        .trim()
        .replacen("wss://", "https://", 1)
        .replacen("ws://", "http://", 1);
    let Some((scheme, rest)) = http_url.split_once("://") else {
        return http_url;
    };
    let (authority, path) = rest
        .find('/')
        .map_or((rest, ""), |idx| (&rest[..idx], &rest[idx..]));
    let clean_path = path.trim_end_matches('/');
    let has_explicit_port = if authority.starts_with('[') {
        authority.contains("]:")
    } else {
        authority.contains(':')
    };
    if scheme.eq_ignore_ascii_case("https") && !has_explicit_port && clean_path == "/acp" {
        return format!("{scheme}://{authority}/acp/ui");
    }
    let base_path = clean_path.strip_suffix("/acp").unwrap_or(clean_path);
    if base_path.is_empty() {
        format!("{scheme}://{authority}/")
    } else {
        format!("{scheme}://{authority}{base_path}/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_env_file_with_spaces_quotes_and_rejects_newlines() {
        let dir = std::env::temp_dir().join(format!("redstart-env-test-{}", std::process::id()));
        let env_path = dir.join("server.env");

        assert!(
            write_env_file(
                &env_path,
                &EnvFileFields {
                    token: Some("ok"),
                    cwd: "/tmp/evil\nLD_PRELOAD=/tmp/pwn.so",
                    bind: None,
                    public_url: None,
                    web_url: None,
                    tailscale_auth: None,
                },
            )
            .is_err()
        );

        write_env_file(
            &env_path,
            &EnvFileFields {
                token: Some("deadbeef1234"),
                cwd: "/tmp/my repos/\"quoted\"",
                bind: Some("127.0.0.1:9124"),
                public_url: Some("wss://box.ts.net:8444/acp"),
                web_url: Some("https://box.ts.net:8444/"),
                tailscale_auth: Some("auto"),
            },
        )
        .expect("write env");

        assert_eq!(
            read_env_value_from(&env_path, "REDSTART_TOKEN").as_deref(),
            Some("deadbeef1234")
        );
        assert_eq!(
            read_env_value_from(&env_path, "REDSTART_CWD").as_deref(),
            Some("/tmp/my repos/\"quoted\"")
        );
        assert_eq!(
            read_env_value_from(&env_path, "REDSTART_BIND").as_deref(),
            Some("127.0.0.1:9124")
        );
        assert_eq!(
            read_env_value_from(&env_path, "REDSTART_WEB_URL").as_deref(),
            Some("https://box.ts.net:8444/")
        );
        assert_eq!(
            read_env_value_from(&env_path, "REDSTART_TAILSCALE_AUTH").as_deref(),
            Some("auto")
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            // Pre-existing 0644 file must be tightened back to 0600 on overwrite.
            fs::set_permissions(&env_path, fs::Permissions::from_mode(0o644)).expect("chmod 644");
            write_private_file(&env_path, b"REDSTART_TOKEN=newtok\n").expect("rewrite private");
            let mode = fs::metadata(&env_path).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn derives_web_urls_accurately_for_port_subpath_and_localhost() {
        assert_eq!(
            derive_web_url("wss://box.ts.net:8444/acp", None),
            "https://box.ts.net:8444/"
        );
        assert_eq!(
            derive_web_url("wss://box.ts.net/acp", None),
            "https://box.ts.net/acp/ui"
        );
        assert_eq!(
            derive_web_url("ws://127.0.0.1:9123/acp", None),
            "http://127.0.0.1:9123/"
        );
        assert_eq!(
            derive_web_url("wss://box.ts.net/acp", Some("https://box.ts.net:9443/")),
            "https://box.ts.net:9443/"
        );
    }
}
