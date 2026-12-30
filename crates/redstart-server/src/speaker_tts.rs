//! Local-first Text-to-Speech synthesis for LAN smart speakers (Google Home / Nest Cast).
//!
//! Prefers an optional self-hosted OpenAI-compatible `/v1/audio/speech` endpoint (e.g. Voice Lab /
//! Kokoro-FastAPI / Speaches) and automatically falls back to OS built-in TTS (`espeak-ng` on
//! Linux, `say` on macOS, PowerShell SAPI on Windows) with zero cloud relays.

use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use serde::Serialize;
use tokio::process::Command;
use tracing::warn;

use crate::fleet_client::read_bounded_bytes;
use crate::mcp_hub_url::{
    is_always_blocked_ip, is_metadata_domain, is_private_or_internal_ip, parse_ip_host,
};

/// Maximum synthesized spoken text length before truncation (keeps speaker announcements crisp).
pub const MAX_SPOKEN_CHARS: usize = 380;
/// Maximum audio clip size accepted from neural or OS TTS engines (4 MiB).
pub const MAX_TTS_AUDIO_BYTES: usize = 4 * 1024 * 1024;
const NEURAL_TTS_TIMEOUT: Duration = Duration::from_secs(12);
const OS_TTS_TIMEOUT: Duration = Duration::from_secs(10);

/// Runtime TTS settings initialized from CLI flags, env vars, or `server.env`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TtsRuntimeConfig {
    pub endpoint_url: Option<String>,
    pub voice: String,
    pub model: String,
    pub api_key: Option<String>,
}

impl Default for TtsRuntimeConfig {
    fn default() -> Self {
        Self {
            endpoint_url: None,
            voice: "af_heart".to_owned(),
            model: "kokoro".to_owned(),
            api_key: None,
        }
    }
}

/// Synthesized audio buffer ready to stream to a LAN Cast device.
#[derive(Debug, Clone)]
pub struct SynthesizedClip {
    pub bytes: Vec<u8>,
    pub content_type: &'static str,
    pub engine: &'static str,
}

/// Public summary of available TTS engines for UI diagnostics (never exposes API keys).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TtsCapabilities {
    pub neural_configured: bool,
    pub neural_host: Option<String>,
    pub os_fallback: Option<String>,
    pub ready: bool,
}

fn tts_config_store() -> &'static RwLock<TtsRuntimeConfig> {
    static STORE: OnceLock<RwLock<TtsRuntimeConfig>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(TtsRuntimeConfig::default()))
}

/// Installs the active runtime TTS configuration for smart speaker synthesis.
pub fn set_tts_runtime_config(cfg: TtsRuntimeConfig) {
    if let Ok(mut guard) = tts_config_store().write() {
        *guard = cfg;
    }
}

/// Returns a snapshot of the active runtime TTS configuration.
#[must_use]
pub fn tts_runtime_config() -> TtsRuntimeConfig {
    tts_config_store()
        .read()
        .map_or_else(|_| TtsRuntimeConfig::default(), |g| g.clone())
}

/// Validates a configured neural TTS endpoint URL (must be `https://`, or `http://` targeting a
/// loopback/LAN/Tailscale private host; blocks cloud metadata IPs/domains).
pub fn validate_tts_endpoint_url(raw: &str) -> Result<reqwest::Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 1024 {
        bail!("TTS endpoint URL must be 1..=1024 bytes");
    }
    let parsed = reqwest::Url::parse(trimmed).context("invalid TTS endpoint URL")?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        bail!("TTS endpoint URL must use http:// or https://");
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        bail!("TTS endpoint URL must not embed credentials; use REDSTART_TTS_API_KEY");
    }
    let host = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| anyhow::anyhow!("TTS endpoint URL is missing host"))?;
    if is_metadata_domain(host) {
        bail!("TTS endpoint host `{host}` is a blocked metadata domain");
    }
    if let Some(ip) = parse_ip_host(host) {
        if is_always_blocked_ip(ip) {
            bail!("TTS endpoint IP `{ip}` is blocked");
        }
        if scheme == "http" && !is_private_or_internal_ip(ip) {
            bail!("plaintext http:// TTS endpoint must target loopback, LAN, or Tailscale");
        }
    } else if scheme == "http" {
        let lower_host = host.to_ascii_lowercase();
        let allowed_private_domain = lower_host == "localhost"
            || lower_host.ends_with(".ts.net")
            || matches!(
                lower_host.rsplit_once('.').map(|(_, tld)| tld),
                Some("local" | "lan" | "internal")
            );
        if !allowed_private_domain {
            bail!("plaintext http:// TTS endpoint must target localhost, .local, .lan, or .ts.net");
        }
    }
    Ok(parsed)
}

