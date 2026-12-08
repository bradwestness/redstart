use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json};
use reqwest::header::{CONTENT_TYPE, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::io::AsyncReadExt;

use crate::fleet_client::{peer_endpoint_url, peer_headers, peer_http_client, read_bounded_bytes};
use crate::fleet_routes::require_auth;
use crate::host_identity::current_host_identity;
use crate::mcp::McpContext;
use crate::mcp_fleet::{is_local_host_target, resolve_enabled_fleet_peer};
use crate::server::RouterState;
use crate::workspace_download::{open_regular_file_hardened, resolve_contained_download_path};

/// Maximum file size permitted for peer-to-peer workspace transfers (16 MiB).
pub const MAX_TRANSFER_BYTES: usize = 16 * 1024 * 1024;
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_TRANSFER_RESP_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferReceiveResponse {
    pub ok: bool,
    pub path: String,
    pub dest_cwd: String,
    pub size_bytes: usize,
    pub sha256: String,
}

/// Computes lowercase hexadecimal SHA-256 digest of `bytes`.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Validates a strictly relative destination path inside a workspace (no `..`, root, or control chars).
pub fn validate_relative_dest_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 512 {
        return Err("destination path must be 1..=512 characters".to_owned());
    }
    if trimmed.chars().any(|c| c.is_control() || c == '\\') {
        return Err("destination path contains invalid characters".to_owned());
    }
    let p = Path::new(trimmed);
    let mut normalized = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => {
                if seg.is_empty() {
                    return Err("destination path contains empty segment".to_owned());
                }
                normalized.push(seg);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(
                    "destination path must stay strictly relative inside workspace".to_owned(),
                );
            }
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err("destination path cannot be empty".to_owned());
    }
    Ok(normalized)
}

struct TransferArgs {
    host: String,
    source_path: String,
    source_cwd: PathBuf,
    dest_path: Option<String>,
    dest_cwd: Option<String>,
    overwrite: bool,
}

