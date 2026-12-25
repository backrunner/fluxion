use std::{
    path::{Path, PathBuf},
    process::{Command as StdCommand, Stdio},
    time::{Duration, Instant},
};

#[cfg(unix)]
use std::os::unix::process::CommandExt;

use anyhow::{Context, Result, bail, ensure};
use fluxion_core::{
    AntiLeechConfig, BtSource, BtTaskConfig, CoreEvent, CreateTaskInput, DownloadKind,
    FtpTaskConfig, HeaderPair, HttpMethod, HttpTaskConfig, IpFilterConfig, ProxyConfig,
    ProxyPolicy, SftpTaskConfig, TaskCredentials, TaskDetail, TaskId, TaskKind, TaskRateLimit,
    TaskState, sanitize_file_name,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    process::Command as TokioCommand,
};
use url::Url;

use crate::ipc::{
    BackendKind, IpcParams, IpcRequest, IpcResponse, default_data_dir, default_socket_path,
    discover_active_socket, probe_socket, request,
};

pub const MIN_SPLIT_SIZE_FLOOR: u64 = 64 * 1024;
pub const MAX_HTTP_CONNECTIONS_CAP: u16 = 128;
pub const MAX_BT_PEERS_CAP: u32 = 512;

#[derive(Debug, Clone)]
pub struct BackendClient {
    pub explicit_socket: Option<PathBuf>,
    pub data_dir: PathBuf,
    pub pid_path: PathBuf,
    pub auto_start: bool,
}

impl BackendClient {
    pub fn new(
        explicit_socket: Option<PathBuf>,
        explicit_data_dir: Option<PathBuf>,
        explicit_pid_path: Option<PathBuf>,
        auto_start: bool,
    ) -> Self {
        let data_dir = explicit_data_dir.unwrap_or_else(default_data_dir);
        let pid_path = explicit_pid_path.unwrap_or_else(|| data_dir.join("fluxiond.pid"));
        Self {
            explicit_socket,
            data_dir,
            pid_path,
            auto_start,
        }
    }

    pub fn daemon_socket_path(&self) -> PathBuf {
        self.explicit_socket
            .clone()
            .unwrap_or_else(default_socket_path)
    }

    pub async fn ensure_backend(&self) -> Result<(PathBuf, BackendKind)> {
        if let Some(found) = discover_active_socket(self.explicit_socket.as_deref()).await {
            return Ok(found);
        }
        if !self.auto_start {
            let target = self.daemon_socket_path();
            bail!(
                "Fluxion backend is not running (checked {}); start Fluxion.app or run `fluxion daemon start`",
                target.display()
            );
        }
        let socket = self.start_daemon().await?;
        Ok((socket, BackendKind::Daemon))
    }

