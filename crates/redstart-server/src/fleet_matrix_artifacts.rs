//! SHA-256-verified cross-host matrix artifact pull-back and atomic local staging.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use axum::http::{HeaderName, HeaderValue};
use subtle::ConstantTimeEq as _;

use crate::fleet_client::{peer_endpoint_url, peer_headers, peer_http_client, read_bounded_bytes};
use crate::fleet_matrix_exec::read_contained_artifact_bytes;
use crate::fleet_matrix_types::{
    MatrixExecArtifactDigest, MatrixFetchArtifactRequest, PulledMatrixArtifact,
};
use crate::fleet_store::FleetPeerRecord;
use crate::fleet_teleport_client::extract_json_error;
use crate::fleet_transfer::{MAX_TRANSFER_BYTES, sha256_hex, validate_relative_dest_path};
use crate::host_identity::generate_host_id;
use crate::worktree_teleport_types::{
    TempFileGuard, normalize_canonical_path, sanitize_teleport_slug, write_private_temp_file,
};

const ARTIFACT_FETCH_TIMEOUT: Duration = Duration::from_secs(60);

/// Pulls a declared artifact from a local or remote matrix leg, verifies its SHA-256 digest
/// in constant time against `digest.sha256`, and writes it atomically into
/// `<origin_cwd>/.redstart-artifacts/<matrix_id>/<leg_id>-<host_slug>/<rel_path>`.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn pull_and_verify_matrix_artifact(
    origin_cwd: &Path,
    matrix_id: &str,
    leg_id: &str,
    host_name: &str,
    peer: Option<&FleetPeerRecord>,
    self_host_id: &str,
    worktree_path: &str,
    digest: &MatrixExecArtifactDigest,
    next_hop: u8,
) -> PulledMatrixArtifact {
    let Some(expected_sha) = digest.sha256.as_deref() else {
        return PulledMatrixArtifact {
            rel_path: digest.rel_path.clone(),
            local_path: None,
            bytes: 0,
            sha256: None,
            verified: false,
            error: digest
                .error
                .clone()
                .or_else(|| Some("artifact not produced".to_owned())),
        };
    };

    let fetched = if let Some(p) = peer {
        fetch_remote_artifact_bytes(p, self_host_id, worktree_path, &digest.rel_path, next_hop)
            .await
            .map_err(|e| e.to_string())
    } else {
        let wt = Path::new(worktree_path);
        read_contained_artifact_bytes(wt, &digest.rel_path).await
    };

    let bytes = match fetched {
        Ok(b) => b,
        Err(err) => {
            return PulledMatrixArtifact {
                rel_path: digest.rel_path.clone(),
                local_path: None,
                bytes: 0,
                sha256: None,
                verified: false,
                error: Some(err),
            };
        }
    };

    let actual_sha = sha256_hex(&bytes);
    let matches = expected_sha.len() == 64
        && bool::from(
            actual_sha
                .as_bytes()
                .ct_eq(expected_sha.to_ascii_lowercase().as_bytes()),
        );
    if !matches {
        return PulledMatrixArtifact {
            rel_path: digest.rel_path.clone(),
            local_path: None,
            bytes: bytes.len(),
            sha256: Some(actual_sha),
            verified: false,
            error: Some("artifact SHA-256 verification failed".to_owned()),
        };
    }

    let origin = origin_cwd.to_path_buf();
    let mid = sanitize_teleport_slug(matrix_id);
    let leg_host_slug = format!(
        "{}-{}",
        sanitize_teleport_slug(leg_id),
        sanitize_teleport_slug(host_name)
    );
    let rel_raw = digest.rel_path.clone();
    let bytes_len = bytes.len();
    let write_res = tokio::task::spawn_blocking(move || {
        write_verified_artifact(&origin, &mid, &leg_host_slug, &rel_raw, &bytes)
    })
    .await;

    match write_res {
        Ok(Ok(local_path)) => PulledMatrixArtifact {
            rel_path: digest.rel_path.clone(),
            local_path: Some(local_path.to_string_lossy().into_owned()),
            bytes: bytes_len,
            sha256: Some(actual_sha),
            verified: true,
            error: None,
        },
        Ok(Err(err)) => PulledMatrixArtifact {
            rel_path: digest.rel_path.clone(),
            local_path: None,
            bytes: bytes_len,
            sha256: Some(actual_sha),
            verified: false,
            error: Some(err),
        },
        Err(err) => PulledMatrixArtifact {
            rel_path: digest.rel_path.clone(),
            local_path: None,
            bytes: bytes_len,
            sha256: Some(actual_sha),
            verified: false,
            error: Some(format!("write task failed: {err}")),
        },
    }
}