/// Strips markdown, code fences, and raw URLs to produce crisp, speakable plain text.
#[must_use]
pub fn sanitize_spoken_text(raw: &str, max_chars: usize) -> String {
    let mut no_fences = String::with_capacity(raw.len());
    let mut in_fence = false;
    for line in raw.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if !in_fence {
            no_fences.push_str(line);
            no_fences.push(' ');
        }
    }

    // Replace Markdown links `[label](target)` with `label`.
    let mut unlinked = String::with_capacity(no_fences.len());
    let chars: Vec<char> = no_fences.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '['
            && let Some(close_b) = chars[i + 1..].iter().position(|&c| c == ']')
        {
            let b_end = i + 1 + close_b;
            if b_end + 1 < chars.len()
                && chars[b_end + 1] == '('
                && let Some(close_p) = chars[b_end + 2..].iter().position(|&c| c == ')')
            {
                for &ch in &chars[i + 1..b_end] {
                    unlinked.push(ch);
                }
                i = b_end + 2 + close_p + 1;
                continue;
            }
        }
        unlinked.push(chars[i]);
        i += 1;
    }

    // Drop raw URLs and markdown punctuation while collapsing whitespace.
    let mut words = Vec::new();
    for token in unlinked.split_whitespace() {
        let lower = token.to_ascii_lowercase();
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("file://")
            || lower.starts_with("wss://")
            || lower.starts_with("ws://")
        {
            continue;
        }
        let cleaned: String = token
            .chars()
            .filter(|&c| !c.is_control() && !matches!(c, '`' | '*' | '#' | '>' | '~'))
            .collect();
        let trimmed = cleaned.trim_matches(|c: char| matches!(c, '_' | '|'));
        if !trimmed.is_empty() {
            words.push(trimmed.to_owned());
        }
    }

    let joined = words.join(" ");
    if joined.chars().count() <= max_chars {
        return joined;
    }
    let mut out = String::new();
    for word in joined.split_whitespace() {
        let needed = if out.is_empty() {
            word.chars().count()
        } else {
            out.chars().count() + 1 + word.chars().count()
        };
        if needed > max_chars {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// Detects whether neural and/or OS fallback TTS engines are currently available on this host.
#[must_use]
pub fn detect_tts_capabilities() -> TtsCapabilities {
    let cfg = tts_runtime_config();
    let neural_host = cfg
        .endpoint_url
        .as_deref()
        .and_then(|u| reqwest::Url::parse(u).ok())
        .and_then(|u| {
            let host = u.host_str()?;
            Some(match u.port() {
                Some(p) => format!("{host}:{p}"),
                None => host.to_owned(),
            })
        });
    let neural_configured = neural_host.is_some();
    let os_fallback = detect_os_tts_binary().map(ToOwned::to_owned);
    let ready = neural_configured || os_fallback.is_some();
    TtsCapabilities {
        neural_configured,
        neural_host,
        os_fallback,
        ready,
    }
}

fn detect_os_tts_binary() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        return command_exists("say").then_some("say");
    }
    if cfg!(target_os = "windows") {
        return Some("powershell-sapi");
    }
    if command_exists("espeak-ng") {
        Some("espeak-ng")
    } else if command_exists("espeak") {
        Some("espeak")
    } else {
        None
    }
}

fn command_exists(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| dir.join(bin).is_file())
}

/// Synthesizes speech audio for `raw_text`, trying the configured neural OpenAI-compatible TTS
/// endpoint first and falling back to OS built-in TTS.
pub async fn synthesize_speech(raw_text: &str) -> Result<SynthesizedClip> {
    let cfg = tts_runtime_config();
    synthesize_speech_with_config(raw_text, &cfg).await
}

/// Synthesizes speech using an explicit [`TtsRuntimeConfig`] (useful for tests).
pub async fn synthesize_speech_with_config(
    raw_text: &str,
    cfg: &TtsRuntimeConfig,
) -> Result<SynthesizedClip> {
    let spoken = sanitize_spoken_text(raw_text, MAX_SPOKEN_CHARS);
    if spoken.is_empty() {
        bail!("no speakable text to synthesize");
    }
    if let Some(url) = cfg.endpoint_url.as_deref().filter(|s| !s.trim().is_empty()) {
        match synthesize_via_openai_tts(url, cfg, &spoken).await {
            Ok(clip) => return Ok(clip),
            Err(err) => {
                warn!(error = %err, "Neural TTS failed; falling back to OS TTS");
            }
        }
    }
    synthesize_via_os_tts(&spoken).await
}

