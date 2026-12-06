//! Environment eligibility checks, release target mapping, checksum parsing, and `SemVer`
//! comparison for `redstart-server` self-update.

use std::cmp::Ordering;
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};

use serde::Serialize;

/// Reason why in-place self-update is enabled or disabled on this host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SelfUpdateEligibility {
    Eligible,
    DisabledByEnv,
    ContainerManaged,
    PackageManagerManaged,
    ReadOnlyInstallPath,
    UnsupportedTarget,
}

impl SelfUpdateEligibility {
    #[must_use]
    pub const fn is_eligible(&self) -> bool {
        matches!(self, Self::Eligible)
    }

    #[must_use]
    pub const fn reason_message(&self) -> Option<&'static str> {
        match self {
            Self::Eligible => None,
            Self::DisabledByEnv => {
                Some("Self-update is disabled via REDSTART_DISABLE_SELF_UPDATE.")
            }
            Self::ContainerManaged => Some(
                "Running inside a container — update via your container manager (e.g. podman auto-update or pulling the latest image).",
            ),
            Self::PackageManagerManaged => Some(
                "Installed in a system or package-manager path — update via your OS package manager (e.g. Homebrew, dnf, apt).",
            ),
            Self::ReadOnlyInstallPath => Some(
                "The redstart-server binary directory is not writable by this user; update manually.",
            ),
            Self::UnsupportedTarget => Some(
                "Prebuilt binaries are not published for this OS/architecture; update from source via cargo install.",
            ),
        }
    }
}

/// Returns the canonical GitHub Release target triple for this compiled binary, or `None` if
/// prebuilt release binaries are not published for this `(target_os, target_arch)` pair.
#[must_use]
pub const fn release_target_triple() -> Option<&'static str> {
    target_triple_for(std::env::consts::OS, std::env::consts::ARCH)
}

/// Maps an `(os, arch)` pair to Redstart's published release target triple.
#[must_use]
pub const fn target_triple_for(os: &str, arch: &str) -> Option<&'static str> {
    match (os.as_bytes(), arch.as_bytes()) {
        (b"linux", b"x86_64") => Some("x86_64-unknown-linux-musl"),
        (b"linux", b"aarch64") => Some("aarch64-unknown-linux-musl"),
        (b"macos", b"aarch64") => Some("aarch64-apple-darwin"),
        (b"macos", b"x86_64") => Some("x86_64-apple-darwin"),
        (b"windows", b"x86_64") => Some("x86_64-pc-windows-msvc"),
        (b"windows", b"aarch64") => Some("aarch64-pc-windows-msvc"),
        _ => None,
    }
}

/// Returns the expected release archive filename for a given release tag and target triple.
#[must_use]
pub fn release_archive_name(tag: &str, target: &str) -> String {
    let ext = if target.contains("windows") {
        "zip"
    } else {
        "tar.gz"
    };
    format!("redstart-server-{tag}-{target}.{ext}")
}

