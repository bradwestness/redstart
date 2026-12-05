use std::io::ErrorKind;
use std::path::Path;
use std::time::{Duration, SystemTime};

use tracing::warn;

const MAX_RETENTION_DAYS: u64 = 36_500;
const SECS_PER_DAY: u64 = 86_400;
const MAX_UPLOAD_ENTRIES_SCANNED: usize = 10_000;

/// Removes regular files in `uploads_dir` older than `retention_days` without following symlinks
/// or recursing into subdirectories.
pub async fn prune_expired_uploads(
    uploads_dir: &Path,
    retention_days: u64,
    now: SystemTime,
) -> u64 {
    if retention_days == 0 {
        return 0;
    }
    let Ok(dir_meta) = tokio::fs::symlink_metadata(uploads_dir).await else {
        return 0;
    };
    if !dir_meta.file_type().is_dir() {
        return 0;
    }
    let max_age = Duration::from_secs(
        retention_days
            .min(MAX_RETENTION_DAYS)
            .saturating_mul(SECS_PER_DAY),
    );
    let Some(cutoff_time) = now.checked_sub(max_age) else {
        return 0;
    };
    let Ok(mut entries) = tokio::fs::read_dir(uploads_dir).await else {
        return 0;
    };

    let mut removed: u64 = 0;
    for _ in 0..MAX_UPLOAD_ENTRIES_SCANNED {
        let Ok(Some(entry)) = entries.next_entry().await else {
            break;
        };
        let path = entry.path();
        let Ok(meta) = tokio::fs::symlink_metadata(&path).await else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        if meta.modified().is_ok_and(|m| m < cutoff_time) {
            match tokio::fs::remove_file(&path).await {
                Ok(()) => removed = removed.saturating_add(1),
                Err(err) if err.kind() == ErrorKind::NotFound => {}
                Err(err) => {
                    warn!(error = %err, path = %path.display(), "Failed removing expired upload");
                }
            }
        }
    }
    removed
}