async fn synthesize_via_openai_tts(
    raw_url: &str,
    cfg: &TtsRuntimeConfig,
    spoken: &str,
) -> Result<SynthesizedClip> {
    let parsed = validate_tts_endpoint_url(raw_url)?;
    crate::install_rustls_provider();
    let client = reqwest::Client::builder()
        .timeout(NEURAL_TTS_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("failed building TTS HTTP client")?;

    let mut req = client
        .post(parsed)
        .header(CONTENT_TYPE, "application/json")
        .json(&serde_json::json!({
            "model": cfg.model,
            "input": spoken,
            "voice": cfg.voice,
            "response_format": "mp3",
        }));
    if let Some(key) = cfg
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
    {
        req = req.header(AUTHORIZATION, format!("Bearer {key}"));
    }

    let resp = req.send().await.context("neural TTS request failed")?;
    let status = resp.status();
    if !status.is_success() {
        bail!("neural TTS returned HTTP {}", status.as_u16());
    }
    let content_type = match resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_ascii_lowercase)
    {
        Some(ct) if ct.contains("wav") => "audio/wav",
        Some(ct) if ct.contains("ogg") || ct.contains("opus") => "audio/ogg",
        _ => "audio/mpeg",
    };
    let bytes = read_bounded_bytes(resp, MAX_TTS_AUDIO_BYTES)
        .await
        .context("reading neural TTS audio body")?;
    if bytes.is_empty() {
        bail!("neural TTS returned empty audio body");
    }
    Ok(SynthesizedClip {
        bytes,
        content_type,
        engine: "neural",
    })
}

async fn synthesize_via_os_tts(spoken: &str) -> Result<SynthesizedClip> {
    if cfg!(target_os = "macos") {
        return synthesize_macos_say(spoken).await;
    }
    if cfg!(target_os = "windows") {
        return synthesize_windows_sapi(spoken).await;
    }
    synthesize_linux_espeak(spoken).await
}

async fn synthesize_linux_espeak(spoken: &str) -> Result<SynthesizedClip> {
    let bin = if command_exists("espeak-ng") {
        "espeak-ng"
    } else if command_exists("espeak") {
        "espeak"
    } else {
        bail!("no local TTS engine found (install espeak-ng or configure REDSTART_TTS_URL)");
    };

    let output = tokio::time::timeout(
        OS_TTS_TIMEOUT,
        Command::new(bin).args(["--stdout", "--", spoken]).output(),
    )
    .await
    .context("OS TTS timed out")?
    .with_context(|| format!("failed spawning `{bin}`"))?;

    if !output.status.success() {
        bail!("`{bin}` exited with status {}", output.status);
    }
    if output.stdout.len() < 44 || !output.stdout.starts_with(b"RIFF") {
        bail!("`{bin}` did not produce a valid WAV stream");
    }
    if output.stdout.len() > MAX_TTS_AUDIO_BYTES {
        bail!("synthesized audio exceeded 4 MiB limit");
    }
    Ok(SynthesizedClip {
        bytes: output.stdout,
        content_type: "audio/wav",
        engine: bin,
    })
}

fn unique_tts_temp_wav() -> PathBuf {
    use std::fmt::Write as _;

    let mut rnd = [0_u8; 8];
    let _ = getrandom::fill(&mut rnd);
    let mut hex = String::with_capacity(16);
    for b in rnd {
        let _ = write!(&mut hex, "{b:02x}");
    }
    std::env::temp_dir().join(format!("redstart-tts-{}-{hex}.wav", std::process::id()))
}

async fn run_temp_wav_tts(
    mut cmd: Command,
    tmp: &PathBuf,
    engine: &'static str,
) -> Result<SynthesizedClip> {
    let res = tokio::time::timeout(OS_TTS_TIMEOUT, cmd.status()).await;
    let bytes = match res {
        Ok(Ok(status)) if status.success() => tokio::fs::read(tmp)
            .await
            .with_context(|| format!("failed reading `{engine}` WAV output")),
        Ok(Ok(status)) => Err(anyhow::anyhow!("`{engine}` exited with status {status}")),
        Ok(Err(err)) => Err(err).with_context(|| format!("failed spawning `{engine}`")),
        Err(_) => Err(anyhow::anyhow!("`{engine}` TTS timed out")),
    };
    let _ = tokio::fs::remove_file(tmp).await;
    let bytes = bytes?;
    if bytes.len() < 44 || bytes.len() > MAX_TTS_AUDIO_BYTES {
        bail!("`{engine}` produced invalid WAV output");
    }
    Ok(SynthesizedClip {
        bytes,
        content_type: "audio/wav",
        engine,
    })
}

async fn synthesize_macos_say(spoken: &str) -> Result<SynthesizedClip> {
    let tmp = unique_tts_temp_wav();
    let mut cmd = Command::new("say");
    cmd.arg("-o")
        .arg(&tmp)
        .arg("--data-format=LEI16@22050")
        .arg("--")
        .arg(spoken);
    run_temp_wav_tts(cmd, &tmp, "say").await
}

async fn synthesize_windows_sapi(spoken: &str) -> Result<SynthesizedClip> {
    let tmp = unique_tts_temp_wav();
    let script = concat!(
        "Add-Type -AssemblyName System.Speech; ",
        "$s = New-Object System.Speech.Synthesis.SpeechSynthesizer; ",
        "$s.SetOutputToWaveFile($env:REDSTART_TTS_OUT); ",
        "$s.Speak($env:REDSTART_TTS_TEXT); ",
        "$s.Dispose();"
    );
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("REDSTART_TTS_TEXT", spoken)
        .env("REDSTART_TTS_OUT", &tmp);
    run_temp_wav_tts(cmd, &tmp, "sapi").await
}
