use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use fluxion_core::{
    BtStateSnapshot, DownloadKind, HeaderPair, SettingsSnapshot, TaskDetail, TaskFilter, TaskId,
    TaskRateLimit, TaskState, TaskSummary,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use url::Url;

use crate::{
    client::{
        BackendClient, DownloadOutcome, DownloadSpec, MAX_BT_PEERS_CAP, WaitOptions,
        default_downloads_dir, parse_header_strings, resolved_output_path, start_and_maybe_wait,
        wait_for_task,
    },
    ipc::{BackendInfo, IpcParams, SettingsPatch, request},
};

const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const FALLBACK_PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framing {
    Newline,
    ContentLength,
}

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i32,
    message: String,
}

impl JsonRpcResponse {
    fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    fn err(id: Value, code: i32, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
            }),
        }
    }
}

pub async fn serve_stdio(client: BackendClient) -> Result<()> {
    let stdin = tokio::io::BufReader::new(tokio::io::stdin());
    let stdout = tokio::io::stdout();
    serve_stream(client, stdin, stdout).await
}

pub async fn serve_stream<R, W>(client: BackendClient, mut reader: R, mut writer: W) -> Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    while let Some((payload, framing)) = read_rpc_frame(&mut reader).await? {
        let parsed: Value = match serde_json::from_str(&payload) {
            Ok(val) => val,
            Err(error) => {
                let err =
                    JsonRpcResponse::err(Value::Null, -32700, format!("Parse error: {error}"));
                write_rpc_frame(&mut writer, &serde_json::to_value(err)?, framing).await?;
                continue;
            }
        };

        if let Some(batch) = parsed.as_array() {
            let mut responses = Vec::new();
            for item in batch {
                if let Some(resp) = handle_rpc_value(&client, item.clone()).await {
                    responses.push(serde_json::to_value(resp)?);
                }
            }
            if !responses.is_empty() {
                write_rpc_frame(&mut writer, &Value::Array(responses), framing).await?;
            }
        } else if let Some(resp) = handle_rpc_value(&client, parsed).await {
            write_rpc_frame(&mut writer, &serde_json::to_value(resp)?, framing).await?;
        }
    }
    Ok(())
}

async fn read_rpc_frame<R: AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<Option<(String, Framing)>> {
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Accept LSP-style Content-Length framing if an older client sends it.
        if let Some(rest) = trimmed
            .strip_prefix("Content-Length:")
            .or_else(|| trimmed.strip_prefix("content-length:"))
        {
            let length: usize = rest.trim().parse().context("invalid Content-Length")?;
            ensure!(length <= 16 * 1024 * 1024, "MCP frame exceeds 16 MiB");
            loop {
                let mut header_line = String::new();
                let read = reader.read_line(&mut header_line).await?;
                if read == 0 || header_line == "\r\n" || header_line == "\n" {
                    break;
                }
            }
            let mut body = vec![0_u8; length];
            reader.read_exact(&mut body).await?;
            return Ok(Some((String::from_utf8(body)?, Framing::ContentLength)));
        }
        return Ok(Some((trimmed.to_string(), Framing::Newline)));
    }
}

async fn write_rpc_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    value: &Value,
    framing: Framing,
) -> Result<()> {
    let serialized = serde_json::to_string(value)?;
    match framing {
        Framing::Newline => {
            writer.write_all(serialized.as_bytes()).await?;
            writer.write_all(b"\n").await?;
        }
        Framing::ContentLength => {
            let header = format!("Content-Length: {}\r\n\r\n", serialized.len());
            writer.write_all(header.as_bytes()).await?;
            writer.write_all(serialized.as_bytes()).await?;
        }
    }
    writer.flush().await?;
    Ok(())
}