/// Returns `true` if `REDSTART_DISABLE_SELF_UPDATE` is set to a truthy value (`1`, `true`, `yes`).
#[must_use]
pub fn is_disabled_by_env() -> bool {
    std::env::var("REDSTART_DISABLE_SELF_UPDATE").is_ok_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

/// Test-only loopback override for `UpdateSource::default()` when compiled with
/// `--features test-update-source`. Strictly restricted to loopback HTTP URLs.
#[cfg(feature = "test-update-source")]
#[must_use]
pub(crate) fn test_update_api_base() -> Option<String> {
    let raw = std::env::var("REDSTART_TEST_UPDATE_API_BASE").ok()?;
    let trimmed = raw.trim().trim_end_matches('/');
    let is_loopback = trimmed.starts_with("http://127.0.0.1:")
        || trimmed.starts_with("http://localhost:")
        || trimmed.starts_with("http://[::1]:");
    is_loopback.then(|| trimmed.to_owned())
}

/// Detects whether this process appears to be running inside an OCI container (Podman/Docker/Flatpak).
#[must_use]
pub fn is_running_in_container() -> bool {
    if Path::new("/.dockerenv").exists()
        || Path::new("/run/.containerenv").exists()
        || Path::new("/.flatpak-info").exists()
    {
        return true;
    }
    std::env::var("container").is_ok_and(|v| !v.trim().is_empty())
}

/// Detects whether `exe_path` lives under a system or package-manager managed prefix where
/// in-place binary replacement would conflict with the OS or package manager.
#[must_use]
pub fn is_package_manager_path(exe_path: &Path) -> bool {
    let raw = exe_path.to_string_lossy();
    let lower = raw.to_ascii_lowercase();
    let unix_prefixes = [
        "/usr/",
        "/bin/",
        "/sbin/",
        "/opt/homebrew/",
        "/usr/local/cellar/",
        "/nix/store/",
        "/snap/",
        "/app/",
        "/var/lib/flatpak/",
    ];
    if unix_prefixes.iter().any(|p| lower.starts_with(p)) {
        return true;
    }
    // Strip Windows verbatim extended-length prefix (`\\?\`) emitted by `fs::canonicalize`.
    let win_stripped = lower.strip_prefix("\\\\?\\").unwrap_or(&lower);
    let win_norm = win_stripped.replace('/', "\\");
    let bytes = win_norm.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\' {
        let after_drive = &win_norm[3..];
        let windows_prefixes = [
            "program files\\",
            "program files (x86)\\",
            "windows\\",
            "programdata\\chocolatey\\",
        ];
        if windows_prefixes.iter().any(|p| after_drive.starts_with(p)) {
            return true;
        }
    }
    false
}

/// Checks whether the directory containing `exe_path` is writable by the current user by creating
/// and immediately removing a tiny probe file (without modifying `exe_path`).
#[must_use]
pub fn is_install_dir_writable(exe_path: &Path) -> bool {
    let Some(parent) = exe_path.parent() else {
        return false;
    };
    let mut rand_bytes = [0u8; 8];
    if getrandom::fill(&mut rand_bytes).is_err() {
        return false;
    }
    let suffix = rand_bytes
        .iter()
        .fold(String::with_capacity(16), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        });
    let probe = parent.join(format!(".redstart-update-probe-{suffix}"));
    let created = OpenOptions::new().write(true).create_new(true).open(&probe);
    match created {
        Ok(file) => {
            drop(file);
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Resolves the canonical live executable path on disk for the running process.
///
/// Refuses nonexistent or Linux ` (deleted)` fallback paths so an out-of-band binary replacement
/// never causes self-update to rename a staged binary to a literal `redstart-server (deleted)` file.
#[must_use]
pub fn resolve_live_executable_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    resolve_live_executable_from(&exe)
}

#[must_use]
pub(crate) fn resolve_live_executable_from(raw: &Path) -> Option<PathBuf> {
    if let Ok(canonical) = std::fs::canonicalize(raw)
        && canonical.is_file()
    {
        return Some(canonical);
    }
    // On Linux, `/proc/self/exe` appends ` (deleted)` after an out-of-band unlink/rename.
    // Only recover if the underlying path without the suffix exists as a regular file.
    let raw_str = raw.to_str()?;
    let stripped = raw_str.strip_suffix(" (deleted)")?;
    let candidate = Path::new(stripped);
    let canonical = std::fs::canonicalize(candidate).ok()?;
    canonical.is_file().then_some(canonical)
}

/// Evaluates whether the currently running `redstart-server` binary is eligible for in-place
/// self-update.
#[must_use]
pub fn check_self_update_eligibility() -> SelfUpdateEligibility {
    if is_disabled_by_env() {
        return SelfUpdateEligibility::DisabledByEnv;
    }
    if release_target_triple().is_none() {
        return SelfUpdateEligibility::UnsupportedTarget;
    }
    if is_running_in_container() {
        return SelfUpdateEligibility::ContainerManaged;
    }
    let Some(canonical) = resolve_live_executable_path() else {
        return SelfUpdateEligibility::ReadOnlyInstallPath;
    };
    if is_package_manager_path(&canonical) {
        return SelfUpdateEligibility::PackageManagerManaged;
    }
    if !is_install_dir_writable(&canonical) {
        return SelfUpdateEligibility::ReadOnlyInstallPath;
    }
    SelfUpdateEligibility::Eligible
}

/// Convenience predicate used when advertising `"self_update"` in handshake & `/healthz`.
#[must_use]
pub fn is_self_update_enabled() -> bool {
    check_self_update_eligibility().is_eligible()
}

/// Returns the server's advertised capabilities list, appending `"self_update"` when eligible.
#[must_use]
pub fn advertised_server_capabilities() -> Vec<&'static str> {
    let mut caps: Vec<&'static str> = redstart_protocol::SERVER_CAPABILITIES.to_vec();
    if is_self_update_enabled() && !caps.contains(&"self_update") {
        caps.push("self_update");
    }
    caps
}

