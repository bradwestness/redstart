use std::path::Path;
use std::process::Command;

use anyhow::Result;
use clap::ValueEnum;

use crate::env_file::read_env_value_from;
use crate::pairing::{detect_tailscale_host, tailscale_bin};
use crate::setup::{SetupArgs, prompt_menu_choice, prompt_yes_no};

/// Tailscale Serve exposure mode selectable via `--tailscale-mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TailscaleMode {
    /// Dedicated HTTPS port on your tailnet (e.g. `https://<host>.ts.net:8444/`).
    Port,
    /// Sub-path `/acp` on HTTPS port 443 (`https://<host>.ts.net/acp/ui`).
    Subpath,
    /// Skip Tailscale Serve and keep Redstart bound to localhost only.
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PreviousTailscaleRoute {
    Port(u16),
    Subpath,
    None,
}

pub(crate) fn parse_previous_tailscale_route(
    saved_public_url: Option<&str>,
) -> PreviousTailscaleRoute {
    let Some(url) = saved_public_url else {
        return PreviousTailscaleRoute::None;
    };
    let Some(rest) = url.strip_prefix("wss://") else {
        return PreviousTailscaleRoute::None;
    };
    let (authority, path) = rest
        .find('/')
        .map_or((rest, ""), |idx| (&rest[..idx], &rest[idx..]));
    if let Some((_, port_str)) = authority.rsplit_once(':')
        && let Ok(p) = port_str.parse::<u16>()
        && p > 0
    {
        return PreviousTailscaleRoute::Port(p);
    }
    if path.trim_end_matches('/') == "/acp" {
        return PreviousTailscaleRoute::Subpath;
    }
    PreviousTailscaleRoute::None
}

fn print_tailscale_failure_hints(stderr: &str) {
    let trimmed = stderr.trim();
    if !trimmed.is_empty() {
        println!("   tailscale serve error: {trimmed}");
    }
    println!("   Troubleshooting:");
    println!(
        "     • Enable MagicDNS & HTTPS Certificates at https://login.tailscale.com/admin/dns"
    );
    if cfg!(target_os = "linux") {
        println!(
            "     • On Linux, allow non-root serve once with: sudo tailscale set --operator=\"$USER\""
        );
    }
}

fn maybe_cleanup_previous_route(
    ts: &str,
    previous: &PreviousTailscaleRoute,
    next: &PreviousTailscaleRoute,
    non_interactive: bool,
) -> Result<()> {
    if previous == next || *previous == PreviousTailscaleRoute::None {
        return Ok(());
    }
    let (label, args): (String, Vec<String>) = match previous {
        PreviousTailscaleRoute::Port(old_port) => (
            format!("old Tailscale Serve HTTPS port {old_port}"),
            vec![
                "serve".to_owned(),
                format!("--https={old_port}"),
                "off".to_owned(),
            ],
        ),
        PreviousTailscaleRoute::Subpath => (
            "old Tailscale Serve /acp route".to_owned(),
            vec![
                "serve".to_owned(),
                "--set-path".to_owned(),
                "/acp".to_owned(),
                "off".to_owned(),
            ],
        ),
        PreviousTailscaleRoute::None => return Ok(()),
    };
    if prompt_yes_no(&format!("   Remove {label}?"), true, non_interactive)? {
        let ok = Command::new(ts)
            .args(&args)
            .output()
            .is_ok_and(|o| o.status.success());
        if ok {
            println!("   Removed {label}.");
        } else {
            println!("   Tip: run `tailscale {}` to remove it.", args.join(" "));
        }
    }
    Ok(())
}

fn run_tailscale_serve(
    ts: &str,
    serve_args: &[&str],
    previous_route: &PreviousTailscaleRoute,
    next_route: &PreviousTailscaleRoute,
    non_interactive: bool,
) -> Result<bool> {
    match Command::new(ts).args(serve_args).output() {
        Ok(o) if o.status.success() => {
            maybe_cleanup_previous_route(ts, previous_route, next_route, non_interactive)?;
            println!("   Configured `tailscale {}`.\n", serve_args.join(" "));
            Ok(true)
        }
        Ok(o) => {
            print_tailscale_failure_hints(&String::from_utf8_lossy(&o.stderr));
            println!("   Run manually: tailscale {}\n", serve_args.join(" "));
            Ok(false)
        }
        Err(err) => {
            println!("   Could not invoke tailscale: {err}");
            println!("   Run manually: tailscale {}\n", serve_args.join(" "));
            Ok(false)
        }
    }
}

