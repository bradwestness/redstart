//! Cross-platform `redstart-server update` CLI and in-process HTTP self-update engine.
//!
//! Fetches tagged GitHub Releases over rustls HTTPS, verifies `SHA256SUMS.txt` in constant time,
//! extracts & smoke-tests the staged binary, performs atomic in-place replacement (Linux/macOS
//! rename; Windows `.exe.old` swap), and triggers a clean service respawn or graceful shutdown.

use std::cmp::Ordering as CmpOrdering;
use std::path::PathBuf;
use std::sync::Once;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use clap::ValueEnum;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tracing::info;

use crate::self_update_guard::{
    check_self_update_eligibility, compare_semver, is_newer_version, parse_sha256sums,
    release_archive_name, release_target_triple,
};
use crate::self_update_routes::UpdateLockGuard;
pub use crate::self_update_routes::{
    UpdateApplyResult, UpdateArgs, UpdateCheckResult, run_update_cli,
};
use crate::self_update_swap::{
    extract_binary_from_archive, replace_executable, smoke_test_staged_binary,
    stage_binary_next_to, verify_sha256,
};

const DEFAULT_RELEASE_REPO: &str = "bradwestness/redstart";
const DEFAULT_API_BASE: &str = "https://api.github.com";
const MAX_RELEASE_JSON_BYTES: usize = 1024 * 1024;
const MAX_CHECKSUMS_BYTES: usize = 256 * 1024;
const MAX_ARCHIVE_BYTES: usize = 48 * 1024 * 1024;
const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const HTTP_REQUEST_TIMEOUT: Duration = Duration::from_secs(90);

static CRYPTO_INIT: Once = Once::new();

/// Release channel for `redstart-server update`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    /// Latest stable (non-prerelease) tagged GitHub Release.
    Stable,
    /// Latest tagged GitHub Release including prereleases (e.g. `v0.2.0-beta.1`).
    Beta,
}

impl UpdateChannel {
    /// Selects the default channel for `current_version` (`beta` if current is a prerelease,
    /// otherwise `stable`).
    #[must_use]
    pub fn default_for_version(current_version: &str) -> Self {
        if current_version.contains('-') {
            Self::Beta
        } else {
            Self::Stable
        }
    }
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

/// Configuration for testing or overriding release endpoints cleanly.
#[derive(Debug, Clone)]
pub struct UpdateSource {
    pub repo: String,
    pub api_base: String,
    pub allow_loopback_http: bool,
}

impl Default for UpdateSource {
    fn default() -> Self {
        #[cfg(feature = "test-update-source")]
        if let Some(api_base) = crate::self_update_guard::test_update_api_base() {
            return Self {
                repo: DEFAULT_RELEASE_REPO.to_owned(),
                api_base,
                allow_loopback_http: true,
            };
        }
        Self {
            repo: DEFAULT_RELEASE_REPO.to_owned(),
            api_base: DEFAULT_API_BASE.to_owned(),
            allow_loopback_http: false,
        }
    }
}

fn ensure_crypto_provider() {
    CRYPTO_INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

fn is_allowed_release_url(url: &reqwest::Url, allow_loopback_http: bool) -> bool {
    let scheme = url.scheme();
    let Some(host) = url.host_str() else {
        return false;
    };
    if allow_loopback_http
        && scheme == "http"
        && matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]")
    {
        return true;
    }
    if scheme != "https" {
        return false;
    }
    matches!(
        host.to_ascii_lowercase().as_str(),
        "api.github.com"
            | "github.com"
            | "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
            | "uploads.github.com"
    )
}

fn build_http_client(allow_loopback_http: bool) -> Result<reqwest::Client> {
    ensure_crypto_provider();
    let redirect = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 5 {
            attempt.error("too many redirects while downloading release")
        } else if is_allowed_release_url(attempt.url(), allow_loopback_http) {
            attempt.follow()
        } else {
            attempt.error("refused redirect to untrusted host or non-HTTPS URL")
        }
    });
    reqwest::Client::builder()
        .user_agent(format!("redstart-server/{}", crate::SERVER_VERSION))
        .connect_timeout(HTTP_CONNECT_TIMEOUT)
        .timeout(HTTP_REQUEST_TIMEOUT)
        .redirect(redirect)
        .build()
        .context("failed building HTTP client for self-update")
}

