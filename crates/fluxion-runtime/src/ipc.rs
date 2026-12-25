use std::{path::PathBuf, sync::Arc};

use anyhow::{Context, Result};
use fluxion_core::{
    CreateTaskInput, FluxionCore, SettingsSnapshot, TaskFilter, TaskId, TaskRateLimit,
};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::broadcast,
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    DesktopApp,
    Daemon,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackendInfo {
    pub kind: BackendKind,
    pub pid: u32,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcRequest {
    pub id: u64,
    pub method: String,
    pub params: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcResponse {
    pub id: u64,
    pub result: Option<serde_json::Value>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SettingsPatch {
    #[serde(default)]
    pub download_limit: Option<Option<u64>>,
    #[serde(default)]
    pub upload_limit: Option<Option<u64>>,
    #[serde(default)]
    pub use_system_proxy: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum IpcParams {
    Empty,
    TaskId {
        task_id: TaskId,
    },
    DeleteTask {
        task_id: TaskId,
        delete_files: bool,
    },
    ClearFinished {
        delete_files: bool,
    },
    TaskLimits {
        task_id: TaskId,
        limits: TaskRateLimit,
    },
    MagnetPreview {
        magnet: String,
    },
    CreateTask(Box<CreateTaskInput>),
    TaskFilter(TaskFilter),
    Settings(Box<SettingsSnapshot>),
    SettingsPatch(SettingsPatch),
}

pub fn default_socket_path() -> PathBuf {
    std::env::var_os("FLUXION_SOCKET")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/fluxiond.sock"))
}

pub fn default_app_socket_path() -> PathBuf {
    std::env::var_os("FLUXION_APP_SOCKET")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".fluxion")
                .join("app.sock")
        })
}

pub fn default_data_dir() -> PathBuf {
    crate::default_data_dir()
}

pub fn default_pid_path() -> PathBuf {
    std::env::var_os("FLUXION_PID")
        .map(PathBuf::from)
        .unwrap_or_else(|| default_data_dir().join("fluxiond.pid"))
}

/// Probe active Fluxion IPC endpoints:
/// 1. When `explicit_socket` is given (or `FLUXION_SOCKET` is set), probe only that socket.
/// 2. Otherwise prefer a running `Fluxion.app` desktop instance (`~/.fluxion/app.sock`)
///    so external CLI/MCP downloads appear live in the desktop UI.
/// 3. Fall back to `fluxiond` (`/tmp/fluxiond.sock`).
pub async fn discover_active_socket(
    explicit_socket: Option<&std::path::Path>,
) -> Option<(PathBuf, BackendKind)> {
    if let Some(socket) = explicit_socket {
        if probe_socket(socket).await {
            return Some((socket.to_path_buf(), BackendKind::Daemon));
        }
        return None;
    }
    if std::env::var_os("FLUXION_SOCKET").is_some() {
        let socket = default_socket_path();
        if probe_socket(&socket).await {
            return Some((socket, BackendKind::Daemon));
        }
        return None;
    }
    let app_socket = default_app_socket_path();
    if probe_socket(&app_socket).await {
        return Some((app_socket, BackendKind::DesktopApp));
    }
    let daemon_socket = default_socket_path();
    if probe_socket(&daemon_socket).await {
        return Some((daemon_socket, BackendKind::Daemon));
    }
    None
}

pub async fn probe_socket(socket_path: &std::path::Path) -> bool {
    tokio::time::timeout(
        std::time::Duration::from_millis(800),
        request::<String>(socket_path.to_path_buf(), "daemon.status", IpcParams::Empty),
    )
    .await
    .is_ok_and(|res| res.is_ok())
}

pub async fn request<T: for<'de> Deserialize<'de>>(
    socket_path: PathBuf,
    method: &str,
    params: IpcParams,
) -> Result<T> {
    let mut stream = UnixStream::connect(&socket_path)
        .await
        .with_context(|| format!("connect {}", socket_path.display()))?;
    let request = IpcRequest {
        id: 1,
        method: method.to_string(),
        params: serde_json::to_value(params)?,
    };
    stream
        .write_all(format!("{}\n", serde_json::to_string(&request)?).as_bytes())
        .await?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    if line.is_empty() {
        anyhow::bail!(
            "empty IPC response from {} for method {}",
            socket_path.display(),
            method
        );
    }
    let response: IpcResponse = serde_json::from_str(&line)?;
    if let Some(error) = response.error {
        anyhow::bail!(error);
    }
    serde_json::from_value(response.result.unwrap_or(serde_json::Value::Null)).map_err(Into::into)
}

pub async fn listen(socket_path: PathBuf) -> Result<UnixListener> {
    bind_socket(socket_path, false).await
}

pub async fn listen_private(socket_path: PathBuf) -> Result<UnixListener> {
    bind_socket(socket_path, true).await
}

async fn bind_socket(socket_path: PathBuf, tighten_parent: bool) -> Result<UnixListener> {
    if socket_path.exists() {
        match UnixStream::connect(&socket_path).await {
            Ok(_) => anyhow::bail!(
                "fluxion IPC socket is already active at {}",
                socket_path.display()
            ),
            Err(_) => {
                let _ = tokio::fs::remove_file(&socket_path).await;
            }
        }
    }
    if let Some(parent) = socket_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
        #[cfg(unix)]
        if tighten_parent {
            use std::os::unix::fs::PermissionsExt;
            let _ =
                tokio::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700)).await;
        }
    }
    let listener = UnixListener::bind(&socket_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ =
            tokio::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600)).await;
    }
    Ok(listener)
}