fn parse_transfer_args(args: &Value, cwd: &Path) -> Result<TransferArgs, String> {
    let host = args
        .get("host")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `host` argument".to_owned())?;
    if is_local_host_target(host) {
        return Err(
            "target `host` must be a remote trusted fleet peer, not the local host".to_owned(),
        );
    }
    let source_path = args
        .get("source_path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `source_path` argument".to_owned())?;
    let source_cwd = args
        .get("source_cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| cwd.to_path_buf(), PathBuf::from);
    let dest_path = args
        .get("dest_path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let dest_cwd = args
        .get("dest_cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let overwrite = args
        .get("overwrite")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(TransferArgs {
        host: host.to_owned(),
        source_path: source_path.to_owned(),
        source_cwd,
        dest_path,
        dest_cwd,
        overwrite,
    })
}

/// MCP handler for `transfer_workspace_file`.
pub async fn handle_transfer_workspace_file(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    let req = parse_transfer_args(args, cwd)?;
    let peer = resolve_enabled_fleet_peer(&req.host, ctx).await?;
    let resolved = resolve_contained_download_path(&req.source_cwd, &req.source_path).await?;
    let (mut file, meta) = open_regular_file_hardened(&resolved).await?;
    let size_bytes = meta.len();
    if size_bytes > MAX_TRANSFER_BYTES as u64 {
        return Err(format!(
            "file exceeds peer transfer limit of {MAX_TRANSFER_BYTES} bytes ({size_bytes} bytes)"
        ));
    }
    let mut bytes = Vec::with_capacity(usize::try_from(size_bytes).unwrap_or(0));
    file.read_to_end(&mut bytes)
        .await
        .map_err(|e| format!("failed reading source file: {e}"))?;
    if bytes.len() > MAX_TRANSFER_BYTES {
        return Err(format!(
            "file exceeded peer transfer limit of {MAX_TRANSFER_BYTES} bytes while reading"
        ));
    }

    let default_dest = derive_default_dest_path(&req.source_cwd, &resolved, &req.source_path);
    let dest_rel = validate_relative_dest_path(req.dest_path.as_deref().unwrap_or(&default_dest))?;
    let dest_rel_str = dest_rel.to_string_lossy().to_string();
    let expected_sha = sha256_hex(&bytes);
    let received = send_file_to_peer(
        &peer,
        bytes,
        &dest_rel_str,
        req.dest_cwd.as_deref(),
        req.overwrite,
        &expected_sha,
    )
    .await?;

    serde_json::to_string_pretty(&json!({
        "ok": true,
        "peer_id": peer.id,
        "peer_name": peer.name,
        "source_path": resolved.display().to_string(),
        "dest_cwd": received.dest_cwd,
        "dest_path": received.path,
        "size_bytes": received.size_bytes,
        "sha256": received.sha256
    }))
    .map_err(|e| e.to_string())
}

async fn send_file_to_peer(
    peer: &crate::fleet_store::FleetPeerRecord,
    bytes: Vec<u8>,
    dest_rel_str: &str,
    dest_cwd: Option<&str>,
    overwrite: bool,
    expected_sha: &str,
) -> Result<TransferReceiveResponse, String> {
    let url = peer_endpoint_url(peer, "/api/fleet/workspace/receive")
        .map_err(|e| format!("invalid peer URL: {e}"))?;
    let self_id = current_host_identity();
    let mut headers = peer_headers(peer, Some(&self_id.host_id))
        .map_err(|e| format!("failed building peer headers: {e}"))?;
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(
        "x-redstart-dest-path",
        HeaderValue::from_str(dest_rel_str)
            .map_err(|e| format!("invalid dest_path header: {e}"))?,
    );
    headers.insert(
        "x-redstart-overwrite",
        HeaderValue::from_static(if overwrite { "true" } else { "false" }),
    );
    headers.insert(
        "x-redstart-sha256",
        HeaderValue::from_str(expected_sha).map_err(|e| format!("invalid sha256 header: {e}"))?,
    );
    if let Some(dcwd) = dest_cwd {
        headers.insert(
            "x-redstart-dest-cwd",
            HeaderValue::from_str(dcwd).map_err(|e| format!("invalid dest_cwd header: {e}"))?,
        );
    }

    let resp = peer_http_client()
        .post(&url)
        .headers(headers)
        .timeout(TRANSFER_TIMEOUT)
        .body(bytes)
        .send()
        .await
        .map_err(|e| format!("file transfer to peer `{}` failed: {e}", peer.name))?;
    let status = resp.status();
    let resp_bytes = read_bounded_bytes(resp, MAX_TRANSFER_RESP_BYTES)
        .await
        .map_err(|e| format!("reading transfer response from `{}`: {e}", peer.name))?;
    if !status.is_success() {
        let preview = String::from_utf8_lossy(&resp_bytes);
        return Err(format!(
            "peer `{}` rejected file transfer (HTTP {}): {}",
            peer.name,
            status.as_u16(),
            preview.chars().take(200).collect::<String>()
        ));
    }
    let received: TransferReceiveResponse = serde_json::from_slice(&resp_bytes)
        .map_err(|e| format!("invalid transfer response from `{}`: {e}", peer.name))?;
    if !bool::from(received.sha256.as_bytes().ct_eq(expected_sha.as_bytes())) {
        return Err(format!(
            "SHA-256 verification mismatch from peer `{}` (expected {}, got {})",
            peer.name, expected_sha, received.sha256
        ));
    }
    Ok(received)
}

fn derive_default_dest_path(source_cwd: &Path, resolved: &Path, raw_source: &str) -> String {
    if let Ok(canonical_cwd) = std::fs::canonicalize(source_cwd)
        && let Ok(rel) = resolved.strip_prefix(&canonical_cwd)
        && !rel.as_os_str().is_empty()
    {
        return rel.to_string_lossy().to_string();
    }
    resolved.file_name().map_or_else(
        || raw_source.to_owned(),
        |f| f.to_string_lossy().to_string(),
    )
}

/// Authenticated peer endpoint `POST /api/fleet/workspace/receive` writing an artifact atomically.
pub(crate) async fn receive_workspace_file_handler(
    State(state): State<RouterState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> impl IntoResponse {
    if let Err(err) = require_auth(&state, &headers, &query) {
        return err.into_response();
    }
    if body.len() > MAX_TRANSFER_BYTES {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({"error": format!("file exceeds {MAX_TRANSFER_BYTES} byte limit")})),
        )
            .into_response();
    }
    let Some(raw_dest_path) = headers
        .get("x-redstart-dest-path")
        .and_then(|v| v.to_str().ok())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "missing X-Redstart-Dest-Path header"})),
        )
            .into_response();
    };
    let rel_dest = match validate_relative_dest_path(raw_dest_path) {
        Ok(p) => p,
        Err(msg) => return (StatusCode::BAD_REQUEST, Json(json!({"error": msg}))).into_response(),
    };
    let overwrite = headers
        .get("x-redstart-overwrite")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1");
    let expected_sha = headers
        .get("x-redstart-sha256")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let actual_sha = sha256_hex(&body);
    if let Some(exp) = expected_sha
        && (exp.len() != 64
            || !bool::from(
                actual_sha
                    .as_bytes()
                    .ct_eq(exp.to_ascii_lowercase().as_bytes()),
            ))
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "SHA-256 digest mismatch"})),
        )
            .into_response();
    }

    let base_cwd = headers
        .get("x-redstart-dest-cwd")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            PathBuf::from,
        );

    let payload = body.to_vec();
    let res = tokio::task::spawn_blocking(move || {
        write_received_file_safe(&base_cwd, &rel_dest, &payload, overwrite, actual_sha)
    })
    .await;
    match res {
        Ok(Ok(ok)) => (StatusCode::OK, Json(ok)).into_response(),
        Ok(Err((status, msg))) => (status, Json(json!({"error": msg}))).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("transfer write task failed: {err}")})),
        )
            .into_response(),
    }
}