async fn handle_rpc_value(client: &BackendClient, raw: Value) -> Option<JsonRpcResponse> {
    let req: JsonRpcRequest = match serde_json::from_value(raw) {
        Ok(req) => req,
        Err(error) => {
            return Some(JsonRpcResponse::err(
                Value::Null,
                -32600,
                format!("Invalid Request: {error}"),
            ));
        }
    };

    // JSON-RPC notifications omit `id` and never expect a response.
    let id = req.id?;

    match req.method.as_str() {
        "initialize" => {
            let requested = req
                .params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(FALLBACK_PROTOCOL_VERSION);
            let negotiated = SUPPORTED_PROTOCOL_VERSIONS
                .iter()
                .copied()
                .find(|&v| v == requested)
                .unwrap_or(FALLBACK_PROTOCOL_VERSION);
            Some(JsonRpcResponse::ok(
                id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "fluxion",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "instructions": "Use Fluxion for high-speed multi-threaded segmented downloads (HTTP/HTTPS with Range detection and dynamic work-stealing, BitTorrent magnets/.torrent, FTP, and SFTP). Prefer `fluxion_download` with `max_connections` 16-32 for single large artifacts and `fluxion_batch_download` for downloading multiple files concurrently. Sensitive headers (Authorization, Cookie, API keys) are automatically isolated in macOS Keychain and redacted from outputs."
                }),
            ))
        }
        "ping" => Some(JsonRpcResponse::ok(id, json!({}))),
        "tools/list" => Some(JsonRpcResponse::ok(
            id,
            json!({ "tools": tool_definitions() }),
        )),
        "tools/call" => Some(handle_tool_call(client, id, req.params).await),
        "resources/list" => Some(JsonRpcResponse::ok(
            id,
            json!({
                "resources": [
                    {
                        "uri": "fluxion://status",
                        "name": "Fluxion Backend Status",
                        "description": "Active Fluxion backend (Desktop App or Daemon), task counts, and transfer limits.",
                        "mimeType": "application/json"
                    },
                    {
                        "uri": "fluxion://tasks",
                        "name": "Fluxion Download Tasks",
                        "description": "Redacted list of all active, queued, paused, and completed download tasks.",
                        "mimeType": "application/json"
                    },
                    {
                        "uri": "fluxion://settings",
                        "name": "Fluxion Transfer Settings",
                        "description": "Global download/upload speed limits and system proxy configuration.",
                        "mimeType": "application/json"
                    }
                ]
            }),
        )),
        "resources/read" => match read_resource(client, &req.params).await {
            Ok(payload) => Some(JsonRpcResponse::ok(id, payload)),
            Err(error) => Some(JsonRpcResponse::err(id, -32602, error.to_string())),
        },
        "prompts/list" => Some(JsonRpcResponse::ok(id, json!({ "prompts": [] }))),
        other => Some(JsonRpcResponse::err(
            id,
            -32601,
            format!("Method not found: {other}"),
        )),
    }
}

async fn read_resource(client: &BackendClient, params: &Value) -> Result<Value> {
    let uri = params
        .get("uri")
        .and_then(Value::as_str)
        .context("missing 'uri' parameter")?;
    let (socket, kind) = client.ensure_backend().await?;
    let content = match uri {
        "fluxion://status" => {
            let info: Option<BackendInfo> =
                request(socket.clone(), "daemon.info", IpcParams::Empty)
                    .await
                    .ok();
            let tasks: Vec<TaskSummary> = request(
                socket.clone(),
                "task.list",
                IpcParams::TaskFilter(TaskFilter::default()),
            )
            .await?;
            let settings: SettingsSnapshot =
                request(socket, "settings.get", IpcParams::Empty).await?;
            let active = tasks
                .iter()
                .filter(|t| {
                    matches!(
                        t.state,
                        TaskState::Downloading
                            | TaskState::Resolving
                            | TaskState::Verifying
                            | TaskState::Seeding
                    )
                })
                .count();
            let completed = tasks
                .iter()
                .filter(|t| t.state == TaskState::Completed)
                .count();
            json!({
                "backend": kind,
                "backend_info": info,
                "total_tasks": tasks.len(),
                "active_tasks": active,
                "completed_tasks": completed,
                "download_limit_bps": settings.download_limit,
                "upload_limit_bps": settings.upload_limit,
                "use_system_proxy": settings.use_system_proxy
            })
        }
        "fluxion://tasks" => {
            let tasks: Vec<TaskSummary> = request(
                socket,
                "task.list",
                IpcParams::TaskFilter(TaskFilter::default()),
            )
            .await?;
            serde_json::to_value(tasks)?
        }
        "fluxion://settings" => {
            let settings: SettingsSnapshot =
                request(socket, "settings.get", IpcParams::Empty).await?;
            serde_json::to_value(settings)?
        }
        _ => bail!("unknown resource URI: {uri}"),
    };
    Ok(json!({
        "contents": [{
            "uri": uri,
            "mimeType": "application/json",
            "text": serde_json::to_string_pretty(&content)?
        }]
    }))
}