pub type MutationHook = Arc<dyn Fn() + Send + Sync>;

pub async fn serve_listener(
    listener: UnixListener,
    core: Arc<FluxionCore>,
    kind: BackendKind,
    shutdown: Option<CancellationToken>,
    on_mutation: Option<MutationHook>,
) -> Result<()> {
    loop {
        match &shutdown {
            Some(token) => {
                tokio::select! {
                    accepted = listener.accept() => {
                        let (stream, _) = accepted?;
                        spawn_client(core.clone(), stream, kind, Some(token.clone()), on_mutation.clone());
                    }
                    () = token.cancelled() => break,
                }
            }
            None => {
                let (stream, _) = listener.accept().await?;
                spawn_client(core.clone(), stream, kind, None, on_mutation.clone());
            }
        }
    }
    Ok(())
}

fn spawn_client(
    core: Arc<FluxionCore>,
    stream: UnixStream,
    kind: BackendKind,
    shutdown: Option<CancellationToken>,
    on_mutation: Option<MutationHook>,
) {
    tokio::spawn(async move {
        if let Err(error) = handle_client(core, stream, kind, shutdown, on_mutation).await {
            tracing::warn!(%error, "IPC client failed");
        }
    });
}

pub async fn handle_client(
    core: Arc<FluxionCore>,
    stream: UnixStream,
    kind: BackendKind,
    shutdown: Option<CancellationToken>,
    on_mutation: Option<MutationHook>,
) -> Result<()> {
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read);
    let mut line = String::new();
    while reader.read_line(&mut line).await? > 0 {
        let request: IpcRequest = match serde_json::from_str(&line) {
            Ok(request) => request,
            Err(error) => {
                let response = IpcResponse {
                    id: 0,
                    result: None,
                    error: Some(format!("invalid request: {error}")),
                };
                write
                    .write_all(format!("{}\n", serde_json::to_string(&response)?).as_bytes())
                    .await?;
                line.clear();
                continue;
            }
        };
        if request.method == "events.subscribe" {
            stream_events(core.clone(), request.id, &mut write).await?;
            break;
        }
        let should_shutdown = request.method == "daemon.stop" && shutdown.is_some();
        let needs_refresh = matches!(
            request.method.as_str(),
            "task.delete" | "task.clear_finished" | "task.limits"
        );
        let response = dispatch(core.clone(), request, kind, shutdown.clone()).await;
        if needs_refresh
            && response.error.is_none()
            && let Some(hook) = &on_mutation
        {
            hook();
        }
        write
            .write_all(format!("{}\n", serde_json::to_string(&response)?).as_bytes())
            .await?;
        if should_shutdown {
            break;
        }
        line.clear();
    }
    Ok(())
}

