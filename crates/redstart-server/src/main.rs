use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use anyhow::{Context, Result};
use clap::Parser;
use redstart_server::agent_discovery::collect_configured_agent_specs;
use redstart_server::config::{PairArgs, ProbeArgs, ServerCommand, ServerConfig};
use redstart_server::env_file::{derive_web_url, read_saved_env_value, write_private_file};
use redstart_server::lsp_manager::LspManager;
use redstart_server::mdns::MdnsAdvertiser;
use redstart_server::pairing::{
    render_branded_svg_qr, render_terminal_qr, resolve_pairing_uri_with_port,
};
use redstart_server::probe::probe_agent_spec;
use redstart_server::prompt_queue_drain_guard::{
    DEFAULT_HTTP_SHUTDOWN_DRAIN_TIMEOUT, serve_with_bounded_graceful_shutdown,
    wait_for_inflight_requeues,
};
use redstart_server::registry::{AgentRegistry, AgentSpec, discover_local_agents};
use redstart_server::server::AppState;
use redstart_server::setup::run_setup;
use redstart_server::vdisplay_manager::VirtualDisplayManager;
use redstart_server::vdisplay_routes::build_router_with_runtime;
use tokio::net::TcpListener;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

fn init_runtime_env(config: &mut ServerConfig) -> Result<()> {
    config.apply_env_file_fallbacks()?;
    redstart_server::speaker_tts::set_tts_runtime_config(config.effective_tts_config());
    redstart_server::voice_bridge::set_alexa_skill_id(config.effective_alexa_skill_id());
    redstart_server::workspace_download::set_configured_read_roots(
        config.effective_allow_read_roots(),
    );
    redstart_server::agent_env::set_config_dir_from_env_file(config.env_file.as_deref());
    if let Some(epoch_path) =
        redstart_server::web_session::default_session_epoch_path(config.env_file.as_deref())
        && let Err(err) = redstart_server::web_session::init_session_epoch_store(&epoch_path)
    {
        warn!(
            error = %err,
            path = %epoch_path.display(),
            "Failed initializing persistent session revocation epoch; using ephemeral random epoch"
        );
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    redstart_server::install_rustls_provider();
    let mut config = ServerConfig::parse();

    match config.subcommand {
        Some(ServerCommand::Setup(setup_args)) => return run_setup(&setup_args),
        Some(ServerCommand::Pair(pair_args)) => return run_pair(pair_args),
        Some(ServerCommand::Discover) => {
            run_discover(config.cwd.as_ref());
            return Ok(());
        }
        Some(ServerCommand::Probe(ref probe_args)) => {
            return run_probe(probe_args, &config).await;
        }
        Some(ServerCommand::McpStdio(mcp_args)) => {
            return redstart_server::mcp_stdio::run_mcp_stdio(&mcp_args.url).await;
        }
        Some(ServerCommand::Update(update_args)) => {
            return redstart_server::self_update::run_update_cli(&update_args).await;
        }
        None => {}
    }

    redstart_server::self_update_swap::cleanup_stale_old_binary();

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    init_runtime_env(&mut config)?;

    if std::env::args().any(|a| a == "--token" || a.starts_with("--token=")) {
        warn!(
            "Passing --token on the command line exposes secrets in process listings; prefer REDSTART_TOKEN or server.env"
        );
    }

    let effective_bind = config.effective_bind();
    let effective_args = config.effective_args();
    let effective_token = config.effective_token();

    if !effective_bind.ip().is_loopback() && effective_token.is_none() {
        warn!(
            bind = %effective_bind,
            "Binding to a non-loopback address without REDSTART_TOKEN/--token exposes full agent access without authentication!"
        );
    }

    let listener = TcpListener::bind(effective_bind)
        .await
        .with_context(|| format!("failed to bind to {effective_bind}"))?;
    let bound_addr = listener.local_addr().unwrap_or(effective_bind);
    redstart_server::agent_mcp_inject::set_local_mcp_port(bound_addr.port());

    let pairing =
        init_host_pairing_and_identity(&config, effective_token.clone(), bound_addr.port());

    let auto_discover = !config.no_auto_discover;
    let specs = build_agent_specs(&config, &effective_args, auto_discover);
    let agent_ids: Vec<String> = specs.iter().map(|s| s.id.clone()).collect();
    let registry = AgentRegistry::from_specs(specs, auto_discover, config.cwd.clone());
    let state = AppState {
        registry: registry.clone(),
        token: effective_token.map(Arc::new),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: Some(pairing.clone()),
    };

    let lsp = Arc::new(LspManager::new());
    let vdisplay = VirtualDisplayManager::new(config.enable_computer_use);
    let router = build_router_with_runtime(
        state,
        config.effective_tailscale_auth_config(),
        Arc::clone(&lsp),
        Arc::clone(&vdisplay),
    );

    let mdns = if config.no_mdns {
        None
    } else {
        MdnsAdvertiser::start(&pairing, bound_addr.port())
    };

    info!(
        bind = %bound_addr,
        pair_url = %pairing.url,
        agents = ?agent_ids,
        "redstart-server listening (Web UI & WebSocket on /, /acp; WS on /ws, /acp/{{agent}}; catalog on /agents; pairing on /pair)"
    );

    serve_with_bounded_graceful_shutdown(
        listener,
        router,
        shutdown_signal(),
        DEFAULT_HTTP_SHUTDOWN_DRAIN_TIMEOUT,
    )
    .await
    .context("HTTP server error")?;

    shutdown_server_resources(mdns, &registry, &lsp, &vdisplay).await;
    Ok(())
}

fn init_host_pairing_and_identity(
    config: &ServerConfig,
    effective_token: Option<String>,
    bound_port: u16,
) -> redstart_protocol::PairingUri {
    let cwd_string = config.cwd.as_ref().map(|p| p.display().to_string());
    let host_id =
        redstart_server::host_identity::resolve_persistent_host_id(config.env_file.as_deref());
    let mut pairing = resolve_pairing_uri_with_port(
        config.effective_public_url(),
        config.effective_host_name(),
        cwd_string,
        effective_token,
        &config.public_path,
        bound_port,
    );
    pairing.host_id = Some(host_id.clone());

    let saved_web = read_saved_env_value("REDSTART_WEB_URL");
    let web_url = derive_web_url(&pairing.url, saved_web.as_deref());
    let tailnet_dns_name = redstart_server::pairing::detect_tailscale_host().map(|ts| ts.dns_name);
    let host_name = pairing
        .name
        .clone()
        .unwrap_or_else(redstart_server::host_identity::resolve_os_hostname);
    redstart_server::host_identity::set_host_identity(
        redstart_server::host_identity::HostIdentity {
            host_id,
            host_name,
            tailnet_dns_name,
            public_url: pairing.url.clone(),
            web_url,
            host_os: std::env::consts::OS.to_owned(),
            host_arch: std::env::consts::ARCH.to_owned(),
        },
    );
    pairing
}

async fn shutdown_server_resources(
    mdns: Option<MdnsAdvertiser>,
    registry: &AgentRegistry,
    lsp: &LspManager,
    vdisplay: &VirtualDisplayManager,
) {
    if let Some(advertiser) = mdns {
        advertiser.shutdown();
    }
    redstart_server::homelab::cleanup_all_tailscale_previews().await;
    vdisplay.shutdown_all().await;
    lsp.shutdown_all().await;
    registry.shutdown_all();
    wait_for_inflight_requeues(std::time::Duration::from_secs(2)).await;
}

fn build_agent_specs(
    config: &ServerConfig,
    effective_args: &[String],
    auto_discover: bool,
) -> Vec<AgentSpec> {
    let mut specs =
        collect_configured_agent_specs(config, effective_args, config.cwd.as_ref(), auto_discover);
    // Fallback when no --command was given and no ACP CLI was discovered on PATH yet.
    if specs.is_empty() {
        specs.push(AgentSpec {
            id: "agy".to_owned(),
            label: "Antigravity".to_owned(),
            command: "agy".to_owned(),
            args: vec!["acp".to_owned()],
            cwd: config.cwd.clone(),
        });
    }
    specs
}

fn run_discover(cwd: Option<&std::path::PathBuf>) {
    let found = discover_local_agents(cwd);
    if found.is_empty() {
        println!("No known ACP-capable CLIs found on PATH.");
        return;
    }
    println!("Discovered ACP-capable CLIs on this host:\n");
    for spec in &found {
        println!(
            "  {:<10} {:<14} {}",
            spec.id,
            spec.label,
            spec.command_summary()
        );
    }
    let ids: Vec<String> = found.iter().map(|s| s.id.clone()).collect();
    let wrappers = redstart_server::agent_env::detect_shell_rc_wrappers(&ids);
    if !wrappers.is_empty() {
        println!("\nNote: detected shell wrapper(s) bypassed by background services:");
        for hint in &wrappers {
            println!(
                "  • `{}` {} in {}:{} — mirror any env vars it sets in ~/.config/redstart/agent.{}.env (or agent.env)",
                hint.agent_id,
                hint.kind,
                hint.file_path.display(),
                hint.line_number,
                hint.agent_id
            );
        }
    }
    println!(
        "\n`redstart-server` auto-discovers these live by default (expose via /agents and /acp/<id>)."
    );
}

fn collect_probe_specs(
    config: &ServerConfig,
    probe_cwd: &std::path::Path,
    filter_id: Option<&str>,
) -> Vec<AgentSpec> {
    let cwd_opt = Some(probe_cwd.to_path_buf());
    let effective_args = config.effective_args();
    let mut specs = collect_configured_agent_specs(
        config,
        &effective_args,
        cwd_opt.as_ref(),
        !config.no_auto_discover,
    );
    if let Some(id) = filter_id {
        specs.retain(|s| s.id.eq_ignore_ascii_case(id));
    }
    specs
}

async fn run_probe(args: &ProbeArgs, config: &ServerConfig) -> Result<()> {
    let probe_cwd = config
        .cwd
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let specs = collect_probe_specs(config, &probe_cwd, args.agent.as_deref());
    if specs.is_empty() {
        if args.json {
            println!("[]");
        } else {
            println!("No matching installed ACP-capable CLIs found on PATH.");
        }
        return Ok(());
    }

    let timeout = std::time::Duration::from_secs(args.timeout_secs.clamp(3, 120));
    if !args.json {
        println!(
            "Probing {} installed ACP agent(s) in {} (timeout={}s, prompt={})...\n",
            specs.len(),
            probe_cwd.display(),
            timeout.as_secs(),
            args.prompt
        );
    }

    let mut reports = Vec::with_capacity(specs.len());
    let mut all_ok = true;
    for spec in &specs {
        let rep = probe_agent_spec(spec, &probe_cwd, args.prompt, timeout).await;
        if !rep.passed() {
            all_ok = false;
        }
        if !args.json {
            let status = if rep.passed() { "PASS" } else { "FAIL" };
            let usage_str = rep.usage.as_ref().map_or_else(
                || "none".to_owned(),
                |u| format!("{}/{}", u.used_tokens, u.max_tokens),
            );
            let mcp_str = match rep.mcp_http {
                Some(true) => "http",
                Some(false) => "stdio",
                None => "implicit-http",
            };
            println!(
                "  [{status}] {:<10} {:<14} init={}  new={}  mcp={}  cfg={}  cmds={}  usage={}  list={:?}  info={}",
                rep.agent_id,
                rep.label,
                rep.initialized,
                rep.new_session_ok,
                mcp_str,
                rep.config_option_count,
                rep.commands_count,
                usage_str,
                rep.list_sessions_ok,
                rep.agent_info.as_deref().unwrap_or("<none>"),
            );
            if !rep.unknown_updates.is_empty() {
                println!("         unhandled updates: {:?}", rep.unknown_updates);
            }
            if !rep.meta_keys.is_empty() {
                println!("         _meta keys: {:?}", rep.meta_keys);
            }
            for err in &rep.errors {
                println!("         error: {err}");
            }
        }
        reports.push(rep);
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&reports)?);
    }

    if !all_ok {
        anyhow::bail!("one or more ACP agents failed compatibility probe");
    }
    Ok(())
}