/// Parses a standard `sha256sum` / `SHA256SUMS.txt` manifest and returns the lowercase 64-hex
/// digest matching `filename` (ignoring leading `*` binary mode markers or `./` prefixes).
#[must_use]
pub fn parse_sha256sums(manifest: &str, filename: &str) -> Option<String> {
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let digest = parts.next()?;
        let entry = parts.next()?;
        if parts.next().is_some() {
            continue;
        }
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let normalized = entry.trim_start_matches('*').trim_start_matches("./");
        if normalized == filename {
            return Some(digest.to_ascii_lowercase());
        }
    }
    None
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedSemver<'a> {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Vec<&'a str>,
}

fn parse_semver(raw: &str) -> Option<ParsedSemver<'_>> {
    let stripped = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    let without_build = stripped.split('+').next().unwrap_or(stripped);
    let (core, pre_raw) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };
    let mut nums = core.split('.');
    let major = nums.next()?.parse::<u64>().ok()?;
    let minor = nums.next()?.parse::<u64>().ok()?;
    let patch = nums.next()?.parse::<u64>().ok()?;
    if nums.next().is_some() {
        return None;
    }
    let pre = pre_raw.map_or_default(|p| p.split('.').filter(|s| !s.is_empty()).collect());
    Some(ParsedSemver {
        major,
        minor,
        patch,
        pre,
    })
}

/// Compares two `SemVer` strings (optionally prefixed with `v`), following `SemVer` 2.0.0 precedence:
/// core `major.minor.patch`, then release > prerelease, then dot-separated prerelease identifiers.
#[must_use]
pub fn compare_semver(a: &str, b: &str) -> Option<Ordering> {
    let pa = parse_semver(a)?;
    let pb = parse_semver(b)?;
    let core_ord = (pa.major, pa.minor, pa.patch).cmp(&(pb.major, pb.minor, pb.patch));
    if core_ord != Ordering::Equal {
        return Some(core_ord);
    }
    match (pa.pre.is_empty(), pb.pre.is_empty()) {
        (true, true) => Some(Ordering::Equal),
        (true, false) => Some(Ordering::Greater),
        (false, true) => Some(Ordering::Less),
        (false, false) => {
            for (ia, ib) in pa.pre.iter().zip(pb.pre.iter()) {
                let ord = match (ia.parse::<u64>(), ib.parse::<u64>()) {
                    (Ok(na), Ok(nb)) => na.cmp(&nb),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => ia.cmp(ib),
                };
                if ord != Ordering::Equal {
                    return Some(ord);
                }
            }
            Some(pa.pre.len().cmp(&pb.pre.len()))
        }
    }
}