pub async fn dispatch(
    core: Arc<FluxionCore>,
    request: IpcRequest,
    kind: BackendKind,
    shutdown: Option<CancellationToken>,
) -> IpcResponse {
    let result = match request.method.as_str() {
        "task.create" => match create_params(request.params) {
            Ok(input) => core.create_task(input).await.map(json).map_err(to_string),
            Err(error) => Err(error),
        },
        "task.start" => {
            task_id_call(&core, request.params, |core, task_id| async move {
                core.start_task(task_id).await
            })
            .await
        }
        "task.pause" => {
            task_id_call(&core, request.params, |core, task_id| async move {
                core.pause_task(task_id).await
            })
            .await
        }
        "task.stop" => {
            task_id_call(&core, request.params, |core, task_id| async move {
                core.stop_task(task_id).await
            })
            .await
        }
        "task.delete" => match parse_params::<IpcParams>(request.params) {
            Ok(IpcParams::DeleteTask {
                task_id,
                delete_files,
            }) => core
                .delete_task(task_id, delete_files)
                .await
                .map(json)
                .map_err(to_string),
            Ok(_) => Err("invalid params".to_string()),
            Err(error) => Err(error),
        },
        "task.limits" => match parse_params::<IpcParams>(request.params) {
            Ok(IpcParams::TaskLimits { task_id, limits }) => core
                .update_task_limits(task_id, limits)
                .await
                .map(json)
                .map_err(to_string),
            Ok(_) => Err("invalid params".to_string()),
            Err(error) => Err(error),
        },
        "task.pause_all" => core.pause_all().await.map(json).map_err(to_string),
        "task.start_all" => core.start_all().await.map(json).map_err(to_string),
        "task.clear_finished" => match parse_params::<IpcParams>(request.params) {
            Ok(IpcParams::ClearFinished { delete_files }) => core
                .clear_finished(delete_files)
                .await
                .map(json)
                .map_err(to_string),
            Ok(IpcParams::Empty) => core
                .clear_finished(false)
                .await
                .map(json)
                .map_err(to_string),
            Ok(_) => Err("invalid params".to_string()),
            Err(error) => Err(error),
        },
        "task.list" => match parse_params::<IpcParams>(request.params) {
            Ok(IpcParams::TaskFilter(filter)) => {
                core.list_tasks(filter).await.map(json).map_err(to_string)
            }
            Ok(IpcParams::Empty) => core
                .list_tasks(TaskFilter::default())
                .await
                .map(json)
                .map_err(to_string),
            Ok(_) => Err("invalid params".to_string()),
            Err(error) => Err(error),
        },
        "task.get" => match parse_params::<IpcParams>(request.params) {
            Ok(IpcParams::TaskId { task_id }) => core
                .get_task(task_id)
                .await
                .map(|task| task.map(|detail| detail.redacted()))
                .map(json)
                .map_err(to_string),
            Ok(_) => Err("invalid params".to_string()),
            Err(error) => Err(error),
        },
        "task.bt_state" => match parse_params::<IpcParams>(request.params) {
            Ok(IpcParams::TaskId { task_id }) => core
                .get_task_state(task_id)
                .await
                .map(json)
                .map_err(to_string),
            Ok(_) => Err("invalid params".to_string()),
            Err(error) => Err(error),
        },
        "bt.preview_magnet" => match parse_params::<IpcParams>(request.params) {
            Ok(IpcParams::MagnetPreview { magnet }) => core
                .resolve_magnet_preview(magnet)
                .await
                .map(json)
                .map_err(to_string),
            Ok(_) => Err("invalid params".to_string()),
            Err(error) => Err(error),
        },
        "settings.get" => core
            .get_settings()
            .await
            .map(redact_settings)
            .map(json)
            .map_err(to_string),
        "settings.update" => match parse_params::<IpcParams>(request.params) {
            Ok(IpcParams::Settings(settings)) => core
                .update_settings(*settings)
                .await
                .map(json)
                .map_err(to_string),
            Ok(_) => Err("invalid params".to_string()),
            Err(error) => Err(error),
        },
        "settings.patch" => match parse_params::<IpcParams>(request.params) {
            Ok(IpcParams::SettingsPatch(patch)) => match core.get_settings().await {
                Ok(mut current) => {
                    if let Some(download_limit) = patch.download_limit {
                        current.download_limit = download_limit;
                    }
                    if let Some(upload_limit) = patch.upload_limit {
                        current.upload_limit = upload_limit;
                    }
                    if let Some(use_system_proxy) = patch.use_system_proxy {
                        current.use_system_proxy = use_system_proxy;
                    }
                    core.update_settings(current)
                        .await
                        .map(json)
                        .map_err(to_string)
                }
                Err(error) => Err(error.to_string()),
            },
            Ok(_) => Err("invalid params".to_string()),
            Err(error) => Err(error),
        },
        "daemon.status" => Ok(json("running")),
        "daemon.info" => Ok(json(BackendInfo {
            kind,
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        })),
        "daemon.stop" => match shutdown {
            Some(token) => {
                token.cancel();
                Ok(json("stopping"))
            }
            None => Err("cannot stop Fluxion desktop app via daemon.stop".to_string()),
        },
        _ => Err(format!("unknown method {}", request.method)),
    };

    match result {
        Ok(value) => IpcResponse {
            id: request.id,
            result: Some(value),
            error: None,
        },
        Err(error) => IpcResponse {
            id: request.id,
            result: None,
            error: Some(error),
        },
    }
}