fn run_pair(args: PairArgs) -> Result<()> {
    let url_overridden = args.url.is_some();
    let url = args
        .url
        .or_else(|| read_saved_env_value("REDSTART_PUBLIC_URL"));
    let cwd = args.cwd.or_else(|| read_saved_env_value("REDSTART_CWD"));
    let token = args
        .token
        .or_else(|| read_saved_env_value("REDSTART_TOKEN"));
    let fallback_port = read_saved_env_value("REDSTART_BIND")
        .and_then(|raw| raw.parse::<SocketAddr>().ok())
        .map_or(9123, |addr| addr.port());
    let name = args
        .name
        .or_else(|| read_saved_env_value("REDSTART_HOST_NAME"));
    let mut pairing =
        resolve_pairing_uri_with_port(url, name, cwd, token, &args.path, fallback_port);
    pairing.host_id = Some(redstart_server::host_identity::resolve_persistent_host_id(
        None,
    ));
    let uri = pairing.to_uri_string();

    if let Some(svg_path) = args.svg {
        let svg = render_branded_svg_qr(&uri)?;
        write_private_file(&svg_path, svg.as_bytes())
            .with_context(|| format!("failed writing SVG QR to {}", svg_path.display()))?;
        println!("Wrote branded Redstart QR SVG to {}", svg_path.display());
    }

    let term_qr = render_terminal_qr(&uri)?;
    println!("\nRedstart Pairing QR ({})", pairing.url);
    println!("{term_qr}");
    println!("Pairing URI : {uri}");
    println!("Endpoint    : {}", pairing.url);
    if let Some(cwd) = &pairing.cwd {
        println!("Workspace   : {cwd}");
    }
    let saved_web = if url_overridden {
        None
    } else {
        read_saved_env_value("REDSTART_WEB_URL")
    };
    let web_url = derive_web_url(&pairing.url, saved_web.as_deref());
    println!("Web UI      : {web_url}");
    if let Some(tok) = pairing.token.as_deref() {
        let sep = if web_url.contains('?') { '&' } else { '?' };
        println!("Web Unlock  : {web_url}{sep}token={tok}");
    }
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
        () = redstart_server::prompt_queue_drain_guard::wait_for_programmatic_shutdown() => {}
    }
    redstart_server::prompt_queue_drain_guard::pause_queue_draining_for_shutdown();
    info!("Shutdown signal received; paused prompt queue draining");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collect_probe_specs_includes_explicit_agent_and_command_flags() {
        let cfg = ServerConfig::try_parse_from([
            "redstart-server",
            "--no-auto-discover",
            "--command",
            "omp",
            "--agent",
            "custom:Custom Agent=/usr/bin/custom --acp",
            "probe",
        ])
        .expect("parse probe config");
        let specs = collect_probe_specs(&cfg, std::path::Path::new("/tmp"), None);
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].id, "omp");
        assert_eq!(specs[0].label, "Oh My Pi");
        assert_eq!(specs[0].args, vec!["acp"]);
        assert_eq!(specs[1].id, "custom");
        assert_eq!(specs[1].label, "Custom Agent");

        let filtered = collect_probe_specs(&cfg, std::path::Path::new("/tmp"), Some("custom"));
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, "custom");

        for (cmd, id, expected_args) in [
            ("qwen", "qwen", vec!["--acp"]),
            ("gemini", "gemini", vec!["--acp"]),
            ("opencode", "opencode", vec!["acp"]),
            ("goose", "goose", vec!["acp"]),
        ] {
            let probe_cfg = ServerConfig::try_parse_from([
                "redstart-server",
                "--no-auto-discover",
                "--command",
                cmd,
                "probe",
            ])
            .expect("parse probe with known command");
            let probe_specs = collect_probe_specs(&probe_cfg, std::path::Path::new("/tmp"), None);
            assert_eq!(probe_specs.len(), 1);
            assert_eq!(probe_specs[0].id, id);
            assert_eq!(probe_specs[0].args, expected_args);
        }
    }
}