async fn fetch_remote_artifact_bytes(
    peer: &FleetPeerRecord,
    self_host_id: &str,
    worktree_path: &str,
    rel_path: &str,
    next_hop: u8,
) -> Result<Vec<u8>> {
    let url = peer_endpoint_url(peer, "/api/fleet/matrix/fetch-artifact")?;
    let mut headers = peer_headers(peer, Some(self_host_id))?;
    headers.insert(
        HeaderName::from_static("x-redstart-fleet-hop"),
        HeaderValue::from_str(&next_hop.to_string())
            .unwrap_or_else(|_| HeaderValue::from_static("1")),
    );
    let resp = peer_http_client()
        .post(&url)
        .headers(headers)
        .json(&MatrixFetchArtifactRequest {
            worktree_path: worktree_path.to_owned(),
            rel_path: rel_path.to_owned(),
        })
        .timeout(ARTIFACT_FETCH_TIMEOUT)
        .send()
        .await
        .with_context(|| format!("failed fetching artifact `{rel_path}` from '{}'", peer.name))?;
    let status = resp.status();
    let bytes = read_bounded_bytes(resp, MAX_TRANSFER_BYTES).await?;
    if !status.is_success() {
        let msg = extract_json_error(&bytes).unwrap_or_else(|| format!("HTTP {status}"));
        bail!("{msg}");
    }
    Ok(bytes)
}

fn write_verified_artifact(
    origin_cwd: &Path,
    matrix_id: &str,
    leg_host_slug: &str,
    raw_rel: &str,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    let rel = validate_relative_dest_path(raw_rel)?;
    let canon_origin = normalize_canonical_path(
        std::fs::canonicalize(origin_cwd).map_err(|e| format!("invalid origin workspace: {e}"))?,
    );
    let root = canon_origin
        .join(".redstart-artifacts")
        .join(matrix_id)
        .join(leg_host_slug);
    let dest = root.join(&rel);
    let parent = dest
        .parent()
        .ok_or_else(|| "invalid artifact destination parent".to_owned())?;

    let mut walk = canon_origin.clone();
    let rel_from_origin = dest
        .strip_prefix(&canon_origin)
        .map_err(|_| "artifact destination escaped origin workspace".to_owned())?;
    for comp in rel_from_origin.components() {
        walk.push(comp);
        if let Ok(meta) = std::fs::symlink_metadata(&walk)
            && meta.file_type().is_symlink()
        {
            return Err(format!("refusing symlink component at {}", walk.display()));
        }
    }

    std::fs::create_dir_all(parent).map_err(|e| format!("failed creating artifact dir: {e}"))?;
    let nonce = sanitize_teleport_slug(&generate_host_id()[..10]);
    let tmp = parent.join(format!(".rs-art-{}-{nonce}.tmp", std::process::id()));
    let _tmp_guard = TempFileGuard(tmp.clone());
    write_private_temp_file(&tmp, bytes)
        .map_err(|e| format!("failed writing temp artifact: {e}"))?;
    std::fs::rename(&tmp, &dest).map_err(|e| format!("failed committing artifact: {e}"))?;
    Ok(dest)
}