fn redact_settings(mut settings: SettingsSnapshot) -> SettingsSnapshot {
    settings.bt_trackers = settings
        .bt_trackers
        .iter()
        .map(fluxion_core::redact_url)
        .collect();
    settings
}

async fn task_id_call<F, Fut>(
    core: &Arc<FluxionCore>,
    params: serde_json::Value,
    f: F,
) -> Result<serde_json::Value, String>
where
    F: FnOnce(Arc<FluxionCore>, TaskId) -> Fut,
    Fut: std::future::Future<Output = fluxion_core::Result<()>>,
{
    let params: IpcParams = serde_json::from_value(params).map_err(|error| error.to_string())?;
    match params {
        IpcParams::TaskId { task_id } => f(core.clone(), task_id)
            .await
            .map(json)
            .map_err(|error| error.to_string()),
        _ => Err("invalid params".to_string()),
    }
}

pub fn create_params(value: serde_json::Value) -> Result<CreateTaskInput, String> {
    if value.get("type").is_none() {
        return parse_params(value);
    }
    match parse_params(value)? {
        IpcParams::CreateTask(input) => Ok(*input),
        _ => Err("invalid params".into()),
    }
}

fn parse_params<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|error| error.to_string())
}

fn json<T: serde::Serialize>(value: T) -> serde_json::Value {
    serde_json::to_value(value).unwrap_or(serde_json::Value::Null)
}

fn to_string(error: impl std::fmt::Display) -> String {
    error.to_string()
}

async fn stream_events(
    core: Arc<FluxionCore>,
    id: u64,
    write: &mut tokio::net::unix::OwnedWriteHalf,
) -> Result<()> {
    let mut receiver = core.subscribe_events();
    loop {
        match receiver.recv().await {
            Ok(event) => {
                let response = IpcResponse {
                    id,
                    result: Some(json(event)),
                    error: None,
                };
                write
                    .write_all(format!("{}\n", serde_json::to_string(&response)?).as_bytes())
                    .await?;
            }
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
    Ok(())
}