    pub async fn start_daemon(&self) -> Result<PathBuf> {
        let socket = self.daemon_socket_path();
        if probe_socket(&socket).await {
            return Ok(socket);
        }
        let pid_path = self.pid_path.clone();
        if let Some(pid) = read_pid(&pid_path).await?
            && pid_is_alive(pid).await
        {
            tracing::warn!(
                pid,
                pid_file = %pid_path.display(),
                "pid file points to live process without active IPC; cleaning stale runtime files"
            );
        }
        let _ = tokio::fs::remove_file(&pid_path).await;
        let _ = tokio::fs::remove_file(&socket).await;

        let exe = std::env::current_exe().context("resolve current executable")?;
        let daemon_bin = exe.with_file_name("fluxiond");
        let cli_bin = exe.with_file_name("fluxion");
        let mut command = if daemon_bin.is_file() {
            StdCommand::new(daemon_bin)
        } else if cli_bin.is_file() {
            let mut cmd = StdCommand::new(cli_bin);
            cmd.arg("__run-daemon");
            cmd
        } else {
            let mut cmd = StdCommand::new(exe);
            cmd.arg("__run-daemon");
            cmd
        };
        #[cfg(unix)]
        {
            command.process_group(0);
        }
        command
            .env("FLUXION_SOCKET", &socket)
            .env("FLUXION_DATA_DIR", &self.data_dir)
            .env("FLUXION_PID", &self.pid_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("spawn fluxiond")?;
        wait_for_daemon(&socket).await?;
        Ok(socket)
    }

    pub async fn call<T: for<'de> Deserialize<'de>>(
        &self,
        method: &str,
        params: IpcParams,
    ) -> Result<T> {
        let (socket, _) = self.ensure_backend().await?;
        request(socket, method, params).await
    }
}

pub async fn read_pid(path: &Path) -> Result<Option<u32>> {
    let content = match tokio::fs::read_to_string(path).await {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    Ok(content.trim().parse::<u32>().ok())
}

pub async fn pid_is_alive(pid: u32) -> bool {
    TokioCommand::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .status()
        .await
        .map(|status| status.success())
        .unwrap_or(false)
}

pub async fn wait_for_daemon(socket: &Path) -> Result<()> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if probe_socket(socket).await {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            bail!("fluxiond did not become ready at {}", socket.display());
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
}

pub async fn wait_for_socket_removal(socket: &Path) -> Result<()> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while socket.exists() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    Ok(())
}

#[derive(Debug, Clone, Default)]
pub struct DownloadSpec {
    pub source: String,
    pub save_dir: PathBuf,
    pub file_name: Option<String>,
    pub max_connections: Option<u32>,
    pub min_split_size: Option<u64>,
    pub headers: Vec<HeaderPair>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub private_key_path: Option<PathBuf>,
    pub private_key_passphrase: Option<String>,
    pub download_limit_bps: Option<u64>,
    pub upload_limit_bps: Option<u64>,
    pub proxy: Option<String>,
    pub selected_files: Vec<u32>,
    pub trackers: Vec<Url>,
    pub share_ratio_limit: Option<f64>,
    pub enable_seeding: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadOutcome {
    pub task_id: TaskId,
    pub backend: BackendKind,
    pub kind: DownloadKind,
    pub state: TaskState,
    pub timed_out: bool,
    pub save_dir: PathBuf,
    pub file_name: Option<String>,
    pub file_path: Option<PathBuf>,
    pub total_bytes: Option<u64>,
    pub downloaded_bytes: u64,
    pub progress_percent: Option<f64>,
    pub elapsed_ms: u64,
    pub average_bytes_per_second: Option<u64>,
    pub max_connections: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256_verified: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub fn default_downloads_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        let downloads = PathBuf::from(home).join("Downloads");
        if downloads.is_dir() {
            return downloads;
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/tmp"))
}

pub fn parse_proxy_policy(raw: Option<&str>) -> Result<ProxyPolicy> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(ProxyPolicy::UseGlobal);
    };
    match raw.to_ascii_lowercase().as_str() {
        "use_global" | "global" | "default" => Ok(ProxyPolicy::UseGlobal),
        "system" => Ok(ProxyPolicy::System),
        "direct" | "none" | "off" => Ok(ProxyPolicy::Direct),
        _ => {
            let url = Url::parse(raw).context("invalid proxy URL")?;
            ensure!(
                matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h"),
                "proxy URL must use http, https, socks5, or socks5h scheme"
            );
            let username = (!url.username().is_empty()).then(|| url.username().to_string());
            Ok(ProxyPolicy::Custom(ProxyConfig { url, username }))
        }
    }
}

pub fn parse_header_strings(values: &[String]) -> Result<Vec<HeaderPair>> {
    values
        .iter()
        .map(|value| {
            let (name, header_value) = value
                .split_once(':')
                .context("headers must use 'Name: value' format")?;
            let name = name.trim();
            ensure!(!name.is_empty(), "header name cannot be empty");
            ensure!(
                !name.chars().any(char::is_control)
                    && !header_value.chars().any(|c| c.is_control() && c != '\t'),
                "header contains control characters"
            );
            Ok(HeaderPair {
                name: name.to_string(),
                value: header_value.trim().to_string(),
            })
        })
        .collect()
}

pub fn build_download_input(spec: DownloadSpec) -> Result<CreateTaskInput> {
    ensure!(
        spec.save_dir.is_absolute(),
        "save_dir must be an absolute directory path: {}",
        spec.save_dir.display()
    );
    let file_name = spec
        .file_name
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .map(|n| sanitize_file_name(&n));
    let proxy = parse_proxy_policy(spec.proxy.as_deref())?;
    let limits = TaskRateLimit {
        download_bytes_per_second: spec.download_limit_bps.filter(|&v| v > 0),
        upload_bytes_per_second: spec.upload_limit_bps.filter(|&v| v > 0),
    };
    let source = spec.source.trim();
    ensure!(!source.is_empty(), "download source cannot be empty");

    if source.starts_with("magnet:?") {
        let parsed = Url::parse(source).context("invalid magnet link")?;
        ensure!(
            parsed
                .query_pairs()
                .any(|(k, v)| k == "xt" && v.starts_with("urn:btih:")),
            "magnet link must contain an xt=urn:btih:<hash> parameter"
        );
        let bt_peers = spec
            .max_connections
            .filter(|&c| c > 0)
            .map(|c| c.min(MAX_BT_PEERS_CAP))
            .or(Some(BtTaskConfig::DEFAULT_MAX_CONNECTIONS));
        let mut input = CreateTaskInput {
            kind: TaskKind::Bt(BtTaskConfig {
                source: BtSource::Magnet(source.to_string()),
                selected_files: spec.selected_files,
                trackers: spec.trackers,
                max_connections: bt_peers,
                share_ratio_limit: spec.share_ratio_limit,
                enable_seeding: spec.enable_seeding.unwrap_or(false),
                anti_leech: AntiLeechConfig::default(),
                ip_filter: IpFilterConfig::default(),
            }),
            save_dir: spec.save_dir,
            file_name,
            limits,
            proxy,
            credentials: TaskCredentials::default(),
        };
        input.isolate_sensitive_headers();
        return Ok(input);
    }

    let maybe_path = Path::new(source);
    if source.ends_with(".torrent") && maybe_path.is_absolute() {
        ensure!(
            maybe_path.is_file(),
            "torrent file does not exist: {}",
            maybe_path.display()
        );
        let bt_peers = spec
            .max_connections
            .filter(|&c| c > 0)
            .map(|c| c.min(MAX_BT_PEERS_CAP))
            .or(Some(BtTaskConfig::DEFAULT_MAX_CONNECTIONS));
        let mut input = CreateTaskInput {
            kind: TaskKind::Bt(BtTaskConfig {
                source: BtSource::TorrentFile(maybe_path.to_path_buf()),
                selected_files: spec.selected_files,
                trackers: spec.trackers,
                max_connections: bt_peers,
                share_ratio_limit: spec.share_ratio_limit,
                enable_seeding: spec.enable_seeding.unwrap_or(false),
                anti_leech: AntiLeechConfig::default(),
                ip_filter: IpFilterConfig::default(),
            }),
            save_dir: spec.save_dir,
            file_name,
            limits,
            proxy,
            credentials: TaskCredentials::default(),
        };
        input.isolate_sensitive_headers();
        return Ok(input);
    }

    let url = Url::parse(source).context("invalid download URL")?;
    match url.scheme() {
        "http" | "https" => {
            if let Some(min_split_size) = spec.min_split_size {
                ensure!(
                    min_split_size >= MIN_SPLIT_SIZE_FLOOR,
                    "min_split_size must be at least {MIN_SPLIT_SIZE_FLOOR} bytes (64 KiB)"
                );
            }
            let max_conn_u16 = match spec.max_connections {
                Some(0) => {
                    bail!("max_connections must be between 1 and {MAX_HTTP_CONNECTIONS_CAP}")
                }
                Some(n) if n > u32::from(MAX_HTTP_CONNECTIONS_CAP) => MAX_HTTP_CONNECTIONS_CAP,
                Some(n) => n as u16,
                None => HttpTaskConfig::DEFAULT_MAX_CONNECTIONS,
            };
            let mut input = CreateTaskInput {
                kind: TaskKind::Http(HttpTaskConfig {
                    url,
                    method: HttpMethod::Get,
                    headers: spec.headers,
                    max_connections: Some(max_conn_u16),
                    min_split_size: spec.min_split_size,
                    redirect_limit: HttpTaskConfig::DEFAULT_REDIRECT_LIMIT,
                }),
                save_dir: spec.save_dir,
                file_name,
                limits,
                proxy,
                credentials: TaskCredentials::default(),
            };
            input.isolate_sensitive_headers();
            Ok(input)
        }
        "ftp" => {
            let username = spec
                .username
                .or_else(|| (!url.username().is_empty()).then(|| url.username().to_string()));
            let password = spec
                .password
                .or_else(|| url.password().map(ToOwned::to_owned));
            let mut input = CreateTaskInput {
                kind: TaskKind::Ftp(FtpTaskConfig {
                    url,
                    username: username.clone(),
                    passive: true,
                    ftps: false,
                }),
                save_dir: spec.save_dir,
                file_name,
                limits,
                proxy,
                credentials: TaskCredentials {
                    username,
                    password,
                    ..Default::default()
                },
            };
            input.isolate_sensitive_headers();
            Ok(input)
        }
        "sftp" => {
            let username = spec
                .username
                .or_else(|| (!url.username().is_empty()).then(|| url.username().to_string()));
            let password = spec
                .password
                .or_else(|| url.password().map(ToOwned::to_owned));
            let mut input = CreateTaskInput {
                kind: TaskKind::Sftp(SftpTaskConfig {
                    url,
                    username: username.clone(),
                    private_key_path: spec.private_key_path,
                }),
                save_dir: spec.save_dir,
                file_name,
                limits,
                proxy,
                credentials: TaskCredentials {
                    username,
                    password,
                    private_key_passphrase: spec.private_key_passphrase,
                    ..Default::default()
                },
            };
            input.isolate_sensitive_headers();
            Ok(input)
        }
        other => bail!(
            "unsupported URL scheme '{other}' (supported: http, https, ftp, sftp, magnet, .torrent)"
        ),
    }
}

pub fn resolved_output_path(detail: &TaskDetail) -> Option<PathBuf> {
    detail
        .task
        .file_name
        .as_deref()
        .map(|name| detail.task.save_dir.join(sanitize_file_name(name)))
}

fn task_max_connections(kind: &TaskKind) -> Option<u32> {
    match kind {
        TaskKind::Http(cfg) => cfg.max_connections.map(u32::from),
        TaskKind::Bt(cfg) => cfg.max_connections,
        TaskKind::Ftp(_) | TaskKind::Sftp(_) => Some(1),
    }
}

pub fn normalize_expected_sha256(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    let hex = trimmed
        .strip_prefix("sha256:")
        .or_else(|| trimmed.strip_prefix("SHA256:"))
        .unwrap_or(trimmed)
        .trim()
        .to_ascii_lowercase();
    ensure!(
        hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()),
        "expected_sha256 must be a 64-character hexadecimal SHA-256 digest"
    );
    Ok(hex)
}