/// Interactive/CLI Tailscale Serve configurator returning `(public_ws_url, public_web_url)`.
pub(crate) fn configure_tailscale(
    args: &SetupArgs,
    port: u16,
    env_path: &Path,
) -> Result<(String, String)> {
    let local_ws = format!("ws://127.0.0.1:{port}/acp");
    let local_web = format!("http://127.0.0.1:{port}/");

    let saved_public = read_env_value_from(env_path, "REDSTART_PUBLIC_URL");
    let previous_route = parse_previous_tailscale_route(saved_public.as_deref());
    let default_https_port = args.https_port.unwrap_or(match previous_route {
        PreviousTailscaleRoute::Port(p) => p,
        _ => 8444,
    });

    if args.no_tailscale || args.tailscale_mode == Some(TailscaleMode::None) {
        if previous_route != PreviousTailscaleRoute::None {
            maybe_cleanup_previous_route(
                tailscale_bin(),
                &previous_route,
                &PreviousTailscaleRoute::None,
                args.non_interactive,
            )?;
        }
        println!("4. Skipped Tailscale Serve (localhost only: 127.0.0.1:{port}).\n");
        return Ok((local_ws, local_web));
    }

    let Some(ts_host) = detect_tailscale_host() else {
        println!("4. Tailscale CLI not logged in or not found; skipping HTTPS serve setup.\n");
        return Ok((local_ws, local_web));
    };
    let dns = ts_host.dns_name;

    let default_choice = match args.tailscale_mode {
        Some(TailscaleMode::Port) => "1",
        Some(TailscaleMode::Subpath) => "2",
        Some(TailscaleMode::None) => "3",
        None => match previous_route {
            PreviousTailscaleRoute::Subpath => "2",
            _ => "1",
        },
    };

    let choice = if args.tailscale_mode.is_some() {
        default_choice.to_owned()
    } else {
        println!("4. Tailscale detected: {dns}");
        println!("   Choose how to expose Redstart privately on your tailnet:");
        println!(
            "     1) Dedicated HTTPS port {default_https_port} (Recommended — https://{dns}:{default_https_port}/)"
        );
        println!("     2) Sub-path /acp on port 443 (https://{dns}/acp/ui)");
        println!("     3) Skip (localhost only)");
        prompt_menu_choice(default_choice, args.non_interactive)?
    };

    let target = format!("http://127.0.0.1:{port}");
    let ts = tailscale_bin();

    match choice.as_str() {
        "1" => {
            let flag = format!("--https={default_https_port}");
            if run_tailscale_serve(
                ts,
                &["serve", "--bg", &flag, &target],
                &previous_route,
                &PreviousTailscaleRoute::Port(default_https_port),
                args.non_interactive,
            )? {
                Ok((
                    format!("wss://{dns}:{default_https_port}/acp"),
                    format!("https://{dns}:{default_https_port}/"),
                ))
            } else {
                Ok((local_ws, local_web))
            }
        }
        "2" => {
            if run_tailscale_serve(
                ts,
                &["serve", "--bg", "--set-path", "/acp", &target],
                &previous_route,
                &PreviousTailscaleRoute::Subpath,
                args.non_interactive,
            )? {
                Ok((format!("wss://{dns}/acp"), format!("https://{dns}/acp/ui")))
            } else {
                Ok((local_ws, local_web))
            }
        }
        _ => {
            maybe_cleanup_previous_route(
                ts,
                &previous_route,
                &PreviousTailscaleRoute::None,
                args.non_interactive,
            )?;
            println!("   Skipped Tailscale Serve (bound to 127.0.0.1:{port}).\n");
            Ok((local_ws, local_web))
        }
    }
}

/// Prints an optional Tailscale ACL `grants` snippet for zero-token mesh & sandbox scoping.
pub(crate) fn print_tailscale_acl_hint(mode: &str) {
    if mode == "off" {
        return;
    }
    println!("Tailscale Identity & Auto-Mesh (REDSTART_TAILSCALE_AUTH={mode}):");
    println!("  Same-tailnet owner devices and sibling Redstart hosts can authenticate without");
    println!("  copying static bearer tokens. Optional Tailscale ACL grants for tagged hosts:");
    println!("    \"grants\": [");
    println!(
        "      {{\"src\": [\"tag:redstart\"], \"dst\": [\"tag:redstart\"], \"app\": {{\"westness.cc/cap/redstart\": [{{\"role\": \"host\"}}]}}}},"
    );
    println!(
        "      {{\"src\": [\"tag:redstart-sandbox\"], \"dst\": [\"tag:redstart\"], \"app\": {{\"westness.cc/cap/redstart\": [{{\"role\": \"sandbox\"}}]}}}}"
    );
    println!("    ]\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_previous_tailscale_routes() {
        assert_eq!(
            parse_previous_tailscale_route(Some("wss://box.ts.net:8444/acp")),
            PreviousTailscaleRoute::Port(8444)
        );
        assert_eq!(
            parse_previous_tailscale_route(Some("wss://box.ts.net/acp")),
            PreviousTailscaleRoute::Subpath
        );
        assert_eq!(
            parse_previous_tailscale_route(Some("ws://127.0.0.1:9123/acp")),
            PreviousTailscaleRoute::None
        );
    }
}
