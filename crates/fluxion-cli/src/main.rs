use std::{path::PathBuf, time::Duration, time::Instant};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use clap::{Args, Parser, Subcommand, ValueEnum};
use fluxion_cli::{
    client::{
        BackendClient, DownloadOutcome, DownloadSpec, MIN_SPLIT_SIZE_FLOOR, WaitOptions,
        parse_header_strings, pid_is_alive, read_pid, start_and_maybe_wait,
        wait_for_socket_removal, wait_for_task,
    },
    ipc::{IpcParams, IpcRequest, IpcResponse, SettingsPatch, request},
    mcp,
};
use fluxion_core::{
    AntiLeechConfig, BtSource, BtTaskConfig, CreateTaskInput, DownloadKind, FtpTaskConfig,
    HeaderPair, HttpMethod, HttpTaskConfig, IpFilterConfig, ProxyPolicy, SettingsSnapshot,
    SftpTaskConfig, TaskCredentials, TaskDetail, TaskFilter, TaskKind, TaskRateLimit, TaskState,
    TaskSummary,
};
use serde::Serialize;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
};
use tracing_subscriber::EnvFilter;
use url::Url;
use uuid::Uuid;

#[derive(Parser)]
#[command(
    name = "fluxion",
    about = "Fluxion high-speed multi-protocol download CLI, daemon, and MCP server"
)]
struct Cli {
    #[arg(long, env = "FLUXION_SOCKET", global = true, value_name = "PATH")]
    socket: Option<PathBuf>,
    #[arg(long, env = "FLUXION_DATA_DIR", global = true, value_name = "DIR")]
    data_dir: Option<PathBuf>,
    #[arg(long, env = "FLUXION_PID", global = true, value_name = "PATH")]
    pid_file: Option<PathBuf>,
    /// Do not automatically start fluxiond if neither Fluxion.app nor fluxiond is running.
    #[arg(long, global = true)]
    no_autostart: bool,
    #[command(subcommand)]
    command: CommandGroup,
}

#[derive(Subcommand)]
enum CommandGroup {
    /// Download a file at high speed using multi-threaded segmented connections.
    Download(Box<DownloadCommand>),
    /// Run or configure the Fluxion Model Context Protocol (MCP) server for AI agents.
    Mcp(McpCommand),
    Daemon(DaemonCommand),
    Task(Box<TaskCommand>),
    Settings(SettingsCommand),
    Events(EventsCommand),
    Diagnostics(DiagnosticsCommand),
    #[command(name = "__run-daemon", hide = true)]
    RunDaemon,
}

#[derive(Args)]
struct DownloadCommand {
    /// Source URL (https://, http://, ftp://, sftp://, magnet:?) or absolute .torrent path.
    source: String,
    /// Destination directory (defaults to current working directory).
    #[arg(short = 'd', long)]
    save_dir: Option<PathBuf>,
    /// Optional output filename (auto-detected from Content-Disposition or URL if omitted).
    #[arg(short = 'o', long)]
    file_name: Option<String>,
    /// Concurrent connections (HTTP: 1..128, default 16; BitTorrent peers: 1..512, default 128).
    #[arg(short = 'x', long)]
    max_connections: Option<u32>,
    /// Minimum segment split size in bytes (default 1048576 = 1 MiB, floor 65536 = 64 KiB).
    #[arg(long)]
    min_split_size: Option<u64>,
    /// Custom HTTP request header in 'Name: value' format (repeatable; sensitive headers isolated in Keychain).
    #[arg(short = 'H', long = "header")]
    headers: Vec<String>,
    /// Optional FTP/SFTP username.
    #[arg(long)]
    username: Option<String>,
    /// Optional FTP/SFTP password.
    #[arg(long)]
    password: Option<String>,
    /// Optional SFTP SSH private key path.
    #[arg(long)]
    private_key_path: Option<PathBuf>,
    /// Optional SFTP SSH private key passphrase.
    #[arg(long)]
    private_key_passphrase: Option<String>,
    /// Per-task download rate limit in bytes/sec (omit for unlimited maximum speed).
    #[arg(long)]
    download_limit: Option<u64>,
    /// Per-task upload rate limit in bytes/sec.
    #[arg(long)]
    upload_limit: Option<u64>,
    /// Proxy routing policy: use_global, system, direct, or proxy URL (http://... / socks5://...).
    #[arg(long)]
    proxy: Option<String>,
    /// Expected 64-character hex SHA-256 digest to verify upon completion.
    #[arg(long)]
    sha256: Option<String>,
    /// Compute and report the completed file's SHA-256 digest.
    #[arg(long)]
    compute_sha256: bool,
    /// Start the download in the background and return immediately without waiting.
    #[arg(long)]
    detach: bool,
    /// Maximum seconds to wait before returning live progress (the transfer continues in Fluxion).
    #[arg(long)]
    timeout_secs: Option<u64>,
    /// Emit machine-readable JSON output for scripts and AI agents.
    #[arg(long)]
    json: bool,
}

