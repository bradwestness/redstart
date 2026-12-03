use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use anyhow::{Context, Result};
use clap::Parser;
use redstart_server::config::{PairArgs, ServerCommand, ServerConfig};
use redstart_server::mdns::MdnsAdvertiser;
use redstart_server::pairing::{render_branded_svg_qr, render_terminal_qr, resolve_pairing_uri};
use redstart_server::registry::{AgentRegistry, AgentSpec, discover_local_agents};
use redstart_server::server::{AppState, build_router};
use tokio::net::TcpListener;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    let config = ServerConfig::parse();

    match config.subcommand {
        Some(ServerCommand::Pair(pair_args)) => return run_pair(pair_args),
        Some(ServerCommand::Discover) => {
            run_discover(config.cwd.as_ref());
            return Ok(());
        }
        None => {}
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let effective_args = config.effective_args();
    let cwd_string = config.cwd.as_ref().map(|p| p.display().to_string());
    let pairing = resolve_pairing_uri(
        None,
        None,
        cwd_string,
        config.token.clone(),
        &config.public_path,
    );

    let auto_discover = !config.no_auto_discover;
    let specs = build_agent_specs(&config, &effective_args, auto_discover);
    let agent_ids: Vec<String> = specs.iter().map(|s| s.id.clone()).collect();
    let registry = AgentRegistry::from_specs(specs, auto_discover, config.cwd.clone());
    let state = AppState {
        registry: registry.clone(),
        token: config.token.map(Arc::new),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: Some(pairing.clone()),
    };

    let router = build_router(state);
    let listener = TcpListener::bind(config.bind)
        .await
        .with_context(|| format!("failed to bind to {}", config.bind))?;

    let mdns = MdnsAdvertiser::start(&pairing, config.bind.port());

    info!(
        bind = %config.bind,
        pair_url = %pairing.url,
        agents = ?agent_ids,
        "redstart-server listening (Web UI & WebSocket on /, /acp; WS on /ws, /acp/{{agent}}; catalog on /agents; pairing on /pair)"
    );

    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("HTTP server error")?;

    if let Some(advertiser) = mdns {
        advertiser.shutdown();
    }
    registry.shutdown_all();
    Ok(())
}

fn build_agent_specs(
    config: &ServerConfig,
    effective_args: &[String],
    auto_discover: bool,
) -> Vec<AgentSpec> {
    let mut specs = Vec::new();

    // Primary agent from --command / trailing args
    let primary_id = std::path::Path::new(&config.command)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("agent")
        .to_ascii_lowercase();
    let primary_label = match primary_id.as_str() {
        "agy" => "Antigravity".to_owned(),
        "qwen" => "Qwen Code".to_owned(),
        "claude-code-acp" => "Claude Code".to_owned(),
        "codex-acp" => "Codex".to_owned(),
        "gemini" => "Gemini CLI".to_owned(),
        "opencode" => "OpenCode".to_owned(),
        "goose" => "Goose".to_owned(),
        other => other.to_owned(),
    };
    specs.push(AgentSpec {
        id: primary_id,
        label: primary_label,
        command: config.command.clone(),
        args: effective_args.to_vec(),
        cwd: config.cwd.clone(),
    });

    // Explicit --agent specs
    for raw in &config.agents {
        if let Some(spec) = AgentSpec::parse_cli(raw, config.cwd.clone()) {
            if !specs.iter().any(|existing| existing.id == spec.id) {
                specs.push(spec);
            }
        } else {
            warn!(spec = %raw, "Ignoring invalid --agent specification (expected id=cmd args...)");
        }
    }

    // Live auto-discovery of installed ACP CLIs on this machine
    if auto_discover {
        for discovered in discover_local_agents(config.cwd.as_ref()) {
            if !specs.iter().any(|existing| existing.id == discovered.id) {
                specs.push(discovered);
            }
        }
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
    println!(
        "\n`redstart-server` auto-discovers these live by default (expose via /agents and /acp/<id>)."
    );
}

fn run_pair(args: PairArgs) -> Result<()> {
    let pairing = resolve_pairing_uri(args.url, args.name, args.cwd, args.token, &args.path);
    let uri = pairing.to_uri_string();

    if let Some(svg_path) = args.svg {
        let svg = render_branded_svg_qr(&uri)?;
        std::fs::write(&svg_path, svg)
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
    }
    info!("Shutdown signal received");
}
