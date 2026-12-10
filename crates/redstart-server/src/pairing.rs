use std::fmt::Write as _;
use std::io::Read as _;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use qrcode::{Color, EcLevel, QrCode};
use redstart_protocol::PairingUri;
use serde_json::Value;

const EMBEDDED_EMBLEM_PNG: &[u8] = include_bytes!("../../../assets/qr-emblem.png");
/// Embedded 128x128 Redstart icon PNG used for the `/pair` favicon.
pub const EMBEDDED_FAVICON_PNG: &[u8] = include_bytes!("../../../assets/icon.png");

/// Auto-detected Tailscale host identity from `tailscale status --self --peers=false --json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailscaleHost {
    pub dns_name: String,
    pub host_name: String,
}

const MAX_TAILSCALE_STATUS_BYTES: u64 = 256 * 1024;

/// Resolves the Tailscale CLI binary path across Linux, macOS, and Windows.
#[must_use]
pub fn tailscale_bin() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        if std::path::Path::new("/Applications/Tailscale.app/Contents/MacOS/Tailscale").is_file() {
            return "/Applications/Tailscale.app/Contents/MacOS/Tailscale";
        }
    }
    #[cfg(windows)]
    {
        if std::path::Path::new(r"C:\Program Files\Tailscale\tailscale.exe").is_file() {
            return r"C:\Program Files\Tailscale\tailscale.exe";
        }
    }
    "tailscale"
}

/// Builds a synchronous `std::process::Command` for the local Tailscale CLI.
///
/// Always sets `TAILSCALE_BE_CLI=1` because macOS's dual GUI/CLI binary
/// (`/Applications/Tailscale.app/Contents/MacOS/Tailscale`) checks
/// `TAILSCALE_BE_CLI`/`SHLVL`/`TERM`/`TERM_PROGRAM` and otherwise launches GUI mode
/// (printing an error and exiting 0) when spawned under `launchd`.
#[must_use]
pub fn tailscale_command() -> Command {
    let mut cmd = Command::new(tailscale_bin());
    cmd.env("TAILSCALE_BE_CLI", "1");
    cmd
}

/// Builds an asynchronous `tokio::process::Command` for the local Tailscale CLI with
/// `TAILSCALE_BE_CLI=1` forced for headless daemon/service environments (such as macOS `launchd`).
#[must_use]
pub fn tailscale_async_command() -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(tailscale_bin());
    cmd.env("TAILSCALE_BE_CLI", "1");
    cmd
}

/// Formats a bounded single-line snippet of unexpected CLI stdout for diagnostics.
#[must_use]
pub(crate) fn cli_stdout_snippet(text: &str) -> String {
    let compact: String = text
        .trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(160)
        .collect();
    if compact.is_empty() {
        "<empty>".to_owned()
    } else {
        compact
    }
}

fn is_valid_dns_name(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 253
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        && !raw.starts_with('.')
        && !raw.starts_with('-')
}

fn run_command_stdout_bounded(
    mut cmd: Command,
    timeout: Duration,
    max_bytes: u64,
) -> Option<Vec<u8>> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let stdout_pipe = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe
            .take(max_bytes.saturating_add(1))
            .read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let stdout = reader.join().ok()?;
                if u64::try_from(stdout.len()).unwrap_or(u64::MAX) > max_bytes {
                    return None;
                }
                return Some(stdout);
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Attempts to query the local Tailscale daemon for this machine's `MagicDNS` name and hostname,
/// timing out after 3 seconds so a hung `tailscaled` never stalls server startup.
#[must_use]
pub fn detect_tailscale_host() -> Option<TailscaleHost> {
    let mut cmd = tailscale_command();
    cmd.args(["status", "--self", "--peers=false", "--json"]);
    let stdout =
        run_command_stdout_bounded(cmd, Duration::from_secs(3), MAX_TAILSCALE_STATUS_BYTES)?;
    let parsed: Value = serde_json::from_slice(&stdout).ok()?;
    if parsed
        .get("BackendState")
        .and_then(Value::as_str)
        .is_some_and(|state| state != "Running")
    {
        return None;
    }
    let self_node = parsed.get("Self")?;
    let dns_name = self_node
        .get("DNSName")?
        .as_str()?
        .trim_end_matches('.')
        .to_owned();
    if !is_valid_dns_name(&dns_name) {
        return None;
    }
    let host_name = self_node
        .get("HostName")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&dns_name)
        .to_owned();
    Some(TailscaleHost {
        dns_name,
        host_name,
    })
}

/// Resolves the `PairingUri` using explicit overrides or auto-detected Tailscale `MagicDNS`.
#[must_use]
pub fn resolve_pairing_uri(
    explicit_url: Option<String>,
    explicit_name: Option<String>,
    cwd: Option<String>,
    token: Option<String>,
    path: &str,
) -> PairingUri {
    resolve_pairing_uri_with_port(explicit_url, explicit_name, cwd, token, path, 9123)
}