async fn fetch_bounded_bytes(
    client: &reqwest::Client,
    url_str: &str,
    max_bytes: usize,
    allow_loopback_http: bool,
) -> Result<Vec<u8>> {
    let parsed = reqwest::Url::parse(url_str).context("invalid release URL")?;
    if !is_allowed_release_url(&parsed, allow_loopback_http) {
        bail!("refused release fetch from untrusted URL: {url_str}");
    }
    let mut resp = client
        .get(parsed)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .with_context(|| format!("HTTP request failed for {url_str}"))?;
    let status = resp.status();
    if !status.is_success() {
        bail!("HTTP {status} fetching {url_str}");
    }
    if let Some(len) = resp.content_length()
        && len > max_bytes as u64
    {
        bail!("response from {url_str} exceeds size limit ({len} > {max_bytes} bytes)");
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.context("failed reading HTTP response")? {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            bail!("response from {url_str} exceeded maximum allowed size ({max_bytes} bytes)");
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

async fn fetch_json<T: DeserializeOwned>(
    client: &reqwest::Client,
    url: &str,
    allow_loopback_http: bool,
    ctx: &'static str,
) -> Result<T> {
    let bytes =
        fetch_bounded_bytes(client, url, MAX_RELEASE_JSON_BYTES, allow_loopback_http).await?;
    serde_json::from_slice(&bytes).context(ctx)
}

fn release_has_assets(rel: &GhRelease, target_triple: &str) -> bool {
    let want = release_archive_name(&rel.tag_name, target_triple);
    rel.assets.iter().any(|a| a.name == "SHA256SUMS.txt")
        && rel.assets.iter().any(|a| a.name == want)
}

fn pick_best_release(
    releases: Vec<GhRelease>,
    channel: UpdateChannel,
    target_triple: Option<&str>,
) -> Option<GhRelease> {
    releases
        .into_iter()
        .filter(|r| {
            !r.draft
                && (channel == UpdateChannel::Beta || !r.prerelease)
                && target_triple.is_none_or(|t| release_has_assets(r, t))
        })
        .max_by(|a, b| {
            compare_semver(&a.tag_name, &b.tag_name).unwrap_or_else(|| a.tag_name.cmp(&b.tag_name))
        })
}

async fn resolve_release(
    client: &reqwest::Client,
    source: &UpdateSource,
    channel: UpdateChannel,
    pinned_tag: Option<&str>,
    target_triple: Option<&str>,
) -> Result<Option<GhRelease>> {
    let base = source.api_base.trim_end_matches('/');
    if let Some(raw_tag) = pinned_tag.map(str::trim).filter(|s| !s.is_empty()) {
        if raw_tag.len() > 128
            || matches!(raw_tag, "." | "..")
            || raw_tag.contains("..")
            || !raw_tag
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'))
        {
            bail!("invalid release tag: {raw_tag}");
        }
        let url = format!("{base}/repos/{}/releases/tags/{raw_tag}", source.repo);
        let rel: GhRelease = fetch_json(
            client,
            &url,
            source.allow_loopback_http,
            "invalid GitHub release JSON",
        )
        .await?;
        if rel.draft {
            bail!("release {raw_tag} is still a draft");
        }
        return Ok(Some(rel));
    }

    let list_url = format!("{base}/repos/{}/releases?per_page=20", source.repo);
    let list_res: Result<Vec<GhRelease>> = fetch_json(
        client,
        &list_url,
        source.allow_loopback_http,
        "invalid GitHub releases list JSON",
    )
    .await;
    let list_ok = list_res.is_ok();
    if let Ok(releases) = list_res {
        if let Some(best) = pick_best_release(releases, channel, target_triple) {
            return Ok(Some(best));
        }
    } else if channel != UpdateChannel::Stable {
        return Err(list_res.unwrap_err());
    }

    if channel == UpdateChannel::Stable {
        let latest_url = format!("{base}/repos/{}/releases/latest", source.repo);
        if let Ok(rel) = fetch_json::<GhRelease>(
            client,
            &latest_url,
            source.allow_loopback_http,
            "invalid GitHub latest release JSON",
        )
        .await
        {
            return Ok(Some(rel).filter(|r| {
                !r.draft && !r.prerelease && target_triple.is_none_or(|t| release_has_assets(r, t))
            }));
        }
    }
    if list_ok {
        Ok(None)
    } else {
        bail!(
            "failed fetching GitHub releases from {base}/repos/{}",
            source.repo
        )
    }
}

/// Checks GitHub Releases for a newer version of `redstart-server`.
pub async fn check_for_update(
    source: &UpdateSource,
    channel: Option<UpdateChannel>,
    pinned_tag: Option<&str>,
) -> Result<UpdateCheckResult> {
    check_for_update_for_target(source, channel, pinned_tag, release_target_triple()).await
}

/// Checks GitHub Releases for a newer version of `redstart-server` targeting `target_triple`.
pub async fn check_for_update_for_target(
    source: &UpdateSource,
    channel: Option<UpdateChannel>,
    pinned_tag: Option<&str>,
    target_triple: Option<&str>,
) -> Result<UpdateCheckResult> {
    let current = crate::SERVER_VERSION.to_owned();
    let effective_channel = channel.unwrap_or_else(|| UpdateChannel::default_for_version(&current));
    let eligibility = check_self_update_eligibility();
    let client = build_http_client(source.allow_loopback_http)?;
    let release = resolve_release(
        &client,
        source,
        effective_channel,
        pinned_tag,
        target_triple,
    )
    .await?;
    let (latest_tag, latest_version, asset_available) = match release {
        Some(rel) => {
            let ver = rel
                .tag_name
                .strip_prefix('v')
                .unwrap_or(&rel.tag_name)
                .to_owned();
            let has_asset = target_triple.is_some_and(|t| release_has_assets(&rel, t));
            (Some(rel.tag_name), Some(ver), has_asset)
        }
        None => (None, None, false),
    };
    let update_available = asset_available
        && latest_version
            .as_deref()
            .is_some_and(|v| pinned_tag.is_some() || is_newer_version(&current, v));

    Ok(UpdateCheckResult {
        eligible: eligibility.is_eligible(),
        reason: eligibility.reason_message(),
        eligibility,
        current_version: current,
        channel: effective_channel,
        target: target_triple.map(str::to_owned),
        latest_tag,
        latest_version,
        update_available,
        asset_available,
    })
}

/// Downloads, checksum-verifies, smoke-tests, and swaps `target_exe` with the requested release.
pub async fn perform_update_to_path(
    source: &UpdateSource,
    target_exe: PathBuf,
    target_triple: &str,
    channel: Option<UpdateChannel>,
    pinned_tag: Option<&str>,
    force: bool,
) -> Result<UpdateApplyResult> {
    let _guard = UpdateLockGuard::try_acquire_global().map_err(|e| anyhow!("{}", e.message()))?;
    perform_update_locked(
        source,
        target_exe,
        target_triple,
        channel,
        pinned_tag,
        force,
    )
    .await
}

async fn download_and_verify_binary(
    client: &reqwest::Client,
    source: &UpdateSource,
    release: &GhRelease,
    target_triple: &str,
) -> Result<Vec<u8>> {
    let archive_name = release_archive_name(&release.tag_name, target_triple);
    let archive_asset = release
        .assets
        .iter()
        .find(|a| a.name == archive_name)
        .ok_or_else(|| {
            anyhow!(
                "release {} is missing asset `{archive_name}`",
                release.tag_name
            )
        })?;
    let sums_asset = release
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS.txt")
        .ok_or_else(|| anyhow!("release {} is missing `SHA256SUMS.txt`", release.tag_name))?;

    let sums_bytes = fetch_bounded_bytes(
        client,
        &sums_asset.browser_download_url,
        MAX_CHECKSUMS_BYTES,
        source.allow_loopback_http,
    )
    .await?;
    let sums_text =
        std::str::from_utf8(&sums_bytes).context("SHA256SUMS.txt is not valid UTF-8")?;
    let expected_sha = parse_sha256sums(sums_text, &archive_name).ok_or_else(|| {
        anyhow!(
            "SHA256SUMS.txt in {} does not contain an entry for `{archive_name}`",
            release.tag_name
        )
    })?;

    let archive_bytes = fetch_bounded_bytes(
        client,
        &archive_asset.browser_download_url,
        MAX_ARCHIVE_BYTES,
        source.allow_loopback_http,
    )
    .await?;
    verify_sha256(&archive_bytes, &expected_sha)?;

    let binary_name = if target_triple.contains("windows") {
        "redstart-server.exe"
    } else {
        "redstart-server"
    };
    extract_binary_from_archive(&archive_bytes, &archive_name, binary_name)
}

pub(crate) async fn perform_update_locked(
    source: &UpdateSource,
    target_exe: PathBuf,
    target_triple: &str,
    channel: Option<UpdateChannel>,
    pinned_tag: Option<&str>,
    force: bool,
) -> Result<UpdateApplyResult> {
    let current = crate::SERVER_VERSION.to_owned();
    let effective_channel = channel.unwrap_or_else(|| UpdateChannel::default_for_version(&current));
    let client = build_http_client(source.allow_loopback_http)?;

    let release = resolve_release(
        &client,
        source,
        effective_channel,
        pinned_tag,
        Some(target_triple),
    )
    .await?
    .ok_or_else(|| {
        anyhow!(
            "no published GitHub release with prebuilt `{target_triple}` server binaries found for channel {effective_channel:?}"
        )
    })?;
    let latest_version = release
        .tag_name
        .strip_prefix('v')
        .unwrap_or(&release.tag_name)
        .to_owned();

    if !force
        && pinned_tag.is_none()
        && compare_semver(&latest_version, &current) != Some(CmpOrdering::Greater)
    {
        return Ok(UpdateApplyResult {
            updated: false,
            restarting: false,
            from_version: current,
            to_version: latest_version,
            tag: release.tag_name,
            message: "redstart-server is already up to date.".to_owned(),
        });
    }

    let binary_bytes = download_and_verify_binary(&client, source, &release, target_triple).await?;
    let staged = stage_binary_next_to(&target_exe, &binary_bytes)?;
    if let Err(err) = smoke_test_staged_binary(&staged).await {
        let _ = std::fs::remove_file(&staged);
        return Err(err);
    }
    if let Err(err) = replace_executable(&staged, &target_exe) {
        let _ = std::fs::remove_file(&staged);
        return Err(err);
    }
    info!(from = %current, to = %latest_version, tag = %release.tag_name, path = %target_exe.display(), "Updated redstart-server binary in place");
    Ok(UpdateApplyResult {
        updated: true,
        restarting: false,
        from_version: current,
        to_version: latest_version.clone(),
        tag: release.tag_name,
        message: format!("Updated redstart-server to v{latest_version}."),
    })
}