async fn handle_tool_call(client: &BackendClient, id: Value, params: Value) -> JsonRpcResponse {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return JsonRpcResponse::err(id, -32602, "tools/call requires a string 'name'");
    };
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let execution = match name {
        "fluxion_download" => tool_download(client, args).await,
        "fluxion_batch_download" => tool_batch_download(client, args).await,
        "fluxion_wait_task" => tool_wait_task(client, args).await,
        "fluxion_list_tasks" => tool_list_tasks(client, args).await,
        "fluxion_get_task" => tool_get_task(client, args).await,
        "fluxion_control_task" => tool_control_task(client, args).await,
        "fluxion_configure_settings" => tool_configure_settings(client, args).await,
        unknown => return JsonRpcResponse::err(id, -32602, format!("Unknown tool: {unknown}")),
    };

    match execution {
        Ok((value, is_error)) => {
            let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
            JsonRpcResponse::ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "isError": is_error
                }),
            )
        }
        Err(error) => {
            let payload = json!({
                "error": error.to_string()
            });
            JsonRpcResponse::ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": serde_json::to_string_pretty(&payload).unwrap() }],
                    "isError": true
                }),
            )
        }
    }
}

#[derive(Debug, Deserialize)]
struct DownloadToolArgs {
    url: String,
    #[serde(default)]
    save_dir: Option<PathBuf>,
    #[serde(default)]
    file_name: Option<String>,
    #[serde(default)]
    max_connections: Option<u32>,
    #[serde(default)]
    min_split_size_bytes: Option<u64>,
    #[serde(default)]
    headers: Option<HeadersInput>,
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    private_key_path: Option<PathBuf>,
    #[serde(default)]
    private_key_passphrase: Option<String>,
    #[serde(default)]
    download_limit_bps: Option<u64>,
    #[serde(default)]
    upload_limit_bps: Option<u64>,
    #[serde(default)]
    proxy: Option<String>,
    #[serde(default)]
    expected_sha256: Option<String>,
    #[serde(default)]
    compute_sha256: Option<bool>,
    #[serde(default)]
    wait: Option<bool>,
    #[serde(default)]
    wait_timeout_secs: Option<u64>,
    #[serde(default)]
    selected_files: Option<Vec<u32>>,
    #[serde(default)]
    trackers: Option<Vec<String>>,
    #[serde(default)]
    share_ratio_limit: Option<f64>,
    #[serde(default)]
    enable_seeding: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum HeadersInput {
    Map(BTreeMap<String, String>),
    List(Vec<String>),
}

impl HeadersInput {
    fn into_pairs(self) -> Result<Vec<HeaderPair>> {
        match self {
            Self::Map(map) => {
                let formatted: Vec<String> =
                    map.into_iter().map(|(k, v)| format!("{k}: {v}")).collect();
                parse_header_strings(&formatted)
            }
            Self::List(list) => parse_header_strings(&list),
        }
    }
}

async fn tool_download(client: &BackendClient, args: Value) -> Result<(Value, bool)> {
    let parsed: DownloadToolArgs =
        serde_json::from_value(args).context("invalid fluxion_download arguments")?;
    let wait = parsed.wait.unwrap_or(true);
    let wait_timeout_secs = parsed.wait_timeout_secs.unwrap_or(120).clamp(1, 3600);
    let expected_sha256 = parsed.expected_sha256.clone();
    let compute_sha256 = parsed.compute_sha256.unwrap_or(false);
    let spec = into_download_spec(parsed, None, None)?;

    let outcome = start_and_maybe_wait(
        client,
        spec,
        wait,
        WaitOptions {
            timeout: Some(Duration::from_secs(wait_timeout_secs)),
            expected_sha256,
            compute_sha256,
        },
    )
    .await?;

    let is_error = outcome.state == TaskState::Failed;
    let mut out = serde_json::to_value(&outcome)?;
    if outcome.timed_out
        && let Some(obj) = out.as_object_mut()
    {
        obj.insert(
            "next_action".to_string(),
            json!("Download is still running at full speed in Fluxion. Call `fluxion_wait_task` with this `task_id` to continue waiting."),
        );
    }
    Ok((out, is_error))
}

fn into_download_spec(
    parsed: DownloadToolArgs,
    fallback_dir: Option<&Path>,
    fallback_connections: Option<u32>,
) -> Result<DownloadSpec> {
    let save_dir = parsed
        .save_dir
        .or_else(|| fallback_dir.map(Path::to_path_buf))
        .unwrap_or_else(default_downloads_dir);
    let headers = match parsed.headers {
        Some(h) => h.into_pairs()?,
        None => Vec::new(),
    };
    let trackers = parsed
        .trackers
        .unwrap_or_default()
        .into_iter()
        .map(|raw| Url::parse(&raw).with_context(|| format!("invalid tracker URL: {raw}")))
        .collect::<Result<Vec<_>>>()?;
    Ok(DownloadSpec {
        source: parsed.url,
        save_dir,
        file_name: parsed.file_name,
        max_connections: parsed.max_connections.or(fallback_connections),
        min_split_size: parsed.min_split_size_bytes,
        headers,
        username: parsed.username,
        password: parsed.password,
        private_key_path: parsed.private_key_path,
        private_key_passphrase: parsed.private_key_passphrase,
        download_limit_bps: parsed.download_limit_bps,
        upload_limit_bps: parsed.upload_limit_bps,
        proxy: parsed.proxy,
        selected_files: parsed.selected_files.unwrap_or_default(),
        trackers,
        share_ratio_limit: parsed.share_ratio_limit,
        enable_seeding: parsed.enable_seeding,
    })
}

#[derive(Debug, Deserialize)]
struct BatchDownloadArgs {
    downloads: Vec<DownloadToolArgs>,
    #[serde(default)]
    default_save_dir: Option<PathBuf>,
    #[serde(default)]
    default_max_connections: Option<u32>,
    #[serde(default)]
    wait: Option<bool>,
    #[serde(default)]
    wait_timeout_secs: Option<u64>,
}

async fn tool_batch_download(client: &BackendClient, args: Value) -> Result<(Value, bool)> {
    let parsed: BatchDownloadArgs =
        serde_json::from_value(args).context("invalid fluxion_batch_download arguments")?;
    ensure!(
        !parsed.downloads.is_empty(),
        "downloads array must contain at least one item"
    );
    ensure!(
        parsed.downloads.len() <= 64,
        "batch download supports at most 64 items per call"
    );
    let wait = parsed.wait.unwrap_or(true);
    let timeout = Duration::from_secs(parsed.wait_timeout_secs.unwrap_or(180).clamp(1, 3600));
    let batch_started = Instant::now();

    let mut handles = tokio::task::JoinSet::new();
    for (idx, item) in parsed.downloads.into_iter().enumerate() {
        let expected_sha256 = item.expected_sha256.clone();
        let compute_sha256 = item.compute_sha256.unwrap_or(false);
        let spec = into_download_spec(
            item,
            parsed.default_save_dir.as_deref(),
            parsed.default_max_connections,
        )?;
        let client = client.clone();
        handles.spawn(async move {
            let res = start_and_maybe_wait(
                &client,
                spec,
                wait,
                WaitOptions {
                    timeout: Some(timeout),
                    expected_sha256,
                    compute_sha256,
                },
            )
            .await;
            (idx, res)
        });
    }

    let mut indexed_results: Vec<(usize, Result<DownloadOutcome>)> = Vec::new();
    while let Some(joined) = handles.join_next().await {
        indexed_results.push(joined.context("batch download worker panicked")?);
    }
    indexed_results.sort_by_key(|(idx, _)| *idx);

    let mut items = Vec::with_capacity(indexed_results.len());
    let mut completed = 0_usize;
    let mut failed = 0_usize;
    let mut in_progress = 0_usize;
    let mut total_downloaded_bytes = 0_u64;

    for (_, res) in indexed_results {
        match res {
            Ok(outcome) => {
                total_downloaded_bytes += outcome.downloaded_bytes;
                match outcome.state {
                    TaskState::Completed | TaskState::Seeding => completed += 1,
                    TaskState::Failed => failed += 1,
                    _ => in_progress += 1,
                }
                items.push(serde_json::to_value(outcome)?);
            }
            Err(err) => {
                failed += 1;
                items.push(json!({
                    "state": "Failed",
                    "error": err.to_string()
                }));
            }
        }
    }

    let elapsed = batch_started.elapsed();
    let aggregate_bps = if total_downloaded_bytes > 0 && elapsed.as_secs_f64() > 0.000_5 {
        Some((total_downloaded_bytes as f64 / elapsed.as_secs_f64()) as u64)
    } else {
        None
    };

    let summary = json!({
        "completed": completed,
        "failed": failed,
        "in_progress": in_progress,
        "total_downloaded_bytes": total_downloaded_bytes,
        "elapsed_ms": elapsed.as_millis() as u64,
        "aggregate_bytes_per_second": aggregate_bps,
        "items": items
    });
    Ok((summary, failed > 0))
}

#[derive(Debug, Deserialize)]
struct WaitTaskArgs {
    task_id: TaskId,
    #[serde(default)]
    timeout_secs: Option<u64>,
    #[serde(default)]
    expected_sha256: Option<String>,
    #[serde(default)]
    compute_sha256: Option<bool>,
}

async fn tool_wait_task(client: &BackendClient, args: Value) -> Result<(Value, bool)> {
    let parsed: WaitTaskArgs =
        serde_json::from_value(args).context("invalid fluxion_wait_task arguments")?;
    let existing: Option<TaskDetail> = client
        .call(
            "task.get",
            IpcParams::TaskId {
                task_id: parsed.task_id,
            },
        )
        .await?;
    let initial = existing
        .as_ref()
        .map(|d| d.task.downloaded_bytes)
        .unwrap_or(0);
    let timeout = Duration::from_secs(parsed.timeout_secs.unwrap_or(120).clamp(1, 3600));
    let outcome = wait_for_task(
        client,
        parsed.task_id,
        Instant::now(),
        initial,
        WaitOptions {
            timeout: Some(timeout),
            expected_sha256: parsed.expected_sha256,
            compute_sha256: parsed.compute_sha256.unwrap_or(false),
        },
    )
    .await?;
    let is_error = outcome.state == TaskState::Failed;
    Ok((serde_json::to_value(outcome)?, is_error))
}

#[derive(Debug, Default, Deserialize)]
struct ListTasksArgs {
    #[serde(default)]
    states: Vec<String>,
    #[serde(default)]
    kinds: Vec<String>,
}

async fn tool_list_tasks(client: &BackendClient, args: Value) -> Result<(Value, bool)> {
    let parsed: ListTasksArgs =
        serde_json::from_value(args).context("invalid fluxion_list_tasks arguments")?;
    let states = parsed
        .states
        .iter()
        .map(|s| parse_task_state(s))
        .collect::<Result<Vec<_>>>()?;
    let kinds = parsed
        .kinds
        .iter()
        .map(|k| parse_download_kind(k))
        .collect::<Result<Vec<_>>>()?;
    let (socket, backend) = client.ensure_backend().await?;
    let tasks: Vec<TaskSummary> = request(
        socket,
        "task.list",
        IpcParams::TaskFilter(TaskFilter { states, kinds }),
    )
    .await?;
    Ok((
        json!({
            "backend": backend,
            "count": tasks.len(),
            "tasks": tasks
        }),
        false,
    ))
}

#[derive(Debug, Deserialize)]
struct GetTaskArgs {
    task_id: TaskId,
}

async fn tool_get_task(client: &BackendClient, args: Value) -> Result<(Value, bool)> {
    let parsed: GetTaskArgs =
        serde_json::from_value(args).context("invalid fluxion_get_task arguments")?;
    let (socket, backend) = client.ensure_backend().await?;
    let detail: Option<TaskDetail> = request(
        socket.clone(),
        "task.get",
        IpcParams::TaskId {
            task_id: parsed.task_id,
        },
    )
    .await?;
    let Some(detail) = detail else {
        bail!("task {} not found", parsed.task_id);
    };
    let redacted = detail.redacted();
    let output_path = resolved_output_path(&redacted);
    let bt_state: Option<BtStateSnapshot> =
        if redacted.task.kind.download_kind() == DownloadKind::Bt {
            request(
                socket,
                "task.bt_state",
                IpcParams::TaskId {
                    task_id: parsed.task_id,
                },
            )
            .await
            .ok()
            .flatten()
        } else {
            None
        };
    Ok((
        json!({
            "backend": backend,
            "output_path": output_path,
            "detail": redacted,
            "bt_state": bt_state
        }),
        false,
    ))
}

#[derive(Debug, Deserialize)]
struct ControlTaskArgs {
    task_id: TaskId,
    action: String,
    #[serde(default)]
    delete_files: Option<bool>,
    #[serde(default)]
    download_limit_bps: Option<u64>,
    #[serde(default)]
    upload_limit_bps: Option<u64>,
}

async fn tool_control_task(client: &BackendClient, args: Value) -> Result<(Value, bool)> {
    let parsed: ControlTaskArgs =
        serde_json::from_value(args).context("invalid fluxion_control_task arguments")?;
    let (socket, backend) = client.ensure_backend().await?;
    let task_id = parsed.task_id;
    match parsed.action.to_ascii_lowercase().as_str() {
        "start" | "resume" => {
            let _: Value =
                request(socket.clone(), "task.start", IpcParams::TaskId { task_id }).await?;
        }
        "pause" => {
            let _: Value =
                request(socket.clone(), "task.pause", IpcParams::TaskId { task_id }).await?;
        }
        "stop" => {
            let _: Value =
                request(socket.clone(), "task.stop", IpcParams::TaskId { task_id }).await?;
        }
        "delete" => {
            let _: Value = request(
                socket,
                "task.delete",
                IpcParams::DeleteTask {
                    task_id,
                    delete_files: parsed.delete_files.unwrap_or(false),
                },
            )
            .await?;
            return Ok((
                json!({
                    "backend": backend,
                    "task_id": task_id,
                    "action": "delete",
                    "deleted": true,
                    "deleted_files": parsed.delete_files.unwrap_or(false)
                }),
                false,
            ));
        }
        "set_limits" | "limits" => {
            let limits = TaskRateLimit {
                download_bytes_per_second: parsed.download_limit_bps.filter(|&v| v > 0),
                upload_bytes_per_second: parsed.upload_limit_bps.filter(|&v| v > 0),
            };
            let _: Value = request(
                socket.clone(),
                "task.limits",
                IpcParams::TaskLimits { task_id, limits },
            )
            .await?;
        }
        other => bail!(
            "unsupported action '{other}' (expected start, resume, pause, stop, delete, or set_limits)"
        ),
    }

    let detail: Option<TaskDetail> =
        request(socket, "task.get", IpcParams::TaskId { task_id }).await?;
    Ok((
        json!({
            "backend": backend,
            "task_id": task_id,
            "action": parsed.action,
            "state": detail.as_ref().map(|d| &d.task.state)
        }),
        false,
    ))
}

#[derive(Debug, Default, Deserialize)]
struct ConfigureSettingsArgs {
    #[serde(default)]
    download_limit_bps: Option<u64>,
    #[serde(default)]
    upload_limit_bps: Option<u64>,
    #[serde(default)]
    use_system_proxy: Option<bool>,
}

async fn tool_configure_settings(client: &BackendClient, args: Value) -> Result<(Value, bool)> {
    let parsed: ConfigureSettingsArgs =
        serde_json::from_value(args).context("invalid fluxion_configure_settings arguments")?;
    let (socket, backend) = client.ensure_backend().await?;
    if parsed.download_limit_bps.is_some()
        || parsed.upload_limit_bps.is_some()
        || parsed.use_system_proxy.is_some()
    {
        let patch = SettingsPatch {
            download_limit: parsed
                .download_limit_bps
                .map(|bps| (bps > 0).then_some(bps)),
            upload_limit: parsed.upload_limit_bps.map(|bps| (bps > 0).then_some(bps)),
            use_system_proxy: parsed.use_system_proxy,
        };
        let _: Value = request(
            socket.clone(),
            "settings.patch",
            IpcParams::SettingsPatch(patch),
        )
        .await?;
    }
    let current: SettingsSnapshot = request(socket, "settings.get", IpcParams::Empty).await?;
    Ok((
        json!({
            "backend": backend,
            "settings": current
        }),
        false,
    ))
}

fn parse_task_state(raw: &str) -> Result<TaskState> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "queued" => Ok(TaskState::Queued),
        "resolving" => Ok(TaskState::Resolving),
        "downloading" => Ok(TaskState::Downloading),
        "paused" => Ok(TaskState::Paused),
        "stopped" => Ok(TaskState::Stopped),
        "completed" => Ok(TaskState::Completed),
        "seeding" => Ok(TaskState::Seeding),
        "failed" => Ok(TaskState::Failed),
        "verifying" => Ok(TaskState::Verifying),
        other => bail!("unknown task state '{other}'"),
    }
}