/// Resolves the `PairingUri` using explicit overrides or auto-detected Tailscale `MagicDNS`,
/// falling back to `ws://127.0.0.1:<fallback_port><path>` when Tailscale is unavailable.
#[must_use]
pub fn resolve_pairing_uri_with_port(
    explicit_url: Option<String>,
    explicit_name: Option<String>,
    cwd: Option<String>,
    token: Option<String>,
    path: &str,
    fallback_port: u16,
) -> PairingUri {
    let normalized_path = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };

    let detected = detect_tailscale_host();
    let url = explicit_url.unwrap_or_else(|| {
        if let Some(ts) = &detected {
            format!("wss://{}{normalized_path}", ts.dns_name)
        } else {
            format!("ws://127.0.0.1:{fallback_port}{normalized_path}")
        }
    });
    let name = explicit_name
        .or_else(|| detected.map(|ts| ts.host_name))
        .or_else(|| Some(crate::host_identity::resolve_os_hostname()));
    let clean_token = token.filter(|t| !t.trim().is_empty());

    PairingUri {
        url,
        name,
        cwd,
        token: clean_token,
        host_id: None,
    }
}

/// Renders a cross-platform Unicode half-block (`▀▄█ `) QR code at Error Correction Level `H`
/// with a 2-module quiet zone so it scans reliably in any terminal on Linux, macOS, or Windows.
pub fn render_terminal_qr(data: &str) -> Result<String> {
    let code = QrCode::with_error_correction_level(data.as_bytes(), EcLevel::H)
        .map_err(|e| anyhow!("failed to encode QR code: {e:?}"))?;
    let width = code.width();
    let quiet = 2usize;
    let total = width + quiet * 2;

    let is_dark = |x: usize, y: usize| -> bool {
        if x < quiet || y < quiet || x >= width + quiet || y >= width + quiet {
            return false;
        }
        code[(x - quiet, y - quiet)] == Color::Dark
    };

    let mut out = String::new();
    let mut y = 0usize;
    while y < total {
        for x in 0..total {
            let top = is_dark(x, y);
            let bottom = if y + 1 < total {
                is_dark(x, y + 1)
            } else {
                false
            };
            // Standard inverted-polarity rendering for dark terminal backgrounds:
            // light modules become filled bright blocks so phones scan dark-on-light cleanly.
            let ch = match (top, bottom) {
                (true, true) => ' ',
                (true, false) => '▄',
                (false, true) => '▀',
                (false, false) => '█',
            };
            out.push(ch);
        }
        out.push('\n');
        y += 2;
    }
    Ok(out)
}

