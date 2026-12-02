//! `draftmux-server`: the headless Draftmux, serving drafts and their agents to
//! a browser. Written by the container's entrypoint and by anyone who wants the
//! web UI on their own machine.

use std::sync::Arc;

use anyhow::{Context as _, Result};
use clap::Parser;

use draftmux_server::{Server, auth, config, http};

#[derive(Parser)]
#[command(
    name = "draftmux-server",
    about = "Serve Draftmux drafts and their agents to a browser."
)]
struct Cli {
    #[command(flatten)]
    serve: config::ArgsCli,
    /// Print the ready-to-open URL, token and all, and serve anyway. Handy
    /// when the container's logs rolled past the line the server prints
    /// itself.
    #[arg(long)]
    print_url: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    // `DRAFTMUX_LOG=debug` (or `RUST_LOG`) widens it; the default is one line
    // per request-relevant event, on stderr where the app log collects it.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();
    let config = config::Config::resolve(&cli.serve, &config::Env::from_process())?;
    let listener = tokio::net::TcpListener::bind(config.bind())
        .await
        .with_context(|| format!("listening on {}", config.bind()))?;

    let data = draftmux_storage::data_dir()?;
    // Reuse the token of a server that recorded itself here before, so a
    // page someone already opened keeps working across a restart.
    let info = match auth::Info::read(&data)? {
        Some(recorded)
            if recorded.pid != std::process::id() && recorded.port == config.bind().port() =>
        {
            let mut info = recorded;
            info.pid = std::process::id();
            info.started_at = chrono::Utc::now();
            info
        }
        _ => auth::Info::new(config.bind().port(), auth::generate_token()),
    };
    info.write(&data)?;

    let url = info.url(&listener.local_addr()?.ip().to_string());
    tracing::info!(
        bind = %config.bind(),
        data = %data.display(),
        assets = %config.assets.display(),
        "draftmux-server listening"
    );
    if cli.print_url {
        println!("{url}");
    } else {
        eprintln!("draftmux-server on {url}");
    }

    let drafts = config.drafts()?;
    std::fs::create_dir_all(&drafts).with_context(|| format!("creating {}", drafts.display()))?;
    let server = Arc::new(Server::new(
        config,
        Arc::new(auth::Auth::new(info.token)),
        draftmux_storage::Store::new(drafts),
    ));
    axum::serve(listener, http::router(server.clone()))
        .with_graceful_shutdown(shutdown())
        .await
        .context("serving")?;
    Ok(())
}

/// Resolves when the process is asked to stop, so an in-flight save finishes
/// before the process goes.
async fn shutdown() {
    match tokio::signal::ctrl_c().await {
        Ok(()) => {}
        Err(err) => tracing::warn!("no interrupt signal to wait for: {err}"),
    }
}