#[derive(Args, Default)]
struct McpCommand {
    #[command(subcommand)]
    command: Option<McpSubcommand>,
}

#[derive(Subcommand)]
enum McpSubcommand {
    /// Start the Fluxion MCP server over stdio (default when no subcommand is given).
    Serve,
    /// Print ready-to-paste `mcpServers` JSON configuration for AI agent tools.
    Config,
    /// Install Fluxion MCP configuration into a local agent client config file.
    Install {
        #[arg(long, value_enum, default_value_t = AgentClientTarget::Antigravity)]
        client: AgentClientTarget,
        /// Print the merged configuration without writing to disk.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum)]
#[clap(rename_all = "kebab-case")]
enum AgentClientTarget {
    Antigravity,
    ClaudeDesktop,
    Cursor,
    Windsurf,
    Gemini,
}

#[derive(Args)]
struct DaemonCommand {
    #[command(subcommand)]
    command: DaemonSubcommand,
}

#[derive(Subcommand)]
enum DaemonSubcommand {
    Start,
    Stop,
    Status,
}

#[derive(Args)]
struct TaskCommand {
    #[command(subcommand)]
    command: TaskSubcommand,
}

#[derive(Subcommand)]
enum TaskSubcommand {
    Add(Box<AddTaskCommand>),
    List {
        #[arg(long = "state")]
        states: Vec<CliTaskState>,
        #[arg(long = "kind")]
        kinds: Vec<CliDownloadKind>,
    },
    Get {
        task_id: Uuid,
    },
    Wait {
        task_id: Uuid,
        #[arg(long)]
        timeout_secs: Option<u64>,
        #[arg(long)]
        sha256: Option<String>,
        #[arg(long)]
        compute_sha256: bool,
        #[arg(long)]
        json: bool,
    },
    Start {
        task_id: Uuid,
    },
    Resume {
        task_id: Uuid,
    },
    Pause {
        task_id: Uuid,
    },
    Stop {
        task_id: Uuid,
    },
    Delete {
        task_id: Uuid,
        #[arg(long)]
        delete_files: bool,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum)]
#[clap(rename_all = "kebab-case")]
enum CliTaskState {
    Queued,
    Resolving,
    Downloading,
    Paused,
    Stopped,
    Completed,
    Seeding,
    Failed,
    Verifying,
}

impl From<CliTaskState> for TaskState {
    fn from(value: CliTaskState) -> Self {
        match value {
            CliTaskState::Queued => TaskState::Queued,
            CliTaskState::Resolving => TaskState::Resolving,
            CliTaskState::Downloading => TaskState::Downloading,
            CliTaskState::Paused => TaskState::Paused,
            CliTaskState::Stopped => TaskState::Stopped,
            CliTaskState::Completed => TaskState::Completed,
            CliTaskState::Seeding => TaskState::Seeding,
            CliTaskState::Failed => TaskState::Failed,
            CliTaskState::Verifying => TaskState::Verifying,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
#[clap(rename_all = "kebab-case")]
enum CliDownloadKind {
    Http,
    Bt,
    Ftp,
    Sftp,
}

impl From<CliDownloadKind> for DownloadKind {
    fn from(value: CliDownloadKind) -> Self {
        match value {
            CliDownloadKind::Http => DownloadKind::Http,
            CliDownloadKind::Bt => DownloadKind::Bt,
            CliDownloadKind::Ftp => DownloadKind::Ftp,
            CliDownloadKind::Sftp => DownloadKind::Sftp,
        }
    }
}

#[derive(Args)]
struct AddTaskCommand {
    #[command(subcommand)]
    protocol: AddProtocol,
}

#[derive(Subcommand)]
enum AddProtocol {
    Http(HttpAddTask),
    Ftp(FtpAddTask),
    Sftp(SftpAddTask),
    Torrent(TorrentAddTask),
    Magnet(MagnetAddTask),
}

#[derive(Args, Clone)]
struct CommonAddArgs {
    #[arg(long)]
    save_dir: PathBuf,
    #[arg(long)]
    file_name: Option<String>,
    #[arg(long)]
    download_limit: Option<u64>,
    #[arg(long)]
    upload_limit: Option<u64>,
}

#[derive(Args)]
struct HttpAddTask {
    url: Url,
    #[command(flatten)]
    common: CommonAddArgs,
    #[arg(long)]
    max_connections: Option<u16>,
    #[arg(long)]
    min_split_size: Option<u64>,
    #[arg(long = "header")]
    headers: Vec<String>,
}

#[derive(Args)]
struct FtpAddTask {
    url: Url,
    #[command(flatten)]
    common: CommonAddArgs,
    #[arg(long)]
    username: Option<String>,
    #[arg(long)]
    password: Option<String>,
    /// Use active FTP mode (passive mode is the default).
    #[arg(long = "active")]
    active: bool,
    #[arg(long)]
    ftps: bool,
}

#[derive(Args)]
struct SftpAddTask {
    url: Url,
    #[command(flatten)]
    common: CommonAddArgs,
    #[arg(long)]
    username: Option<String>,
    #[arg(long)]
    password: Option<String>,
    #[arg(long)]
    private_key_path: Option<PathBuf>,
    #[arg(long)]
    private_key_passphrase: Option<String>,
}

#[derive(Args)]
struct TorrentAddTask {
    #[arg(long)]
    file: PathBuf,
    #[command(flatten)]
    common: CommonAddArgs,
    #[arg(long = "selected-file")]
    selected_files: Vec<u32>,
    #[arg(long = "tracker")]
    trackers: Vec<Url>,
    #[arg(long)]
    max_connections: Option<u32>,
    #[arg(long)]
    share_ratio_limit: Option<f64>,
    #[arg(long)]
    no_seeding: bool,
}

#[derive(Args)]
struct MagnetAddTask {
    magnet: String,
    #[command(flatten)]
    common: CommonAddArgs,
    #[arg(long = "selected-file")]
    selected_files: Vec<u32>,
    #[arg(long = "tracker")]
    trackers: Vec<Url>,
    #[arg(long)]
    max_connections: Option<u32>,
    #[arg(long)]
    share_ratio_limit: Option<f64>,
    #[arg(long)]
    no_seeding: bool,
}

#[derive(Args)]
struct SettingsCommand {
    #[command(subcommand)]
    command: SettingsSubcommand,
}

#[derive(Subcommand)]
enum SettingsSubcommand {
    Get,
    Set {
        #[arg(long)]
        download_limit: Option<u64>,
        #[arg(long)]
        clear_download_limit: bool,
        #[arg(long)]
        upload_limit: Option<u64>,
        #[arg(long)]
        clear_upload_limit: bool,
        #[arg(long)]
        use_system_proxy: Option<bool>,
    },
}

#[derive(Args)]
struct EventsCommand {
    #[command(subcommand)]
    command: EventsSubcommand,
}

#[derive(Subcommand)]
enum EventsSubcommand {
    Watch {
        #[arg(long)]
        raw: bool,
    },
}

#[derive(Args)]
struct DiagnosticsCommand {
    #[command(subcommand)]
    command: DiagnosticsSubcommand,
}

#[derive(Subcommand)]
enum DiagnosticsSubcommand {
    Export {
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
}

#[derive(Debug, Serialize)]
struct DiagnosticExport {
    schema_version: u8,
    generated_at: DateTime<Utc>,
    settings: SettingsSnapshot,
    tasks: Vec<TaskSummary>,
    task_details: Vec<TaskDetail>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let client = BackendClient::new(
        cli.socket.clone(),
        cli.data_dir.clone(),
        cli.pid_file.clone(),
        !cli.no_autostart,
    );
    match cli.command {
        CommandGroup::Download(command) => handle_download(*command, &client).await,
        CommandGroup::Mcp(command) => handle_mcp(command, client).await,
        CommandGroup::Daemon(command) => handle_daemon(command, &client).await,
        CommandGroup::Task(command) => handle_task(*command, &client).await,
        CommandGroup::Settings(command) => handle_settings(command, &client).await,
        CommandGroup::Events(command) => handle_events(command, &client).await,
        CommandGroup::Diagnostics(command) => handle_diagnostics(command, &client).await,
        CommandGroup::RunDaemon => fluxion_cli::daemon_runtime::run().await,
    }
}

async fn handle_download(command: DownloadCommand, client: &BackendClient) -> Result<()> {
    let save_dir = match command.save_dir {
        Some(dir) if dir.is_absolute() => dir,
        Some(rel) => std::env::current_dir()?.join(rel),
        None => std::env::current_dir()?,
    };
    let headers = parse_header_strings(&command.headers)?;
    let spec = DownloadSpec {
        source: command.source,
        save_dir,
        file_name: command.file_name,
        max_connections: command.max_connections,
        min_split_size: command.min_split_size,
        headers,
        username: command.username,
        password: command.password,
        private_key_path: command.private_key_path,
        private_key_passphrase: command.private_key_passphrase,
        download_limit_bps: command.download_limit,
        upload_limit_bps: command.upload_limit,
        proxy: command.proxy,
        ..Default::default()
    };

    let outcome = start_and_maybe_wait(
        client,
        spec,
        !command.detach,
        WaitOptions {
            timeout: command.timeout_secs.map(Duration::from_secs),
            expected_sha256: command.sha256,
            compute_sha256: command.compute_sha256,
        },
    )
    .await?;

    print_download_outcome(&outcome, command.json)?;
    if outcome.state == TaskState::Failed {
        bail!(
            "{}",
            outcome
                .error
                .unwrap_or_else(|| "download failed".to_string())
        );
    }
    Ok(())
}

fn print_download_outcome(outcome: &DownloadOutcome, as_json: bool) -> Result<()> {
    if as_json {
        println!("{}", serde_json::to_string_pretty(outcome)?);
        return Ok(());
    }
    let path_display = outcome
        .file_path
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| outcome.save_dir.display().to_string());
    let speed = outcome
        .average_bytes_per_second
        .map(format_rate)
        .unwrap_or_else(|| "-".to_string());
    println!(
        "{:?} [{}] {} ({} bytes, avg {}, {} ms)",
        outcome.state,
        outcome.task_id,
        path_display,
        outcome.downloaded_bytes,
        speed,
        outcome.elapsed_ms
    );
    if let Some(sha) = &outcome.sha256 {
        println!("sha256: {sha}");
    }
    Ok(())
}

fn format_rate(bps: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const KIB: f64 = 1024.0;
    let f = bps as f64;
    if f >= MIB {
        format!("{:.2} MiB/s", f / MIB)
    } else if f >= KIB {
        format!("{:.1} KiB/s", f / KIB)
    } else {
        format!("{bps} B/s")
    }
}

async fn handle_mcp(command: McpCommand, client: BackendClient) -> Result<()> {
    match command.command.unwrap_or(McpSubcommand::Serve) {
        McpSubcommand::Serve => {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(
                    EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
                )
                .with_writer(std::io::stderr)
                .try_init();
            mcp::serve_stdio(client).await
        }
        McpSubcommand::Config => {
            let (bin, subcommand) = resolve_mcp_executable()?;
            let snippet = mcp::render_mcp_config_json(&bin, subcommand);
            println!("{}", serde_json::to_string_pretty(&snippet)?);
            Ok(())
        }
        McpSubcommand::Install {
            client: target,
            dry_run,
        } => install_mcp_client_config(target, dry_run).await,
    }
}

fn resolve_mcp_executable() -> Result<(PathBuf, bool)> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let dedicated = exe.with_file_name("fluxion-mcp");
    if dedicated.is_file() {
        Ok((dedicated, false))
    } else {
        Ok((exe, true))
    }
}

async fn install_mcp_client_config(target: AgentClientTarget, dry_run: bool) -> Result<()> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .context("HOME environment variable is not set")?;
    let config_path = match target {
        AgentClientTarget::Antigravity => home.join(".gemini/config/mcp_config.json"),
        AgentClientTarget::ClaudeDesktop => {
            home.join("Library/Application Support/Claude/claude_desktop_config.json")
        }
        AgentClientTarget::Cursor => home.join(".cursor/mcp.json"),
        AgentClientTarget::Windsurf => home.join(".codeium/windsurf/mcp_config.json"),
        AgentClientTarget::Gemini => home.join(".gemini/settings.json"),
    };

    let mut root: serde_json::Value = match tokio::fs::read_to_string(&config_path).await {
        Ok(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)
            .with_context(|| format!("parse existing {}", config_path.display()))?,
        Ok(_) => serde_json::json!({}),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(err) => return Err(err.into()),
    };

    let (bin, subcommand) = resolve_mcp_executable()?;
    let snippet = mcp::render_mcp_config_json(&bin, subcommand);
    let entry = snippet["mcpServers"]["fluxion"].clone();
    let obj = root
        .as_object_mut()
        .context("MCP config file root must be a JSON object")?;
    let servers = obj
        .entry("mcpServers")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .context("'mcpServers' must be a JSON object")?;
    servers.insert("fluxion".to_string(), entry);

    let formatted = format!("{}\n", serde_json::to_string_pretty(&root)?);
    if dry_run {
        println!("{formatted}");
        return Ok(());
    }
    if let Some(parent) = config_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&config_path, formatted).await?;
    println!(
        "Installed Fluxion MCP server into {}",
        config_path.display()
    );
    Ok(())
}

async fn handle_daemon(command: DaemonCommand, client: &BackendClient) -> Result<()> {
    let socket = client.daemon_socket_path();
    match command.command {
        DaemonSubcommand::Start => {
            if request::<String>(socket.clone(), "daemon.status", IpcParams::Empty)
                .await
                .is_ok()
            {
                println!("running");
                return Ok(());
            }
            client.start_daemon().await?;
            println!("started fluxiond");
        }
        DaemonSubcommand::Stop => {
            let status: String = request(socket.clone(), "daemon.stop", IpcParams::Empty).await?;
            wait_for_socket_removal(&socket).await?;
            println!("{status}");
        }
        DaemonSubcommand::Status => {
            match request::<String>(socket, "daemon.status", IpcParams::Empty).await {
                Ok(status) => println!("{status}"),
                Err(error) => {
                    let pid_path = &client.pid_path;
                    match read_pid(pid_path).await? {
                        Some(pid) if pid_is_alive(pid).await => {
                            println!(
                                "not running (IPC unavailable: {error}; pid file has live pid {pid}, possibly reused)"
                            )
                        }
                        Some(pid) => println!("not running (stale pid {pid})"),
                        None => println!("not running"),
                    }
                }
            }
        }
    }
    Ok(())
}

async fn handle_task(command: TaskCommand, client: &BackendClient) -> Result<()> {
    match command.command {
        TaskSubcommand::Add(input) => {
            let create = build_create_task(*input)?;
            let id: Uuid = client
                .call("task.create", IpcParams::CreateTask(Box::new(create)))
                .await?;
            println!("{id}");
        }
        TaskSubcommand::List { states, kinds } => {
            let tasks: Vec<TaskSummary> = client
                .call(
                    "task.list",
                    IpcParams::TaskFilter(build_task_filter(states, kinds)),
                )
                .await?;
            println!("{}", serde_json::to_string_pretty(&tasks)?);
        }
        TaskSubcommand::Get { task_id } => {
            let task: Option<TaskDetail> = client
                .call("task.get", IpcParams::TaskId { task_id })
                .await?;
            let redacted = task.map(|detail| detail.redacted());
            println!("{}", serde_json::to_string_pretty(&redacted)?);
        }
        TaskSubcommand::Wait {
            task_id,
            timeout_secs,
            sha256,
            compute_sha256,
            json,
        } => {
            let existing: Option<TaskDetail> = client
                .call("task.get", IpcParams::TaskId { task_id })
                .await?;
            let initial = existing
                .as_ref()
                .map(|d| d.task.downloaded_bytes)
                .unwrap_or(0);
            let outcome = wait_for_task(
                client,
                task_id,
                Instant::now(),
                initial,
                WaitOptions {
                    timeout: timeout_secs.map(Duration::from_secs),
                    expected_sha256: sha256,
                    compute_sha256,
                },
            )
            .await?;
            print_download_outcome(&outcome, json)?;
            if outcome.state == TaskState::Failed {
                bail!(
                    "{}",
                    outcome.error.unwrap_or_else(|| "task failed".to_string())
                );
            }
        }
        TaskSubcommand::Start { task_id } | TaskSubcommand::Resume { task_id } => {
            let _: serde_json::Value = client
                .call("task.start", IpcParams::TaskId { task_id })
                .await?;
        }
        TaskSubcommand::Pause { task_id } => {
            let _: serde_json::Value = client
                .call("task.pause", IpcParams::TaskId { task_id })
                .await?;
        }
        TaskSubcommand::Stop { task_id } => {
            let _: serde_json::Value = client
                .call("task.stop", IpcParams::TaskId { task_id })
                .await?;
        }
        TaskSubcommand::Delete {
            task_id,
            delete_files,
        } => {
            let _: serde_json::Value = client
                .call(
                    "task.delete",
                    IpcParams::DeleteTask {
                        task_id,
                        delete_files,
                    },
                )
                .await?;
        }
    }
    Ok(())
}

fn build_task_filter(states: Vec<CliTaskState>, kinds: Vec<CliDownloadKind>) -> TaskFilter {
    TaskFilter {
        states: states.into_iter().map(TaskState::from).collect(),
        kinds: kinds.into_iter().map(DownloadKind::from).collect(),
    }
}

async fn handle_settings(command: SettingsCommand, client: &BackendClient) -> Result<()> {
    match command.command {
        SettingsSubcommand::Get => {
            let settings: SettingsSnapshot = client.call("settings.get", IpcParams::Empty).await?;
            println!("{}", serde_json::to_string_pretty(&settings)?);
        }
        SettingsSubcommand::Set {
            download_limit,
            clear_download_limit,
            upload_limit,
            clear_upload_limit,
            use_system_proxy,
        } => {
            let patch = build_settings_patch(
                download_limit,
                clear_download_limit,
                upload_limit,
                clear_upload_limit,
                use_system_proxy,
            )?;
            let _: serde_json::Value = client
                .call("settings.patch", IpcParams::SettingsPatch(patch))
                .await?;
        }
    }
    Ok(())
}

fn build_settings_patch(
    download_limit: Option<u64>,
    clear_download_limit: bool,
    upload_limit: Option<u64>,
    clear_upload_limit: bool,
    use_system_proxy: Option<bool>,
) -> Result<SettingsPatch> {
    if download_limit.is_some() && clear_download_limit {
        bail!("--download-limit and --clear-download-limit cannot be used together");
    }
    if upload_limit.is_some() && clear_upload_limit {
        bail!("--upload-limit and --clear-upload-limit cannot be used together");
    }
    Ok(SettingsPatch {
        download_limit: if clear_download_limit {
            Some(None)
        } else {
            download_limit.map(Some)
        },
        upload_limit: if clear_upload_limit {
            Some(None)
        } else {
            upload_limit.map(Some)
        },
        use_system_proxy,
    })
}

#[cfg(test)]
fn apply_settings_update(
    settings: &mut SettingsSnapshot,
    download_limit: Option<u64>,
    clear_download_limit: bool,
    upload_limit: Option<u64>,
    clear_upload_limit: bool,
    use_system_proxy: Option<bool>,
) -> Result<()> {
    let patch = build_settings_patch(
        download_limit,
        clear_download_limit,
        upload_limit,
        clear_upload_limit,
        use_system_proxy,
    )?;
    if let Some(dl) = patch.download_limit {
        settings.download_limit = dl;
    }
    if let Some(ul) = patch.upload_limit {
        settings.upload_limit = ul;
    }
    if let Some(proxy) = patch.use_system_proxy {
        settings.use_system_proxy = proxy;
    }
    Ok(())
}

async fn handle_events(command: EventsCommand, client: &BackendClient) -> Result<()> {
    match command.command {
        EventsSubcommand::Watch { raw } => {
            let (socket, _) = client.ensure_backend().await?;
            let mut stream = UnixStream::connect(&socket).await?;
            let req = IpcRequest {
                id: 1,
                method: "events.subscribe".to_string(),
                params: serde_json::to_value(IpcParams::Empty)?,
            };
            stream
                .write_all(format!("{}\n", serde_json::to_string(&req)?).as_bytes())
                .await?;
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            while reader.read_line(&mut line).await? > 0 {
                print_event_line(&line, raw)?;
                line.clear();
            }
        }
    }
    Ok(())
}

fn print_event_line(line: &str, raw: bool) -> Result<()> {
    if raw {
        print!("{line}");
        return Ok(());
    }
    let response: IpcResponse = serde_json::from_str(line)?;
    if let Some(error) = response.error {
        eprintln!("error: {error}");
    } else if let Some(result) = response.result {
        println!("{}", serde_json::to_string_pretty(&result)?);
    }
    Ok(())
}

async fn handle_diagnostics(command: DiagnosticsCommand, client: &BackendClient) -> Result<()> {
    match command.command {
        DiagnosticsSubcommand::Export { output } => {
            let export = build_diagnostic_export(client).await?;
            let payload = serde_json::to_string_pretty(&export)?;
            if let Some(output) = output {
                if let Some(parent) = output.parent()
                    && !parent.as_os_str().is_empty()
                {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::write(&output, payload).await?;
                println!("{}", output.display());
            } else {
                println!("{payload}");
            }
        }
    }
    Ok(())
}

async fn build_diagnostic_export(client: &BackendClient) -> Result<DiagnosticExport> {
    let (socket, _) = client.ensure_backend().await?;
    let settings: SettingsSnapshot =
        request(socket.clone(), "settings.get", IpcParams::Empty).await?;
    let tasks: Vec<TaskSummary> = request(
        socket.clone(),
        "task.list",
        IpcParams::TaskFilter(TaskFilter::default()),
    )
    .await?;
    let mut task_details = Vec::with_capacity(tasks.len());
    for task in &tasks {
        let detail: Option<TaskDetail> = request(
            socket.clone(),
            "task.get",
            IpcParams::TaskId { task_id: task.id },
        )
        .await?;
        if let Some(detail) = detail {
            task_details.push(detail.redacted());
        }
    }
    Ok(DiagnosticExport {
        schema_version: 1,
        generated_at: Utc::now(),
        settings,
        tasks,
        task_details,
    })
}

fn build_create_task(input: AddTaskCommand) -> Result<CreateTaskInput> {
    match input.protocol {
        AddProtocol::Http(input) => build_http_task(input),
        AddProtocol::Ftp(input) => build_ftp_task(input),
        AddProtocol::Sftp(input) => build_sftp_task(input),
        AddProtocol::Torrent(input) => build_bt_task(
            input.common,
            BtSource::TorrentFile(input.file),
            input.selected_files,
            input.trackers,
            input.max_connections,
            input.share_ratio_limit,
            !input.no_seeding,
        ),
        AddProtocol::Magnet(input) => build_bt_task(
            input.common,
            BtSource::Magnet(input.magnet),
            input.selected_files,
            input.trackers,
            input.max_connections,
            input.share_ratio_limit,
            !input.no_seeding,
        ),
    }
}

fn build_http_task(input: HttpAddTask) -> Result<CreateTaskInput> {
    ensure_scheme(&input.url, &["http", "https"])?;
    if let Some(min_split_size) = input.min_split_size
        && min_split_size < MIN_SPLIT_SIZE_FLOOR
    {
        bail!("--min-split-size must be at least {MIN_SPLIT_SIZE_FLOOR} bytes (64 KiB)");
    }
    let headers = parse_headers(&input.headers)?;
    let credentials = TaskCredentials {
        headers: headers
            .iter()
            .filter(|header| fluxion_core::is_sensitive_header(&header.name))
            .cloned()
            .collect(),
        ..Default::default()
    };
    let public_headers = headers
        .into_iter()
        .filter(|header| !fluxion_core::is_sensitive_header(&header.name))
        .collect();
    Ok(create_input(
        input.common,
        TaskKind::Http(HttpTaskConfig {
            url: input.url,
            method: HttpMethod::Get,
            headers: public_headers,
            max_connections: Some(
                input
                    .max_connections
                    .unwrap_or(HttpTaskConfig::DEFAULT_MAX_CONNECTIONS),
            ),
            min_split_size: input.min_split_size,
            redirect_limit: HttpTaskConfig::DEFAULT_REDIRECT_LIMIT,
        }),
        credentials,
    ))
}

fn build_ftp_task(input: FtpAddTask) -> Result<CreateTaskInput> {
    ensure_scheme(&input.url, &["ftp", "ftps"])?;
    let credentials = TaskCredentials {
        username: input.username.clone(),
        password: input.password,
        ..Default::default()
    };
    Ok(create_input(
        input.common,
        TaskKind::Ftp(FtpTaskConfig {
            ftps: input.ftps || input.url.scheme() == "ftps",
            url: input.url,
            username: input.username,
            passive: !input.active,
        }),
        credentials,
    ))
}

fn build_sftp_task(input: SftpAddTask) -> Result<CreateTaskInput> {
    ensure_scheme(&input.url, &["sftp"])?;
    let credentials = TaskCredentials {
        username: input.username.clone(),
        password: input.password,
        private_key_passphrase: input.private_key_passphrase,
        ..Default::default()
    };
    Ok(create_input(
        input.common,
        TaskKind::Sftp(SftpTaskConfig {
            url: input.url,
            username: input.username,
            private_key_path: input.private_key_path,
        }),
        credentials,
    ))
}

fn build_bt_task(
    common: CommonAddArgs,
    source: BtSource,
    selected_files: Vec<u32>,
    trackers: Vec<Url>,
    max_connections: Option<u32>,
    share_ratio_limit: Option<f64>,
    enable_seeding: bool,
) -> Result<CreateTaskInput> {
    Ok(create_input(
        common,
        TaskKind::Bt(BtTaskConfig {
            source,
            selected_files,
            trackers,
            max_connections: max_connections.or(Some(BtTaskConfig::DEFAULT_MAX_CONNECTIONS)),
            share_ratio_limit,
            enable_seeding,
            anti_leech: AntiLeechConfig::default(),
            ip_filter: IpFilterConfig::default(),
        }),
        TaskCredentials::default(),
    ))
}

fn create_input(
    common: CommonAddArgs,
    kind: TaskKind,
    credentials: TaskCredentials,
) -> CreateTaskInput {
    CreateTaskInput {
        kind,
        save_dir: common.save_dir,
        file_name: common.file_name,
        limits: TaskRateLimit {
            download_bytes_per_second: common.download_limit,
            upload_bytes_per_second: common.upload_limit,
        },
        proxy: ProxyPolicy::UseGlobal,
        credentials,
    }
}

fn ensure_scheme(url: &Url, allowed: &[&str]) -> Result<()> {
    if allowed.iter().any(|scheme| url.scheme() == *scheme) {
        Ok(())
    } else {
        bail!("unsupported URL scheme {}", url.scheme())
    }
}

fn parse_headers(values: &[String]) -> Result<Vec<HeaderPair>> {
    parse_header_strings(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_filter_maps_cli_values() {
        let filter = build_task_filter(
            vec![CliTaskState::Downloading, CliTaskState::Paused],
            vec![CliDownloadKind::Http, CliDownloadKind::Sftp],
        );

        assert_eq!(
            filter.states,
            vec![TaskState::Downloading, TaskState::Paused]
        );
        assert_eq!(filter.kinds, vec![DownloadKind::Http, DownloadKind::Sftp]);
    }

    #[test]
    fn settings_update_can_clear_limits() {
        let mut settings = SettingsSnapshot {
            download_limit: Some(1024),
            upload_limit: Some(2048),
            use_system_proxy: true,
            bt_trackers: Vec::new(),
            bt_ip_allow: Vec::new(),
            bt_ip_deny: Vec::new(),
            ..Default::default()
        };

        apply_settings_update(&mut settings, None, true, Some(4096), false, Some(false)).unwrap();

        assert_eq!(settings.download_limit, None);
        assert_eq!(settings.upload_limit, Some(4096));
        assert!(!settings.use_system_proxy);
    }

    #[test]
    fn settings_update_rejects_set_and_clear_same_limit() {
        let mut settings = SettingsSnapshot::default();

        let error = apply_settings_update(&mut settings, Some(1024), true, None, false, None)
            .expect_err("conflicting download limit flags must be rejected");

        assert!(
            error
                .to_string()
                .contains("--download-limit and --clear-download-limit")
        );
    }

    #[test]
    fn http_create_task_splits_sensitive_headers() {
        let input = HttpAddTask {
            url: Url::parse("https://example.com/file.bin").unwrap(),
            common: CommonAddArgs {
                save_dir: PathBuf::from("/tmp"),
                file_name: None,
                download_limit: None,
                upload_limit: None,
            },
            max_connections: None,
            min_split_size: None,
            headers: vec![
                "Cookie: session=secret".to_string(),
                "User-Agent: Fluxion".to_string(),
            ],
        };

        let create = build_http_task(input).unwrap();

        assert_eq!(create.credentials.headers.len(), 1);
        assert_eq!(create.credentials.headers[0].name, "Cookie");
        match create.kind {
            TaskKind::Http(config) => {
                assert_eq!(config.headers.len(), 1);
                assert_eq!(config.headers[0].name, "User-Agent");
            }
            other => panic!("expected HTTP task, got {other:?}"),
        }
    }
}