pub async fn compute_file_sha256(path: &Path) -> Result<String> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<String> {
        use std::io::Read;
        let mut file = std::fs::File::open(&path)
            .with_context(|| format!("open {} for SHA-256 verification", path.display()))?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0_u8; 256 * 1024];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        let digest = hasher.finalize();
        let mut out = String::with_capacity(64);
        for byte in digest {
            use std::fmt::Write;
            let _ = write!(&mut out, "{byte:02x}");
        }
        Ok(out)
    })
    .await
    .context("SHA-256 worker panicked")?
}

pub struct WaitOptions {
    pub timeout: Option<Duration>,
    pub expected_sha256: Option<String>,
    pub compute_sha256: bool,
}

/// Subscribe to events BEFORE querying `task.get` so fast completions cannot
/// slip between initial inspection and stream subscription.
pub async fn wait_for_task(
    client: &BackendClient,
    task_id: TaskId,
    started_at: Instant,
    initial_downloaded: u64,
    options: WaitOptions,
) -> Result<DownloadOutcome> {
    let expected_sha256 = options
        .expected_sha256
        .as_deref()
        .map(normalize_expected_sha256)
        .transpose()?;
    let (socket, backend) = client.ensure_backend().await?;

    // Open event stream first so no state transition is missed.
    let mut event_reader = open_event_stream(&socket).await.ok();
    let deadline = options.timeout.map(|d| tokio::time::Instant::now() + d);
    let mut poll_tick = tokio::time::interval(Duration::from_secs(1));
    poll_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let mut timed_out = false;
    loop {
        let detail: Option<TaskDetail> =
            request(socket.clone(), "task.get", IpcParams::TaskId { task_id }).await?;
        let Some(detail) = detail else {
            bail!("task {task_id} not found");
        };
        if is_terminal_for_wait(&detail.task.state) {
            return finalize_outcome(
                detail,
                backend,
                started_at,
                initial_downloaded,
                false,
                expected_sha256.as_deref(),
                options.compute_sha256,
            )
            .await;
        }
        if let Some(limit) = deadline
            && tokio::time::Instant::now() >= limit
        {
            timed_out = true;
            return finalize_outcome(
                detail,
                backend,
                started_at,
                initial_downloaded,
                timed_out,
                expected_sha256.as_deref(),
                options.compute_sha256,
            )
            .await;
        }

        // Wait for a relevant event on `task_id`, periodic fallback poll, or deadline.
        let mut line = String::new();
        tokio::select! {
            _ = async {
                match deadline {
                    Some(limit) => tokio::time::sleep_until(limit).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                timed_out = true;
            }
            _ = poll_tick.tick() => {}
            read_res = async {
                match &mut event_reader {
                    Some(reader) => reader.read_line(&mut line).await,
                    None => std::future::pending::<std::io::Result<usize>>().await,
                }
            } => {
                match read_res {
                    Ok(0) | Err(_) => {
                        event_reader = None;
                    }
                    Ok(_) => {
                        if !event_mentions_terminal_or_error(&line, task_id) {
                            continue;
                        }
                    }
                }
            }
        }
        if timed_out {
            let detail: Option<TaskDetail> =
                request(socket.clone(), "task.get", IpcParams::TaskId { task_id }).await?;
            let detail = detail.context("task disappeared while waiting")?;
            let still_running = !is_terminal_for_wait(&detail.task.state);
            return finalize_outcome(
                detail,
                backend,
                started_at,
                initial_downloaded,
                still_running,
                expected_sha256.as_deref(),
                options.compute_sha256,
            )
            .await;
        }
    }
}

fn is_terminal_for_wait(state: &TaskState) -> bool {
    matches!(
        state,
        TaskState::Completed
            | TaskState::Seeding
            | TaskState::Failed
            | TaskState::Paused
            | TaskState::Stopped
    )
}

async fn open_event_stream(socket: &Path) -> Result<BufReader<UnixStream>> {
    let mut stream = UnixStream::connect(socket).await?;
    let req = IpcRequest {
        id: 1,
        method: "events.subscribe".to_string(),
        params: serde_json::to_value(IpcParams::Empty)?,
    };
    stream
        .write_all(format!("{}\n", serde_json::to_string(&req)?).as_bytes())
        .await?;
    Ok(BufReader::new(stream))
}

fn event_mentions_terminal_or_error(line: &str, target: TaskId) -> bool {
    let Ok(resp) = serde_json::from_str::<IpcResponse>(line) else {
        return false;
    };
    let Some(val) = resp.result else {
        return false;
    };
    let Ok(event) = serde_json::from_value::<CoreEvent>(val) else {
        return false;
    };
    match event {
        CoreEvent::TaskCompleted { task_id, .. } => task_id == target,
        CoreEvent::TaskError(err) => err.task_id == target,
        CoreEvent::TaskStateChanged { task_id, state } => {
            task_id == target && is_terminal_for_wait(&state)
        }
        _ => false,
    }
}

async fn finalize_outcome(
    detail: TaskDetail,
    backend: BackendKind,
    started_at: Instant,
    initial_downloaded: u64,
    timed_out: bool,
    expected_sha256: Option<&str>,
    compute_sha256: bool,
) -> Result<DownloadOutcome> {
    let elapsed = started_at.elapsed();
    let elapsed_ms = elapsed.as_millis() as u64;
    let delta_bytes = detail
        .task
        .downloaded_bytes
        .saturating_sub(initial_downloaded);
    let secs = elapsed.as_secs_f64();
    let average_bytes_per_second = if delta_bytes > 0 && secs > 0.000_5 {
        Some((delta_bytes as f64 / secs) as u64)
    } else {
        None
    };
    let file_path = resolved_output_path(&detail);
    let progress_percent = detail.task.total_bytes.map(|total| {
        if total == 0 {
            100.0
        } else {
            ((detail.task.downloaded_bytes as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
        }
    });

    let mut sha256 = None;
    let mut sha256_verified = None;
    let mut error = detail.task.error.clone();
    let mut state = detail.task.state.clone();

    if matches!(state, TaskState::Completed | TaskState::Seeding)
        && (expected_sha256.is_some() || compute_sha256)
        && let Some(path) = &file_path
        && path.is_file()
    {
        let actual = compute_file_sha256(path).await?;
        if let Some(expected) = expected_sha256 {
            let matches = actual == expected;
            sha256_verified = Some(matches);
            if !matches {
                state = TaskState::Failed;
                error = Some(format!(
                    "SHA-256 mismatch for {}: expected {expected}, got {actual}",
                    path.display()
                ));
            }
        }
        sha256 = Some(actual);
    }

    Ok(DownloadOutcome {
        task_id: detail.task.id,
        backend,
        kind: detail.task.kind.download_kind(),
        state,
        timed_out,
        save_dir: detail.task.save_dir,
        file_name: detail.task.file_name,
        file_path,
        total_bytes: detail.task.total_bytes,
        downloaded_bytes: detail.task.downloaded_bytes,
        progress_percent,
        elapsed_ms,
        average_bytes_per_second,
        max_connections: task_max_connections(&detail.task.kind),
        sha256,
        sha256_verified,
        error,
    })
}

/// Create, immediately start, and optionally wait for a high-speed download.
pub async fn start_and_maybe_wait(
    client: &BackendClient,
    spec: DownloadSpec,
    wait: bool,
    wait_options: WaitOptions,
) -> Result<DownloadOutcome> {
    let expected_sha256 = wait_options
        .expected_sha256
        .as_deref()
        .map(normalize_expected_sha256)
        .transpose()?;
    let input = build_download_input(spec)?;
    let (socket, backend) = client.ensure_backend().await?;
    let started_at = Instant::now();
    let task_id: TaskId = request(
        socket.clone(),
        "task.create",
        IpcParams::CreateTask(Box::new(input)),
    )
    .await?;
    let _: serde_json::Value =
        request(socket.clone(), "task.start", IpcParams::TaskId { task_id }).await?;

    if !wait {
        let detail: Option<TaskDetail> =
            request(socket, "task.get", IpcParams::TaskId { task_id }).await?;
        let detail = detail.context("created task missing")?;
        return finalize_outcome(detail, backend, started_at, 0, false, None, false).await;
    }

    wait_for_task(
        client,
        task_id,
        started_at,
        0,
        WaitOptions {
            timeout: wait_options.timeout,
            expected_sha256,
            compute_sha256: wait_options.compute_sha256,
        },
    )
    .await
}