fn parse_download_kind(raw: &str) -> Result<DownloadKind> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "http" | "https" => Ok(DownloadKind::Http),
        "bt" | "bittorrent" | "torrent" | "magnet" => Ok(DownloadKind::Bt),
        "ftp" => Ok(DownloadKind::Ftp),
        "sftp" => Ok(DownloadKind::Sftp),
        other => bail!("unknown download kind '{other}'"),
    }
}

pub fn tool_definitions() -> Value {
    json!([
        {
            "name": "fluxion_download",
            "description": "High-speed multi-threaded file download using Fluxion. Automatically probes HTTP/HTTPS servers for Range support, opens up to 128 concurrent segmented connections (default 16) with lock-free 256 KiB buffered pwrite, dynamic work-stealing, and 256 KiB endgame tail-splitting to saturate network bandwidth. Also supports BitTorrent (magnet:? / .torrent with TCP+uTP, UPnP, and up to 512 peers, default 128), 32-way pipelined high-window SFTP, and FTP. Sensitive headers (Authorization, Cookie, API keys) are isolated in macOS Keychain and redacted.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": {
                        "type": "string",
                        "description": "Download URL (https://, http://, ftp://, sftp://, magnet:?) or absolute path to a .torrent file."
                    },
                    "save_dir": {
                        "type": "string",
                        "description": "Absolute destination directory path. Defaults to ~/Downloads."
                    },
                    "file_name": {
                        "type": "string",
                        "description": "Optional output filename. Auto-detected from Content-Disposition or URL when omitted."
                    },
                    "max_connections": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_BT_PEERS_CAP,
                        "description": "Concurrent connections/peers: HTTP/HTTPS supports 1..128 (default 16; use 32-64 for multi-GB files or high-latency links); BitTorrent supports 1..512 peers (default 128)."
                    },
                    "min_split_size_bytes": {
                        "type": "integer",
                        "minimum": 65536,
                        "default": 1048576,
                        "description": "Minimum byte size per segment (default 1048576 = 1 MiB, minimum 65536 = 64 KiB)."
                    },
                    "headers": {
                        "description": "Optional HTTP headers as an object {\"Authorization\": \"Bearer ...\", \"Referer\": \"...\"} or array of \"Name: value\" strings.",
                        "oneOf": [
                            { "type": "object", "additionalProperties": { "type": "string" } },
                            { "type": "array", "items": { "type": "string" } }
                        ]
                    },
                    "username": {
                        "type": "string",
                        "description": "Optional FTP/SFTP username."
                    },
                    "password": {
                        "type": "string",
                        "description": "Optional FTP/SFTP password (stored in Keychain, never logged)."
                    },
                    "private_key_path": {
                        "type": "string",
                        "description": "Optional SFTP SSH private key path."
                    },
                    "download_limit_bps": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Optional per-task download speed cap in bytes/sec (0 or omitted = unlimited full speed)."
                    },
                    "proxy": {
                        "type": "string",
                        "description": "Proxy routing policy: 'use_global' (default), 'system', 'direct', or custom proxy URL (http://... or socks5://...)."
                    },
                    "expected_sha256": {
                        "type": "string",
                        "description": "Optional 64-char hex SHA-256 checksum to verify the completed file on disk."
                    },
                    "compute_sha256": {
                        "type": "boolean",
                        "default": false,
                        "description": "When true, computes and returns the completed file's SHA-256 hex digest."
                    },
                    "wait": {
                        "type": "boolean",
                        "default": true,
                        "description": "Wait for the download to finish (up to wait_timeout_secs). Set false to dispatch asynchronously in the background."
                    },
                    "wait_timeout_secs": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 3600,
                        "default": 120,
                        "description": "Maximum seconds to wait in this tool call before returning live progress (the download keeps running in Fluxion)."
                    }
                },
                "required": ["url"]
            }
        },
        {
            "name": "fluxion_batch_download",
            "description": "Download multiple files concurrently at high speed using Fluxion's multi-threaded engine. Ideal for fetching multiple dataset shards, release archives, wheels, or model checkpoints in parallel.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "downloads": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 64,
                        "description": "List of files to download concurrently.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "url": { "type": "string" },
                                "save_dir": { "type": "string" },
                                "file_name": { "type": "string" },
                                "max_connections": { "type": "integer", "minimum": 1, "maximum": MAX_BT_PEERS_CAP },
                                "min_split_size_bytes": { "type": "integer", "minimum": 65536 },
                                "headers": {
                                    "oneOf": [
                                        { "type": "object", "additionalProperties": { "type": "string" } },
                                        { "type": "array", "items": { "type": "string" } }
                                    ]
                                },
                                "expected_sha256": { "type": "string" },
                                "compute_sha256": { "type": "boolean" }
                            },
                            "required": ["url"]
                        }
                    },
                    "default_save_dir": {
                        "type": "string",
                        "description": "Default absolute destination directory for items that omit save_dir."
                    },
                    "default_max_connections": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_BT_PEERS_CAP,
                        "default": 16,
                        "description": "Default concurrent connections per HTTP file (1..128) or BitTorrent swarm (1..512)."
                    },
                    "wait": {
                        "type": "boolean",
                        "default": true,
                        "description": "Wait for all batch tasks to complete up to wait_timeout_secs."
                    },
                    "wait_timeout_secs": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 3600,
                        "default": 180
                    }
                },
                "required": ["downloads"]
            }
        },
        {
            "name": "fluxion_wait_task",
            "description": "Wait for an in-progress Fluxion download task to complete (or until timeout_secs elapses) and optionally verify its SHA-256 checksum.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string", "description": "UUID of the Fluxion task." },
                    "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 3600, "default": 120 },
                    "expected_sha256": { "type": "string", "description": "Optional 64-char hex SHA-256 digest to verify." },
                    "compute_sha256": { "type": "boolean", "default": false }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "fluxion_list_tasks",
            "description": "List download tasks managed by Fluxion with optional state and protocol filters.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "states": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["Queued", "Resolving", "Downloading", "Paused", "Stopped", "Completed", "Seeding", "Failed", "Verifying"]
                        }
                    },
                    "kinds": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["Http", "Bt", "Ftp", "Sftp"]
                        }
                    }
                }
            }
        },
        {
            "name": "fluxion_get_task",
            "description": "Inspect redacted details, progress, output file path, and BitTorrent file/piece state for a specific Fluxion task.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string", "description": "UUID of the Fluxion task." }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "fluxion_control_task",
            "description": "Start, resume, pause, stop, delete, or update rate limits for an existing Fluxion download task.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string", "description": "UUID of the Fluxion task." },
                    "action": {
                        "type": "string",
                        "enum": ["start", "resume", "pause", "stop", "delete", "set_limits"]
                    },
                    "delete_files": {
                        "type": "boolean",
                        "default": false,
                        "description": "Only for action='delete': also remove the downloaded file from disk."
                    },
                    "download_limit_bps": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Only for action='set_limits': per-task download cap in bytes/sec (0 = unlimited)."
                    },
                    "upload_limit_bps": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Only for action='set_limits': per-task upload cap in bytes/sec (0 = unlimited)."
                    }
                },
                "required": ["task_id", "action"]
            }
        },
        {
            "name": "fluxion_configure_settings",
            "description": "Read or update Fluxion global transfer settings (global download/upload speed caps and system proxy usage). Set download_limit_bps=0 to ensure unlimited high-speed downloads.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "download_limit_bps": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Global download speed cap in bytes/sec (0 = clear limit for maximum speed)."
                    },
                    "upload_limit_bps": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Global upload speed cap in bytes/sec (0 = clear limit)."
                    },
                    "use_system_proxy": {
                        "type": "boolean",
                        "description": "Whether transfers follow the macOS system proxy by default."
                    }
                }
            }
        }
    ])
}

/// Build the `"mcpServers"` snippet pointing to the resolved local binary.
pub fn render_mcp_config_json(executable: &Path, use_subcommand: bool) -> Value {
    if use_subcommand {
        json!({
            "mcpServers": {
                "fluxion": {
                    "command": executable.to_string_lossy(),
                    "args": ["mcp"]
                }
            }
        })
    } else {
        json!({
            "mcpServers": {
                "fluxion": {
                    "command": executable.to_string_lossy(),
                    "args": []
                }
            }
        })
    }
}
