use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use anyhow::{Context, Result};
use clap::Parser;
use redstart_bridge::agent::AgentHandle;
use redstart_bridge::config::{BridgeCommand, BridgeConfig, PairArgs};
use redstart_bridge::pairing::{render_branded_svg_qr, render_terminal_qr, resolve_pairing_uri};
use redstart_bridge::server::{AppState, build_router};
use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    let config = BridgeConfig::parse();

    if let Some(BridgeCommand::Pair(pair_args)) = config.subcommand {
        return run_pair(pair_args);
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

    let agent = AgentHandle::spawn(config.command.clone(), effective_args, config.cwd.clone());
    let state = AppState {
        agent: agent.clone(),
        token: config.token.map(Arc::new),
        connected_clients: Arc::new(AtomicUsize::new(0)),
        pairing: Some(pairing.clone()),
    };

    let router = build_router(state);
    let listener = TcpListener::bind(config.bind)
        .await
        .with_context(|| format!("failed to bind to {}", config.bind))?;

    info!(
        bind = %config.bind,
        pair_url = %pairing.url,
        "redstart-bridge listening (WebSocket on /, /ws, /acp; pairing page on /pair; health on /healthz)"
    );

    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("HTTP server error")?;

    agent.shutdown();
    Ok(())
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
