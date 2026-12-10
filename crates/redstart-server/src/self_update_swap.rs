//! Verified archive extraction, binary smoke testing, and cross-platform atomic binary swap
//! for `redstart-server` self-update.

use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tracing::{debug, warn};

/// Maximum uncompressed binary size accepted from a release archive (64 MiB).
pub const MAX_EXTRACTED_BINARY_BYTES: u64 = 64 * 1024 * 1024;
const SMOKE_TEST_TIMEOUT: Duration = Duration::from_secs(5);

/// Computes the lowercase hex SHA-256 digest of `bytes`.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

/// Verifies `bytes` against an expected lowercase/uppercase 64-char hex SHA-256 digest using
/// constant-time comparison.
pub fn verify_sha256(bytes: &[u8], expected_hex: &str) -> Result<()> {
    let expected = expected_hex.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("invalid expected SHA-256 checksum format");
    }
    let actual = sha256_hex(bytes);
    if !bool::from(actual.as_bytes().ct_eq(expected.as_bytes())) {
        bail!("SHA-256 checksum mismatch (expected {expected}, got {actual})");
    }
    Ok(())
}

/// Extracts the exact `binary_name` file from a `.tar.gz` or `.zip` archive with strict entry
/// filtering (no symlinks, no path traversal, bounded decompression size).
pub fn extract_binary_from_archive(
    archive_bytes: &[u8],
    archive_name: &str,
    binary_name: &str,
) -> Result<Vec<u8>> {
    let path = Path::new(archive_name);
    let is_tgz = archive_name.to_ascii_lowercase().ends_with(".tar.gz")
        || path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("tgz"));
    let is_zip = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
    if is_tgz {
        extract_from_tar_gz(archive_bytes, binary_name)
    } else if is_zip {
        extract_from_zip(archive_bytes, binary_name)
    } else {
        bail!("unsupported release archive format: {archive_name}");
    }
}

fn entry_matches_binary(raw_path: &str, binary_name: &str) -> bool {
    let normalized = raw_path.replace('\\', "/");
    let trimmed = normalized.trim_start_matches("./");
    if trimmed.contains("..") || trimmed.starts_with('/') {
        return false;
    }
    let file_name = trimmed.rsplit('/').next().unwrap_or("");
    file_name == binary_name
}

fn read_bounded(reader: &mut dyn Read) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut limited = reader.take(MAX_EXTRACTED_BINARY_BYTES + 1);
    limited
        .read_to_end(&mut out)
        .context("failed reading binary from archive")?;
    if out.len() as u64 > MAX_EXTRACTED_BINARY_BYTES {
        bail!("extracted binary exceeds maximum allowed size ({MAX_EXTRACTED_BINARY_BYTES} bytes)");
    }
    if out.is_empty() {
        bail!("extracted binary is empty");
    }
    Ok(out)
}

fn extract_from_tar_gz(archive_bytes: &[u8], binary_name: &str) -> Result<Vec<u8>> {
    let gz = GzDecoder::new(Cursor::new(archive_bytes));
    let mut archive = tar::Archive::new(gz);
    for entry_res in archive.entries().context("failed reading tar.gz entries")? {
        let mut entry = entry_res.context("corrupt tar.gz entry")?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path_str = entry
            .path()
            .context("invalid tar entry path")?
            .to_string_lossy()
            .into_owned();
        if entry_matches_binary(&path_str, binary_name) {
            return read_bounded(&mut entry);
        }
    }
    bail!("release archive did not contain `{binary_name}`");
}

fn extract_from_zip(archive_bytes: &[u8], binary_name: &str) -> Result<Vec<u8>> {
    let mut zip =
        zip::ZipArchive::new(Cursor::new(archive_bytes)).context("invalid zip archive")?;
    for idx in 0..zip.len() {
        let mut entry = zip.by_index(idx).context("corrupt zip entry")?;
        if entry.is_dir() || entry.is_symlink() {
            continue;
        }
        if entry
            .name()
            .is_ok_and(|name| entry_matches_binary(&name, binary_name))
        {
            return read_bounded(&mut entry);
        }
    }
    bail!("release zip archive did not contain `{binary_name}`");
}

/// Writes `binary_bytes` to a unique sibling staging file in `target_exe`'s parent directory,
/// sets executable permissions (`0o755` on Unix), and returns the staged path.
pub fn stage_binary_next_to(target_exe: &Path, binary_bytes: &[u8]) -> Result<PathBuf> {
    let parent = target_exe
        .parent()
        .ok_or_else(|| anyhow!("target executable has no parent directory"))?;
    let mut rand_bytes = [0u8; 8];
    getrandom::fill(&mut rand_bytes).map_err(|e| anyhow!("CSPRNG failure: {e}"))?;
    let suffix = rand_bytes
        .iter()
        .fold(String::with_capacity(16), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        });
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let staged = parent.join(format!(".redstart-server-stage-{suffix}{ext}"));

    let mut file = create_staged_file(&staged)?;
    if let Err(err) = file.write_all(binary_bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&staged);
        return Err(err).context("failed writing staged binary");
    }
    drop(file);
    Ok(staged)
}

#[cfg(unix)]
fn create_staged_file(path: &Path) -> Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o755)
        .open(path)
        .with_context(|| format!("failed creating staged binary at {}", path.display()))
}

#[cfg(not(unix))]
fn create_staged_file(path: &Path) -> Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .with_context(|| format!("failed creating staged binary at {}", path.display()))
}