/// Renders a crisp vector SVG QR code at Error Correction Level `H` with the transparent
/// Redstart bird emblem floating cleanly in the center (no box—just the bird silhouette and
/// a crisp white halo outline, covering well under EC-H's 30% error-correction budget).
pub fn render_branded_svg_qr(data: &str) -> Result<String> {
    let code = QrCode::with_error_correction_level(data.as_bytes(), EcLevel::H)
        .map_err(|e| anyhow!("failed to encode SVG QR code: {e:?}"))?;
    let modules = code.width();
    let quiet = 4usize;
    let total = modules + quiet * 2;

    let mut svg = String::with_capacity(24 * 1024);
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {total} {total}" width="320" height="320" role="img" aria-label="Redstart pairing QR code">"#
    );
    let _ = write!(
        svg,
        r##"<rect width="{total}" height="{total}" rx="2" fill="#F8FAFC"/>"##
    );

    svg.push_str(r##"<path fill="#0F172A" d=""##);
    for y in 0..modules {
        for x in 0..modules {
            if code[(x, y)] != Color::Dark {
                continue;
            }
            let gx = x + quiet;
            let gy = y + quiet;
            let _ = write!(svg, "M{gx},{gy}h1v1h-1z");
        }
    }
    svg.push_str(r#""/>"#);

    let emblem_b64 = BASE64_STANDARD.encode(EMBEDDED_EMBLEM_PNG);
    #[allow(clippy::cast_precision_loss)]
    let img_size = (modules as f64) * 0.36;
    #[allow(clippy::cast_precision_loss)]
    let img_pos = ((total as f64) - img_size) / 2.0;

    let _ = write!(
        svg,
        r#"<image x="{img_pos:.2}" y="{img_pos:.2}" width="{img_size:.2}" height="{img_size:.2}" href="data:image/png;base64,{emblem_b64}" preserveAspectRatio="xMidYMid meet"/>"#
    );
    svg.push_str("</svg>");
    Ok(svg)
}

/// Renders the built-in `/pair` HTML page showing the branded SVG QR code and connection info.
pub fn render_pair_html(pairing: &PairingUri) -> Result<String> {
    let uri = pairing.to_uri_string();
    let svg = render_branded_svg_qr(&uri)?;
    let host_label = pairing.name.as_deref().unwrap_or("Redstart Server");
    let escaped_host = html_escape(host_label);
    let escaped_endpoint = html_escape(&pairing.url);
    let escaped_pairing_uri = html_escape(&uri);
    let escaped_cwd = html_escape(pairing.cwd.as_deref().unwrap_or("(default)"));
    let favicon_b64 = BASE64_STANDARD.encode(EMBEDDED_FAVICON_PNG);

    Ok(format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <link rel="icon" type="image/png" href="data:image/png;base64,{favicon_b64}" />
  <title>Pair Redstart — {escaped_host}</title>
  <style>
    :root {{ color-scheme: dark; }}
    body {{
      margin: 0; min-height: 100vh; display: grid; place-items: center;
      background: #0F172A; color: #F1F5F9;
      font-family: system-ui, -apple-system, Segoe UI, Roboto, sans-serif;
    }}
    main {{
      max-width: 420px; width: calc(100% - 2rem); padding: 1.75rem;
      background: #1E293B; border-radius: 16px;
      box-shadow: 0 20px 50px rgba(0,0,0,0.45); text-align: center;
    }}
    h1 {{ margin: 0 0 0.25rem; font-size: 1.4rem; color: #F8FAFC; }}
    p.sub {{ margin: 0 0 1.25rem; color: #94A3B8; font-size: 0.92rem; }}
    .qr {{ display: inline-block; padding: 12px; background: #F8FAFC; border-radius: 12px; }}
    .qr svg {{ display: block; width: 280px; height: 280px; }}
    .meta {{ margin-top: 1.25rem; text-align: left; font-size: 0.85rem; color: #CBD5E1; }}
    .meta code {{
      display: block; margin-top: 0.25rem; padding: 0.5rem 0.65rem;
      background: #0F172A; border-radius: 8px; overflow-x: auto;
      color: #F28B50; font-size: 0.8rem;
    }}
  </style>
</head>
<body>
  <main>
    <h1>Pair with {escaped_host}</h1>
    <p class="sub">Open <strong>Redstart</strong> on Android and scan this QR code.</p>
    <div class="qr">{svg}</div>
    <div class="meta">
      <div>WebSocket Endpoint<code>{escaped_endpoint}</code></div>
      <div style="margin-top:0.75rem">Workspace<code>{escaped_cwd}</code></div>
      <div style="margin-top:0.75rem">Pairing URI<code>{escaped_pairing_uri}</code></div>
    </div>
  </main>
</body>
</html>
"#
    ))
}

fn html_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_terminal_and_branded_svg_qr() {
        let uri = PairingUri {
            url: "wss://my-host.tail12345.ts.net/acp".to_owned(),
            name: Some("my-host".to_owned()),
            cwd: Some("/home/dev/repos".to_owned()),
            token: None,
            host_id: Some("rs-host-123".to_owned()),
        };
        let encoded = uri.to_uri_string();

        let term = render_terminal_qr(&encoded).expect("terminal qr");
        assert!(term.contains('█'));
        assert!(term.lines().count() > 10);

        let svg = render_branded_svg_qr(&encoded).expect("svg qr");
        assert!(svg.starts_with("<svg"));
        assert!(svg.contains("data:image/png;base64,"));
        assert!(svg.ends_with("</svg>"));

        let html = render_pair_html(&uri).expect("pair html");
        assert!(html.contains("Pair with my-host"));
        assert!(html.contains("wss://my-host.tail12345.ts.net/acp"));
    }

    #[cfg(unix)]
    #[test]
    fn drains_large_stdout_without_pipe_deadlock_and_enforces_bounds() {
        // Emit 128 KiB (> Linux 64 KiB pipe buffer) to verify concurrent draining never deadlocks.
        let mut big_cmd = Command::new("sh");
        big_cmd.args([
            "-c",
            "dd if=/dev/zero bs=1024 count=128 2>/dev/null | tr '\\0' 'a'",
        ]);
        let out = run_command_stdout_bounded(big_cmd, Duration::from_secs(3), 256 * 1024)
            .expect("128 KiB stdout should drain without deadlock");
        assert_eq!(out.len(), 128 * 1024);

        // Output exceeding max_bytes is rejected rather than returned truncated.
        let mut over_cmd = Command::new("sh");
        over_cmd.args([
            "-c",
            "dd if=/dev/zero bs=1024 count=64 2>/dev/null | tr '\\0' 'b'",
        ]);
        assert!(run_command_stdout_bounded(over_cmd, Duration::from_secs(3), 1024).is_none());

        // Hung command is killed promptly at the timeout deadline.
        let mut hang_cmd = Command::new("sleep");
        hang_cmd.arg("10");
        let start = Instant::now();
        assert!(run_command_stdout_bounded(hang_cmd, Duration::from_millis(150), 1024).is_none());
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn tailscale_commands_force_cli_mode_env() {
        let sync_cmd = tailscale_command();
        assert!(
            sync_cmd
                .get_envs()
                .any(|(k, v)| k == "TAILSCALE_BE_CLI" && v == Some(std::ffi::OsStr::new("1"))),
            "sync tailscale_command must set TAILSCALE_BE_CLI=1 for macOS launchd"
        );
        let async_cmd = tailscale_async_command();
        assert!(
            async_cmd
                .as_std()
                .get_envs()
                .any(|(k, v)| k == "TAILSCALE_BE_CLI" && v == Some(std::ffi::OsStr::new("1"))),
            "async tailscale_async_command must set TAILSCALE_BE_CLI=1 for macOS launchd"
        );
    }
}
