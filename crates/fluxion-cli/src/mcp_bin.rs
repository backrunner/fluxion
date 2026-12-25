use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;
use fluxion_cli::{client::BackendClient, daemon_runtime, mcp};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(
    name = "fluxion-mcp",
    about = "Fluxion high-speed multi-threaded download MCP server"
)]
struct McpBinCli {
    #[arg(long, env = "FLUXION_SOCKET", value_name = "PATH")]
    socket: Option<PathBuf>,
    #[arg(long, env = "FLUXION_DATA_DIR", value_name = "DIR")]
    data_dir: Option<PathBuf>,
    #[arg(long, env = "FLUXION_PID", value_name = "PATH")]
    pid_file: Option<PathBuf>,
    #[arg(long)]
    no_autostart: bool,
    #[arg(long = "__run-daemon", hide = true)]
    run_daemon: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = McpBinCli::parse();
    if args.run_daemon {
        return daemon_runtime::run().await;
    }
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .try_init();
    let client = BackendClient::new(
        args.socket,
        args.data_dir,
        args.pid_file,
        !args.no_autostart,
    );
    mcp::serve_stdio(client).await
}