/// Returns `true` when `candidate` is strictly newer than `current` under `SemVer` 2.0.0.
#[must_use]
pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    compare_semver(candidate, current) == Some(Ordering::Greater)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_all_supported_release_targets_and_archive_names() {
        assert_eq!(
            target_triple_for("linux", "x86_64"),
            Some("x86_64-unknown-linux-musl")
        );
        assert_eq!(
            target_triple_for("linux", "aarch64"),
            Some("aarch64-unknown-linux-musl")
        );
        assert_eq!(
            target_triple_for("macos", "aarch64"),
            Some("aarch64-apple-darwin")
        );
        assert_eq!(
            target_triple_for("windows", "x86_64"),
            Some("x86_64-pc-windows-msvc")
        );
        assert_eq!(target_triple_for("freebsd", "x86_64"), None);
        assert_eq!(
            release_archive_name("v0.2.0", "x86_64-unknown-linux-musl"),
            "redstart-server-v0.2.0-x86_64-unknown-linux-musl.tar.gz"
        );
        assert_eq!(
            release_archive_name("v0.2.0", "x86_64-pc-windows-msvc"),
            "redstart-server-v0.2.0-x86_64-pc-windows-msvc.zip"
        );
    }

    #[test]
    fn detects_package_manager_prefixes_across_platforms() {
        assert!(is_package_manager_path(Path::new(
            "/usr/bin/redstart-server"
        )));
        assert!(is_package_manager_path(Path::new(
            "/opt/homebrew/bin/redstart-server"
        )));
        assert!(is_package_manager_path(Path::new(
            "/nix/store/abc-redstart/bin/redstart-server"
        )));
        assert!(is_package_manager_path(Path::new(
            "C:\\Program Files\\Redstart\\redstart-server.exe"
        )));
        assert!(is_package_manager_path(Path::new(
            "\\\\?\\C:\\Program Files\\Redstart\\redstart-server.exe"
        )));
        assert!(is_package_manager_path(Path::new(
            "\\\\?\\D:\\Program Files (x86)\\Redstart\\redstart-server.exe"
        )));
        assert!(is_package_manager_path(Path::new(
            "\\\\?\\C:\\ProgramData\\chocolatey\\bin\\redstart-server.exe"
        )));
        assert!(!is_package_manager_path(Path::new(
            "\\\\?\\C:\\Users\\brad\\AppData\\Local\\Redstart\\bin\\redstart-server.exe"
        )));
        assert!(!is_package_manager_path(Path::new(
            "/home/brad/.local/bin/redstart-server"
        )));
        assert!(!is_package_manager_path(Path::new(
            "/home/brad/.cargo/bin/redstart-server"
        )));
    }

    #[test]
    fn resolve_live_executable_rejects_deleted_nonexistent_and_recovers_replaced_file() {
        let dir =
            std::env::temp_dir().join(format!("redstart-live-exe-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");

        // Nonexistent ` (deleted)` path must return None (never fall back to literal suffix).
        let ghost = dir.join("ghost-server (deleted)");
        assert_eq!(resolve_live_executable_from(&ghost), None);

        // When the underlying file exists (replaced out-of-band), stripping ` (deleted)` resolves
        // to the canonical live binary rather than creating a ` (deleted)` sibling file.
        let real = dir.join("redstart-server");
        std::fs::write(&real, b"binary").expect("write real");
        let deleted_view = dir.join("redstart-server (deleted)");
        let resolved = resolve_live_executable_from(&deleted_view).expect("should recover");
        assert_eq!(resolved, std::fs::canonicalize(&real).expect("canon"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_sha256sums_strictly() {
        let digest = "a".repeat(64);
        let upper_b = "B".repeat(64);
        let manifest = format!(
            "# comment\n{digest}  redstart-server-v0.2.0-x86_64-unknown-linux-musl.tar.gz\n\
             {upper_b} *./redstart-server-v0.2.0-x86_64-pc-windows-msvc.zip\n"
        );
        assert_eq!(
            parse_sha256sums(
                &manifest,
                "redstart-server-v0.2.0-x86_64-unknown-linux-musl.tar.gz"
            ),
            Some(digest)
        );
        assert_eq!(
            parse_sha256sums(
                &manifest,
                "redstart-server-v0.2.0-x86_64-pc-windows-msvc.zip"
            ),
            Some("b".repeat(64))
        );
        assert_eq!(parse_sha256sums(&manifest, "other.tar.gz"), None);
    }

    #[test]
    fn compares_semver_with_prereleases_accurately() {
        assert!(is_newer_version("0.1.0", "v0.2.0"));
        assert!(is_newer_version("0.2.0-beta.1", "0.2.0-beta.2"));
        assert!(is_newer_version("0.2.0-beta.2", "0.2.0-beta.10"));
        assert!(is_newer_version("0.2.0-beta.10", "0.2.0"));
        assert!(!is_newer_version("0.2.0", "0.2.0-beta.1"));
        assert!(!is_newer_version("0.2.0", "v0.2.0"));
    }
}