/// Runs `<staged_binary> --version` under a tight timeout and validates the output starts with
/// `redstart-server` before replacing the live binary.
///
/// Retries transient `ExecutableFileBusy` (`ETXTBSY`) errors caused by concurrent `fork()`/`exec()`
/// in multi-threaded Linux processes briefly inheriting a writable file descriptor before `CLOEXEC`.
pub async fn smoke_test_staged_binary(staged: &Path) -> Result<String> {
    let mut attempt = 0u32;
    let output = loop {
        let mut cmd = tokio::process::Command::new(staged);
        cmd.arg("--version")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .env_remove("REDSTART_TOKEN")
            .kill_on_drop(true);
        match tokio::time::timeout(SMOKE_TEST_TIMEOUT, cmd.output())
            .await
            .context("staged binary `--version` check timed out")?
        {
            Ok(out) => break out,
            Err(err) if err.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 5 => {
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(10 * (1u64 << attempt))).await;
            }
            Err(err) => {
                return Err(err)
                    .context("failed executing staged binary for `--version` smoke test");
            }
        }
    };
    if !output.status.success() {
        bail!(
            "staged binary `--version` exited with status {}",
            output.status
        );
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !stdout.starts_with("redstart-server") {
        bail!("unexpected staged binary `--version` output: {stdout}");
    }
    Ok(stdout)
}

/// Atomically replaces `target_exe` with `staged` (on Unix via `rename`; on Windows via
/// `target_exe` -> `target_exe.old` swap with rollback on failure).
pub fn replace_executable(staged: &Path, target_exe: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        fs::rename(staged, target_exe).with_context(|| {
            format!(
                "failed atomically replacing {} with {}",
                target_exe.display(),
                staged.display()
            )
        })?;
        Ok(())
    }

    #[cfg(windows)]
    {
        let backup = old_backup_path(target_exe);
        let _ = fs::remove_file(&backup);
        fs::rename(target_exe, &backup).with_context(|| {
            format!(
                "failed moving running executable {} to {}",
                target_exe.display(),
                backup.display()
            )
        })?;
        if let Err(err) = fs::rename(staged, target_exe) {
            // Roll back so the host is never left without redstart-server.exe.
            let _ = fs::rename(&backup, target_exe);
            return Err(err).with_context(|| {
                format!(
                    "failed moving staged binary {} into {}",
                    staged.display(),
                    target_exe.display()
                )
            });
        }
        Ok(())
    }
}

/// Returns the `.old` sibling backup path used during Windows binary replacement.
#[must_use]
pub fn old_backup_path(target_exe: &Path) -> PathBuf {
    let mut os = target_exe.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

/// Best-effort startup cleanup of any leftover `.old` executable from a prior Windows self-update.
pub fn cleanup_stale_old_binary() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let backup = old_backup_path(&exe);
    if backup.exists() {
        match fs::remove_file(&backup) {
            Ok(()) => debug!(path = %backup.display(), "Cleaned up stale previous binary"),
            Err(err) => {
                warn!(path = %backup.display(), error = %err, "Failed cleaning up stale previous binary");
            }
        }
    }
}

#[cfg(test)]
pub(crate) use crate::self_update_respawn::build_windows_relaunch_script;
pub use crate::self_update_respawn::{
    restart_user_service_if_running, schedule_in_process_respawn,
};

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;

    fn build_tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        {
            let mut builder = tar::Builder::new(&mut gz);
            for (name, data) in entries {
                let mut header = tar::Header::new_gnu();
                header.set_size(data.len() as u64);
                header.set_mode(0o755);
                header.set_cksum();
                builder
                    .append_data(&mut header, *name, *data)
                    .expect("append tar entry");
            }
            builder.finish().expect("finish tar");
        }
        gz.finish().expect("finish gz")
    }

    fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, data) in entries {
                zip.start_file(*name, opts).expect("start zip entry");
                zip.write_all(data).expect("write zip entry");
            }
            zip.finish().expect("finish zip");
        }
        cursor.into_inner()
    }

    #[test]
    fn verifies_sha256_and_rejects_mismatch() {
        let payload = b"redstart-binary-bytes";
        let expected = sha256_hex(payload);
        verify_sha256(payload, &expected).expect("valid checksum");
        verify_sha256(payload, &expected.to_ascii_uppercase()).expect("uppercase valid");
        assert!(verify_sha256(b"tampered", &expected).is_err());
        assert!(verify_sha256(payload, "not-a-hash").is_err());
    }

    #[test]
    fn extracts_binary_from_tar_gz_and_zip_and_rejects_traversal() {
        let tgz = build_tar_gz(&[("redstart-server", b"ELF-BINARY")]);
        let got = extract_binary_from_archive(&tgz, "test.tar.gz", "redstart-server")
            .expect("extract tar.gz");
        assert_eq!(got, b"ELF-BINARY");

        let zip_bytes = build_zip(&[("redstart-server.exe", b"MZ-BINARY")]);
        let got_zip = extract_binary_from_archive(&zip_bytes, "test.zip", "redstart-server.exe")
            .expect("extract zip");
        assert_eq!(got_zip, b"MZ-BINARY");

        let traversal = build_zip(&[("../redstart-server.exe", b"EVIL")]);
        assert!(
            extract_binary_from_archive(&traversal, "test.zip", "redstart-server.exe").is_err()
        );
    }

    #[test]
    fn stages_and_atomically_replaces_file_in_temp_dir() {
        let dir = std::env::temp_dir().join(format!("redstart-swap-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");
        let target = dir.join("redstart-server");
        fs::write(&target, b"old-binary").expect("write old");

        let staged = stage_binary_next_to(&target, b"new-binary").expect("stage");
        replace_executable(&staged, &target).expect("replace");
        assert_eq!(fs::read(&target).expect("read new"), b"new-binary");
        assert!(!staged.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