fn write_received_file_safe(
    base_cwd: &Path,
    rel_dest: &Path,
    bytes: &[u8],
    overwrite: bool,
    sha256: String,
) -> Result<TransferReceiveResponse, (StatusCode, String)> {
    let canonical_base = std::fs::canonicalize(base_cwd).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "destination directory does not exist".to_owned(),
        )
    })?;
    if !canonical_base.is_dir() {
        return Err((
            StatusCode::BAD_REQUEST,
            "destination cwd is not a directory".to_owned(),
        ));
    }

    let components: Vec<_> = rel_dest.components().collect();
    let (file_comp, parent_comps) = components
        .split_last()
        .ok_or_else(|| (StatusCode::BAD_REQUEST, "empty destination path".to_owned()))?;

    let mut cur = canonical_base.clone();
    for comp in parent_comps {
        cur.push(comp);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err((
                        StatusCode::FORBIDDEN,
                        "destination parent contains a symlink or non-directory".to_owned(),
                    ));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&cur).map_err(|e| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("failed creating destination subdirectory: {e}"),
                    )
                })?;
            }
            Err(err) => {
                return Err((
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("failed inspecting destination parent: {err}"),
                ));
            }
        }
    }

    let final_path = cur.join(file_comp);
    if let Ok(meta) = std::fs::symlink_metadata(&final_path) {
        if meta.file_type().is_symlink() || meta.is_dir() {
            return Err((
                StatusCode::FORBIDDEN,
                "refusing to write over a symlink or directory".to_owned(),
            ));
        }
        if !overwrite {
            return Err((
                StatusCode::CONFLICT,
                "destination file already exists (pass overwrite=true to replace)".to_owned(),
            ));
        }
    }

    let mut rand_bytes = [0u8; 8];
    let _ = getrandom::fill(&mut rand_bytes);
    let tmp_name = format!(".redstart-xfer-{:016x}.tmp", u64::from_be_bytes(rand_bytes));
    let tmp_path = cur.join(tmp_name);
    write_atomic_temp(&tmp_path, bytes)?;
    let place_res = if overwrite {
        std::fs::rename(&tmp_path, &final_path)
    } else {
        // Hard-link fails atomically with AlreadyExists if destination appeared concurrently.
        std::fs::hard_link(&tmp_path, &final_path).map(|()| {
            let _ = std::fs::remove_file(&tmp_path);
        })
    };
    if let Err(err) = place_res {
        let _ = std::fs::remove_file(&tmp_path);
        let status = if err.kind() == std::io::ErrorKind::AlreadyExists {
            StatusCode::CONFLICT
        } else {
            StatusCode::INTERNAL_SERVER_ERROR
        };
        return Err((status, format!("failed placing transferred file: {err}")));
    }
    Ok(TransferReceiveResponse {
        ok: true,
        path: rel_dest.to_string_lossy().to_string(),
        dest_cwd: canonical_base.display().to_string(),
        size_bytes: bytes.len(),
        sha256,
    })
}

fn write_atomic_temp(tmp_path: &Path, bytes: &[u8]) -> Result<(), (StatusCode, String)> {
    use std::io::Write as _;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.custom_flags(libc::O_NOFOLLOW).mode(0o600);
    }
    let mut f = opts.open(tmp_path).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed creating temporary transfer file: {e}"),
        )
    })?;
    if let Err(err) = f.write_all(bytes).and_then(|()| f.sync_data()) {
        let _ = std::fs::remove_file(tmp_path);
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed writing transferred file: {err}"),
        ));
    }
    Ok(())
}
