use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use async_trait::async_trait;
use fluxion_core::{
    DownloadEngine, DownloadKind, EngineContext, EngineExit, FluxionError, FluxionErrorKind,
    HeaderPair, HttpResourceMeta, HttpSegment, HttpSegmentState, HttpTaskConfig, PreparedTask,
    ProxyConfig, ProxyPolicy, Result, SECRET_HTTP_SOURCE_URL, SECRET_PROXY_URL, TaskControl,
    TaskId, TaskKind, TaskState,
};
use futures::StreamExt;
use reqwest::{
    Client, StatusCode,
    header::{CONTENT_RANGE, IF_RANGE, RANGE},
};
use tokio::io::AsyncWriteExt;
use tracing::{debug, warn};

use crate::{
    headers::build_headers,
    planner::plan_segments,
    probe::{ResourceProbe, http_status_error, network_error, parse_content_range, probe},
    writer::PositionedWriter,
};

pub struct HttpEngine {
    client: Client,
}

const SEGMENT_WRITE_BUFFER_SIZE: usize = 256 * 1024;
const ENDGAME_MIN_SPLIT_SIZE: u64 = 256 * 1024;
const SEGMENT_PROGRESS_PERSIST_INTERVAL: u64 = 4 * 1024 * 1024;
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(300);
const MAX_RETRIES: u8 = 5;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const READ_TIMEOUT: Duration = Duration::from_secs(45);
const CHUNK_IDLE_TIMEOUT: Duration = Duration::from_secs(20);

impl HttpEngine {
    pub fn new() -> Result<Self> {
        Ok(Self {
            client: build_client(HttpTaskConfig::DEFAULT_REDIRECT_LIMIT, None, false)?,
        })
    }

    /// Resolve the client for one task: honours the task's proxy policy (and
    /// the global "use system proxy" setting) plus its redirect limit. The
    /// shared default client is reused on the common direct/default path.
    async fn client_for(
        &self,
        ctx: &EngineContext,
        config: &HttpTaskConfig,
        policy: &ProxyPolicy,
    ) -> Result<Client> {
        let proxy = resolve_proxy(ctx, policy).await;
        if proxy.is_none() && config.redirect_limit == HttpTaskConfig::DEFAULT_REDIRECT_LIMIT {
            return Ok(self.client.clone());
        }
        let bypass_loopback = matches!(policy, ProxyPolicy::System | ProxyPolicy::UseGlobal);
        build_client(config.redirect_limit, proxy.as_ref(), bypass_loopback)
    }
}

fn effective_http_config(
    stored: &HttpTaskConfig,
    credentials: &fluxion_core::TaskCredentials,
) -> Result<HttpTaskConfig> {
    let mut config = stored.clone();
    if let Some(url) = credentials.extra.get(SECRET_HTTP_SOURCE_URL) {
        config.url = url::Url::parse(url).map_err(|error| {
            FluxionError::new(
                FluxionErrorKind::InvalidConfig,
                format!("stored HTTP source URL is invalid: {error}"),
            )
        })?;
    }
    Ok(config)
}

fn effective_proxy_policy(
    stored: &ProxyPolicy,
    credentials: &fluxion_core::TaskCredentials,
) -> Result<ProxyPolicy> {
    let mut policy = stored.clone();
    if let (ProxyPolicy::Custom(config), Some(url)) =
        (&mut policy, credentials.extra.get(SECRET_PROXY_URL))
    {
        config.url = url::Url::parse(url).map_err(|error| {
            FluxionError::new(
                FluxionErrorKind::InvalidConfig,
                format!("stored proxy URL is invalid: {error}"),
            )
        })?;
    }
    Ok(policy)
}

async fn resolve_proxy(ctx: &EngineContext, policy: &ProxyPolicy) -> Option<ProxyConfig> {
    match policy {
        ProxyPolicy::Direct => None,
        ProxyPolicy::Custom(config) => Some(config.clone()),
        ProxyPolicy::System => fluxion_platform::system_proxy().await.ok().flatten(),
        ProxyPolicy::UseGlobal => {
            let use_system = ctx
                .storage
                .get_settings()
                .await
                .map(|settings| settings.use_system_proxy)
                .unwrap_or(true);
            if use_system {
                fluxion_platform::system_proxy().await.ok().flatten()
            } else {
                None
            }
        }
    }
}

fn build_client(
    redirect_limit: u8,
    proxy: Option<&ProxyConfig>,
    bypass_loopback: bool,
) -> Result<Client> {
    let mut builder = Client::builder()
        .redirect(reqwest::redirect::Policy::limited(redirect_limit as usize))
        // Without these a black-holed connection pends forever and the
        // cancellation flag is never rechecked — pause/stop would hang.
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .tcp_nodelay(true)
        .tcp_keepalive(Some(Duration::from_secs(30)))
        .pool_max_idle_per_host(128);
    builder = match proxy {
        Some(config) => {
            let mut req_proxy = reqwest::Proxy::all(config.url.as_str()).map_err(network_error)?;
            if bypass_loopback {
                req_proxy = req_proxy.no_proxy(reqwest::NoProxy::from_string(
                    "localhost,127.0.0.1,::1,.local",
                ));
            }
            builder.proxy(req_proxy)
        }
        // Explicit direct: also ignore ambient env-var proxies.
        None => builder.no_proxy(),
    };
    builder.build().map_err(network_error)
}

/// Time-based progress-event throttle shared by all workers of one task
/// (design §3.4: aggregate progress every 250–500 ms).
///
/// Intermediate ticks run off the network critical path via a 1-permit
/// semaphore so workers never pause socket reads for SQLite `BEGIN IMMEDIATE`
/// transactions, while `force = true` drains any in-flight write before
/// persisting final authoritative progress.
#[derive(Clone)]
struct ProgressThrottle {
    last: Arc<std::sync::Mutex<Instant>>,
    inflight: Arc<tokio::sync::Semaphore>,
}

impl ProgressThrottle {
    fn new() -> Self {
        Self {
            last: Arc::new(std::sync::Mutex::new(
                Instant::now() - PROGRESS_EMIT_INTERVAL,
            )),
            inflight: Arc::new(tokio::sync::Semaphore::new(1)),
        }
    }

    fn ready(&self) -> bool {
        let mut last = self.last.lock().expect("progress throttle poisoned");
        if last.elapsed() >= PROGRESS_EMIT_INTERVAL {
            *last = Instant::now();
            true
        } else {
            false
        }
    }
}

async fn emit_progress(
    ctx: &EngineContext,
    throttle: &ProgressThrottle,
    task_id: TaskId,
    downloaded_bytes: u64,
    uploaded_bytes: u64,
    total_bytes: Option<u64>,
    force: bool,
) {
    if force {
        let _permit = throttle.inflight.acquire().await;
        if let Err(error) = ctx
            .progress(task_id, downloaded_bytes, uploaded_bytes, total_bytes)
            .await
        {
            warn!(?task_id, ?error, "failed to persist progress");
        }
        return;
    }
    if throttle.ready()
        && let Ok(permit) = throttle.inflight.clone().try_acquire_owned()
    {
        let ctx = ctx.clone();
        tokio::spawn(async move {
            let _permit = permit;
            if let Err(error) = ctx
                .progress(task_id, downloaded_bytes, uploaded_bytes, total_bytes)
                .await
            {
                warn!(?task_id, ?error, "failed to persist progress");
            }
        });
    }
}

/// Await a future, bailing out with `Cancelled` as soon as the task's token
/// fires — network waits must never outlive a pause/stop request.
async fn cancellable<T>(
    control: &TaskControl,
    fut: impl std::future::Future<Output = T>,
) -> Result<T> {
    let token = control.cancellation_token();
    tokio::select! {
        result = fut => Ok(result),
        _ = token.cancelled() => Err(FluxionError::cancelled()),
    }
}

fn retry_backoff(attempt: u8) -> Duration {
    // Exponential: 250ms, 500ms, 1s, 2s, 4s … capped at 10s.
    Duration::from_millis(250u64.saturating_mul(1 << u32::from(attempt.saturating_sub(1)).min(6)))
        .min(Duration::from_secs(10))
}

#[async_trait]
impl DownloadEngine for HttpEngine {
    fn kind(&self) -> DownloadKind {
        DownloadKind::Http
    }

    async fn prepare(&self, ctx: EngineContext, mut task: PreparedTask) -> Result<PreparedTask> {
        let TaskKind::Http(stored_config) = &task.task.kind else {
            return Err(FluxionError::new(
                FluxionErrorKind::InvalidConfig,
                "not an HTTP task",
            ));
        };
        let config = effective_http_config(stored_config, &task.credentials)?;
        let proxy = effective_proxy_policy(&task.task.proxy, &task.credentials)?;
        let mut headers = config.headers.clone();
        headers.extend(task.credentials.headers.clone());
        let mut previous_meta = ctx.storage.get_http_meta(task.task.id).await?;
        let client = self.client_for(&ctx, &config, &proxy).await?;
        let mut resource = tokio::select! {
            biased;
            _ = ctx.cancelled() => return Err(FluxionError::cancelled()),
            resource = probe(&client, &config, &headers) => resource?,
        };
        // A pinned final URL can deliberately keep its entire query in
        // SecretStore (browser handoff). Preserve that privacy in probe metadata
        // and resume comparisons, including nonstandard signed query names.
        if config.redirect_limit == 0 && stored_config.url.query().is_none() {
            resource.final_url.set_query(None);
        }
        if has_http_resume_state(&ctx, task.task.id, previous_meta.as_ref()).await? {
            // Requirements §4.2: when stored validators no longer match (or no
            // validator exists at all), the resume data cannot be trusted —
            // discard it and restart from zero instead of failing forever.
            let verdict = match validate_resume_meta(previous_meta.as_ref(), &resource) {
                Ok(()) if resume_has_validators(previous_meta.as_ref(), &resource) => Ok(()),
                Ok(()) => Err("no ETag/Last-Modified validator available".to_string()),
                Err(error) => Err(error.to_string()),
            };
            if let Err(reason) = verdict {
                warn!(task_id = ?task.task.id, %reason, "resume state invalid; restarting from zero");
                ctx.storage
                    .replace_http_segments(task.task.id, Vec::new())
                    .await?;
                if let Some(part) = previous_meta
                    .as_ref()
                    .and_then(|meta| meta.temp_path.clone())
                {
                    match tokio::fs::remove_file(&part).await {
                        Ok(()) => (),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                        Err(error) => return Err(error.into()),
                    }
                }
                previous_meta = None;
                let _ = ctx.progress(task.task.id, 0, 0, resource.total_bytes).await;
            }
        }
        let meta = HttpResourceMeta {
            final_url: fluxion_core::redact_url(&resource.final_url),
            etag: resource.etag.clone(),
            last_modified: resource.last_modified.clone(),
            content_length: resource.total_bytes,
            supports_ranges: resource.supports_ranges,
            temp_path: previous_meta.and_then(|meta| meta.temp_path),
        };
        ctx.storage.update_http_meta(task.task.id, meta).await?;
        task.task.total_bytes = resource.total_bytes;
        if task.task.file_name.is_none() {
            // Persist the decoded + sanitized name so the database always
            // matches the file the engine writes to disk (open/reveal/delete
            // resolve paths from the stored name).
            task.task.file_name = resource
                .file_name
                .or_else(|| {
                    resource
                        .final_url
                        .path_segments()
                        .and_then(|mut segments| segments.next_back())
                        .filter(|value| !value.is_empty())
                        .map(ToOwned::to_owned)
                })
                .or_else(|| Some("download".to_string()))
                .map(|name| {
                    fluxion_core::sanitize_file_name(&fluxion_core::percent_decode_lossy(&name))
                });
        } else if let Some(name) = &task.task.file_name {
            task.task.file_name = Some(fluxion_core::sanitize_file_name(name));
        }
        ctx.storage
            .update_metadata(
                task.task.id,
                task.task.file_name.clone(),
                task.task.total_bytes,
            )
            .await?;
        Ok(task)
    }

    async fn run(
        &self,
        ctx: EngineContext,
        task: PreparedTask,
        control: TaskControl,
    ) -> Result<EngineExit> {
        let TaskKind::Http(stored_config) = &task.task.kind else {
            return Err(FluxionError::new(
                FluxionErrorKind::InvalidConfig,
                "not an HTTP task",
            ));
        };
        let config = effective_http_config(stored_config, &task.credentials)?;
        let proxy = effective_proxy_policy(&task.task.proxy, &task.credentials)?;
        let file_name = task
            .task
            .file_name
            .clone()
            .unwrap_or_else(|| "download".to_string());
        tokio::fs::create_dir_all(&task.task.save_dir).await?;
        let output_path = task.task.save_dir.join(sanitize_file_name(&file_name));
        let part_path = part_path(&output_path);

        let mut headers = config.headers.clone();
        headers.extend(task.credentials.headers.clone());
        let total = task.task.total_bytes;
        let max_connections = config
            .max_connections
            .unwrap_or(HttpTaskConfig::DEFAULT_MAX_CONNECTIONS);
        let min_split_size = config
            .min_split_size
            .unwrap_or(HttpTaskConfig::DEFAULT_MIN_SPLIT_SIZE)
            .max(1);
        // When `min_split_size` was not explicitly constrained by the caller,
        // allow endgame work-stealing to split straggler tails down to 256 KiB
        // so one slow TCP connection never stalls the final megabyte.
        let endgame_split_size = config
            .min_split_size
            .unwrap_or(ENDGAME_MIN_SPLIT_SIZE)
            .min(min_split_size)
            .max(1);
        let existing_meta = ctx.storage.get_http_meta(task.task.id).await?;
        let worker_url = resolve_worker_url(&config, &task.credentials, existing_meta.as_ref());
        let segmented = existing_meta
            .as_ref()
            .is_some_and(|meta| meta.supports_ranges)
            && total
                .map(|total| total > min_split_size && max_connections > 1)
                .unwrap_or(false);
        let resume_validator = existing_meta.as_ref().and_then(http_resume_validator);
        ctx.storage
            .update_http_meta(
                task.task.id,
                HttpResourceMeta {
                    final_url: existing_meta
                        .as_ref()
                        .map(|meta| meta.final_url.clone())
                        .unwrap_or_else(|| config.url.clone()),
                    etag: existing_meta.as_ref().and_then(|meta| meta.etag.clone()),
                    last_modified: existing_meta
                        .as_ref()
                        .and_then(|meta| meta.last_modified.clone()),
                    content_length: task
                        .task
                        .total_bytes
                        .or_else(|| existing_meta.as_ref().and_then(|meta| meta.content_length)),
                    supports_ranges: existing_meta
                        .as_ref()
                        .map(|meta| meta.supports_ranges)
                        .unwrap_or(segmented),
                    temp_path: Some(part_path.clone()),
                },
            )
            .await?;

        let throttle = ProgressThrottle::new();
        let client = self.client_for(&ctx, &config, &proxy).await?;
        if segmented {
            let total = total.unwrap();
            if existing_len(&part_path).await? != total {
                // A missing or truncated preallocated file cannot satisfy stored offsets.
                ctx.storage
                    .replace_http_segments(task.task.id, Vec::new())
                    .await?;
            }
            let segments = self
                .segments_for_task(&ctx, task.task.id, total, max_connections, min_split_size)
                .await?;
            debug!(
                segments = segments.len(),
                max_connections, "starting segmented HTTP download"
            );
            fluxion_platform::preallocate(&part_path, total).await?;
            self.download_segmented(
                &client,
                &ctx,
                &task,
                &worker_url,
                &headers,
                control.clone(),
                &part_path,
                segments,
                total,
                max_connections,
                min_split_size,
                endgame_split_size,
                resume_validator.clone(),
                throttle.clone(),
            )
            .await?;
        } else {
            if !ctx
                .storage
                .list_http_segments(task.task.id)
                .await?
                .is_empty()
            {
                tokio::fs::File::create(&part_path).await?;
                ctx.storage
                    .replace_http_segments(task.task.id, Vec::new())
                    .await?;
            }
            // Single-connection path with its own retry loop: the download is
            // resumable (append + Range from the existing length), so each
            // attempt continues where the previous one ended.
            let mut attempts = 0_u8;
            loop {
                attempts += 1;
                match self
                    .download_single(
                        &client,
                        &ctx,
                        &task,
                        &worker_url,
                        &headers,
                        control.clone(),
                        &part_path,
                        resume_validator.as_deref(),
                        &throttle,
                    )
                    .await
                {
                    Ok(()) => break,
                    Err(error)
                        if attempts < MAX_RETRIES
                            && is_retryable(&error)
                            && !control.is_cancelled() =>
                    {
                        warn!(task_id = ?task.task.id, attempt = attempts, %error, "single download failed; retrying");
                        cancellable(&control, tokio::time::sleep(retry_backoff(attempts))).await?;
                    }
                    Err(error) => return Err(error),
                }
            }
        }

        if control.is_cancelled() {
            let _ = throttle.inflight.acquire().await;
            return Err(FluxionError::cancelled());
        }
        let _ = throttle.inflight.acquire().await;
        validate_size(&part_path, task.task.total_bytes).await?;
        tokio::fs::rename(&part_path, &output_path).await?;
        Ok(EngineExit::Completed {
            file_path: Some(output_path),
        })
    }
}

impl HttpEngine {
    #[allow(clippy::too_many_arguments)]
    async fn download_single(
        &self,
        client: &Client,
        ctx: &EngineContext,
        task: &PreparedTask,
        target_url: &url::Url,
        headers: &[HeaderPair],
        control: TaskControl,
        part_path: &Path,
        resume_validator: Option<&str>,
        throttle: &ProgressThrottle,
    ) -> Result<()> {
        let mut existing = existing_len(part_path).await?;
        let mut request = client
            .get(target_url.clone())
            .headers(build_headers(headers)?);
        if existing > 0 {
            request = request.header(RANGE, format!("bytes={existing}-"));
            if let Some(validator) = resume_validator {
                request = request.header(IF_RANGE, validator);
            }
        }
        let response = cancellable(&control, request.send())
            .await?
            .map_err(network_error)?;
        if existing > 0
            && response.status() == StatusCode::RANGE_NOT_SATISFIABLE
            && task.task.total_bytes == Some(existing)
        {
            emit_progress(
                ctx,
                throttle,
                task.task.id,
                existing,
                0,
                task.task.total_bytes,
                true,
            )
            .await;
            return Ok(());
        }
        if !response.status().is_success() {
            return Err(http_status_error(response.status()));
        }
        if existing > 0 && response.status() != StatusCode::PARTIAL_CONTENT {
            // Server ignored the Range header (200 with the full body).
            // Restart from zero rather than failing the task permanently.
            warn!(task_id = ?task.task.id, "server ignored resume Range; restarting single download from zero");
            tokio::fs::File::create(part_path).await?; // truncate
            existing = 0;
        } else if existing > 0 {
            validate_resume_content_range(
                response
                    .headers()
                    .get(CONTENT_RANGE)
                    .and_then(|value| value.to_str().ok()),
                existing,
                task.task.total_bytes,
            )?;
        }
        let total = task
            .task
            .total_bytes
            .or_else(|| response.content_length().map(|len| len + existing));
        let raw_file = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(part_path)
            .await?;
        let mut file = tokio::io::BufWriter::with_capacity(SEGMENT_WRITE_BUFFER_SIZE, raw_file);
        let mut downloaded = existing;
        let mut stream = response.bytes_stream();
        loop {
            let Some(chunk) = cancellable(&control, stream.next()).await? else {
                break;
            };
            if control.is_cancelled() {
                file.flush().await?;
                return Err(FluxionError::cancelled());
            }
            let chunk = chunk.map_err(network_error)?;
            control.acquire_download(chunk.len() as u64).await;
            file.write_all(&chunk).await?;
            downloaded += chunk.len() as u64;
            emit_progress(ctx, throttle, task.task.id, downloaded, 0, total, false).await;
        }
        file.flush().await?;
        if let Some(total) = total
            && downloaded < total
        {
            return Err(FluxionError::new(
                FluxionErrorKind::Network,
                format!("connection closed early: got {downloaded} of {total} bytes"),
            ));
        }
        emit_progress(ctx, throttle, task.task.id, downloaded, 0, total, true).await;
        Ok(())
    }

    async fn segments_for_task(
        &self,
        ctx: &EngineContext,
        task_id: TaskId,
        total: u64,
        max_connections: u16,
        min_split_size: u64,
    ) -> Result<Vec<HttpSegment>> {
        let existing = ctx.storage.list_http_segments(task_id).await?;
        if segments_cover_total(&existing, total) {
            return Ok(existing);
        }
        let segments = plan_segments(total, max_connections, min_split_size)
            .into_iter()
            .map(|plan| HttpSegment {
                index: plan.index as u32,
                start_byte: plan.start,
                end_byte: plan.end,
                downloaded_bytes: 0,
                state: HttpSegmentState::Pending,
                retry_count: 0,
                last_error: None,
            })
            .collect::<Vec<_>>();
        ctx.storage
            .replace_http_segments(task_id, segments.clone())
            .await?;
        Ok(segments)
    }

    #[allow(clippy::too_many_arguments)]
    async fn download_segmented(
        &self,
        client: &Client,
        ctx: &EngineContext,
        task: &PreparedTask,
        target_url: &url::Url,
        headers: &[HeaderPair],
        control: TaskControl,
        part_path: &Path,
        segments: Vec<HttpSegment>,
        total: u64,
        max_connections: u16,
        min_split_size: u64,
        endgame_split_size: u64,
        resume_validator: Option<String>,
        throttle: ProgressThrottle,
    ) -> Result<()> {
        let writer = PositionedWriter::open(part_path).await?;
        let completed = segments
            .iter()
            .map(|segment| segment.downloaded_bytes)
            .sum::<u64>();
        let downloaded = Arc::new(AtomicU64::new(completed));
        let coordinator = Arc::new(SegmentCoordinator::new(segments));
        let worker_slots = usize::from(max_connections.max(1));
        let mut handles = tokio::task::JoinSet::new();
        for _ in 0..worker_slots {
            let client = client.clone();
            let target_url = target_url.clone();
            let headers = headers.to_vec();
            let writer = writer.clone();
            let control = control.clone();
            let ctx = ctx.clone();
            let task_id = task.task.id;
            let downloaded = downloaded.clone();
            let coordinator = coordinator.clone();
            let resume_validator = resume_validator.clone();
            let throttle = throttle.clone();
            handles.spawn(async move {
                loop {
                    if control.is_cancelled() {
                        return Err(FluxionError::cancelled());
                    }
                    let Some((mut segment, bounds)) = coordinator
                        .acquire_work(&ctx, task_id, min_split_size, endgame_split_size)
                        .await?
                    else {
                        return Ok(());
                    };
                    let mut attempts = 0_u8;
                    loop {
                        attempts += 1;
                        match download_segment_once(
                            &client,
                            &target_url,
                            &headers,
                            writer.clone(),
                            control.clone(),
                            ctx.clone(),
                            task_id,
                            downloaded.clone(),
                            coordinator.clone(),
                            bounds.clone(),
                            total,
                            resume_validator.as_deref(),
                            &mut segment,
                            &throttle,
                        )
                        .await
                        {
                            Ok(()) => break,
                            Err(error)
                                if attempts < MAX_RETRIES
                                    && is_retryable(&error)
                                    && !control.is_cancelled() =>
                            {
                                segment.retry_count = u32::from(attempts);
                                segment.last_error = Some(error.to_string());
                                let _ = coordinator
                                    .persist_segment(&ctx, task_id, &mut segment, &bounds)
                                    .await;
                                warn!(
                                    ?task_id,
                                    segment = segment.index,
                                    attempt = attempts,
                                    %error,
                                    "segment failed; retrying"
                                );
                                cancellable(&control, tokio::time::sleep(retry_backoff(attempts)))
                                    .await?;
                            }
                            Err(error) => {
                                coordinator.mark_inactive(segment.index, &bounds).await;
                                return Err(error);
                            }
                        }
                    }
                }
            });
        }
        // Join in completion order so a stalled segment cannot hide a failed sibling.
        let mut first_error: Option<FluxionError> = None;
        while let Some(result) = handles.join_next().await {
            let outcome = match result {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(error),
                Err(join_error) => Some(FluxionError::new(
                    FluxionErrorKind::Unknown,
                    join_error.to_string(),
                )),
            };
            if let Some(error) = outcome {
                first_error = Some(error);
                // Let other workers finish any pending write and checkpoint it.
                control.cancellation_token().cancel();
                while handles.join_next().await.is_some() {}
                break;
            }
        }
        if let Some(error) = first_error {
            writer.flush().await?;
            return Err(error);
        }
        writer.flush().await?;
        emit_progress(ctx, &throttle, task.task.id, total, 0, Some(total), true).await;
        ctx.set_state(task.task.id, TaskState::Verifying).await?;
        Ok(())
    }
}

/// Byte bounds of a live segment shared between its owning worker and idle
/// sibling workers looking to steal the slow tail of the largest remaining range.
struct SegmentBounds {
    /// Next byte offset that the owning worker will accept into its write buffer.
    accepted_offset: u64,
    /// Inclusive last byte offset assigned to this segment (may be lowered by a
    /// stealer, never below `accepted_offset`).
    end_byte: u64,
    finished: bool,
}

struct ActiveSegmentSlot {
    segment: HttpSegment,
    bounds: Arc<std::sync::Mutex<SegmentBounds>>,
}

struct CoordinatorState {
    pending: VecDeque<HttpSegment>,
    active: Vec<ActiveSegmentSlot>,
    next_index: u32,
}

struct SegmentCoordinator {
    state: tokio::sync::Mutex<CoordinatorState>,
}

impl SegmentCoordinator {
    fn new(segments: Vec<HttpSegment>) -> Self {
        let next_index = segments
            .iter()
            .map(|segment| segment.index)
            .max()
            .map_or(0, |max_idx| max_idx.saturating_add(1));
        let pending = segments
            .into_iter()
            .filter(|segment| !segment.is_complete())
            .collect();
        Self {
            state: tokio::sync::Mutex::new(CoordinatorState {
                pending,
                active: Vec::new(),
                next_index,
            }),
        }
    }

    /// Pop a queued segment or dynamically split the second half of the active
    /// segment with the most remaining bytes. Prefers normal `min_split_size`
    /// splits first, then falls back to `endgame_split_size` so idle workers
    /// eliminate slow straggler tails instead of exiting early.
    async fn acquire_work(
        &self,
        ctx: &EngineContext,
        task_id: TaskId,
        min_split_size: u64,
        endgame_split_size: u64,
    ) -> Result<Option<(HttpSegment, Arc<std::sync::Mutex<SegmentBounds>>)>> {
        let mut state = self.state.lock().await;
        if let Some(segment) = state.pending.pop_front() {
            let bounds = Arc::new(std::sync::Mutex::new(SegmentBounds {
                accepted_offset: segment.next_offset(),
                end_byte: segment.end_byte,
                finished: false,
            }));
            state.active.push(ActiveSegmentSlot {
                segment: segment.clone(),
                bounds: bounds.clone(),
            });
            return Ok(Some((segment, bounds)));
        }

        let primary_splittable = min_split_size.max(1).saturating_mul(2);
        let endgame_splittable = endgame_split_size.max(1).saturating_mul(2);
        let mut best_slot: Option<(usize, u64)> = None;
        for (idx, slot) in state.active.iter().enumerate() {
            let guard = slot.bounds.lock().expect("segment bounds poisoned");
            if guard.finished || guard.accepted_offset > guard.end_byte {
                continue;
            }
            let remaining = guard.end_byte - guard.accepted_offset + 1;
            if remaining >= endgame_splittable
                && best_slot.is_none_or(|(_, best_rem)| remaining > best_rem)
            {
                best_slot = Some((idx, remaining));
            }
        }

        let Some((donor_idx, candidate_rem)) = best_slot else {
            return Ok(None);
        };
        let threshold = if candidate_rem >= primary_splittable {
            primary_splittable
        } else {
            endgame_splittable
        };

        let (split_start, old_end, new_donor_end) = {
            let mut guard = state.active[donor_idx]
                .bounds
                .lock()
                .expect("segment bounds poisoned");
            if guard.finished || guard.accepted_offset > guard.end_byte {
                return Ok(None);
            }
            let remaining = guard.end_byte - guard.accepted_offset + 1;
            if remaining < threshold {
                return Ok(None);
            }
            let half = remaining / 2;
            let split_start = guard.accepted_offset + half;
            let old_end = guard.end_byte;
            let new_donor_end = split_start - 1;
            guard.end_byte = new_donor_end;
            (split_start, old_end, new_donor_end)
        };

        state.active[donor_idx].segment.end_byte = new_donor_end;
        let donor_snapshot = state.active[donor_idx].segment.clone();

        let new_index = state.next_index;
        state.next_index = state.next_index.saturating_add(1);
        let stolen = HttpSegment {
            index: new_index,
            start_byte: split_start,
            end_byte: old_end,
            downloaded_bytes: 0,
            state: HttpSegmentState::Pending,
            retry_count: 0,
            last_error: None,
        };
        let stolen_bounds = Arc::new(std::sync::Mutex::new(SegmentBounds {
            accepted_offset: split_start,
            end_byte: old_end,
            finished: false,
        }));

        ctx.storage
            .update_http_segment(task_id, donor_snapshot)
            .await?;
        ctx.storage
            .update_http_segment(task_id, stolen.clone())
            .await?;

        debug!(
            ?task_id,
            donor = state.active[donor_idx].segment.index,
            stolen = new_index,
            split_start,
            old_end,
            "dynamically split slow/large HTTP segment"
        );
        state.active.push(ActiveSegmentSlot {
            segment: stolen.clone(),
            bounds: stolen_bounds.clone(),
        });
        Ok(Some((stolen, stolen_bounds)))
    }

    async fn persist_segment(
        &self,
        ctx: &EngineContext,
        task_id: TaskId,
        segment: &mut HttpSegment,
        bounds: &std::sync::Mutex<SegmentBounds>,
    ) -> Result<()> {
        let mut state = self.state.lock().await;
        {
            let mut guard = bounds.lock().expect("segment bounds poisoned");
            segment.end_byte = guard.end_byte;
            if segment.state == HttpSegmentState::Completed {
                guard.finished = true;
            } else {
                guard.accepted_offset = segment.next_offset();
            }
        }
        if segment.state == HttpSegmentState::Completed {
            state
                .active
                .retain(|slot| slot.segment.index != segment.index);
        } else if let Some(slot) = state
            .active
            .iter_mut()
            .find(|slot| slot.segment.index == segment.index)
        {
            slot.segment = segment.clone();
        }
        ctx.storage
            .update_http_segment(task_id, segment.clone())
            .await
    }

    async fn mark_inactive(&self, segment_index: u32, bounds: &std::sync::Mutex<SegmentBounds>) {
        let mut state = self.state.lock().await;
        bounds.lock().expect("segment bounds poisoned").finished = true;
        state
            .active
            .retain(|slot| slot.segment.index != segment_index);
    }
}

fn segments_cover_total(segments: &[HttpSegment], total: u64) -> bool {
    if segments.is_empty() || total == 0 {
        return false;
    }
    let mut ranges: Vec<(u64, u64)> = segments
        .iter()
        .map(|segment| (segment.start_byte, segment.end_byte))
        .collect();
    ranges.sort_unstable_by_key(|&(start, _)| start);
    if ranges[0].0 != 0 {
        return false;
    }
    for pair in ranges.windows(2) {
        if pair[0].0 > pair[0].1 || pair[0].1.checked_add(1) != Some(pair[1].0) {
            return false;
        }
    }
    let last = ranges[ranges.len() - 1];
    last.0 <= last.1 && last.1.checked_add(1) == Some(total)
}

#[allow(clippy::too_many_arguments)]
async fn flush_segment_buffer(
    writer: &PositionedWriter,
    segment: &mut HttpSegment,
    buf_offset: &mut u64,
    write_buf: &mut Vec<u8>,
    downloaded: &AtomicU64,
) -> Result<()> {
    if write_buf.is_empty() {
        return Ok(());
    }
    let pending_len = write_buf.len() as u64;
    let taken = std::mem::replace(write_buf, Vec::with_capacity(SEGMENT_WRITE_BUFFER_SIZE));
    match writer.write_at_reuse(*buf_offset, taken).await {
        Ok(reused) => {
            *write_buf = reused;
            *buf_offset += pending_len;
            segment.downloaded_bytes += pending_len;
            Ok(())
        }
        Err(error) => {
            downloaded.fetch_sub(pending_len, Ordering::Relaxed);
            Err(error)
        }
    }
}

/// Choose the fastest safe request URL for segment workers:
/// skip repeating 301/302 redirect round-trips across all 16-128 workers when
/// `final_url` is unredacted and either shares the original origin or carries
/// no sensitive auth/cookie headers that `reqwest` would strip cross-origin.
fn resolve_worker_url(
    config: &HttpTaskConfig,
    credentials: &fluxion_core::TaskCredentials,
    meta: Option<&HttpResourceMeta>,
) -> url::Url {
    let Some(meta) = meta else {
        return config.url.clone();
    };
    if meta.final_url == config.url {
        return config.url.clone();
    }
    let final_str = meta.final_url.as_str();
    if fluxion_core::url_has_sensitive_material(&config.url)
        || credentials.extra.contains_key(SECRET_HTTP_SOURCE_URL)
        || final_str.contains("<redacted>")
        || final_str.contains("%3Credacted%3E")
    {
        return config.url.clone();
    }
    let has_sensitive_headers = !credentials.headers.is_empty()
        || config
            .headers
            .iter()
            .any(|h| fluxion_core::is_sensitive_header(&h.name));
    if meta.final_url.origin() == config.url.origin() || !has_sensitive_headers {
        meta.final_url.clone()
    } else {
        config.url.clone()
    }
}

#[allow(clippy::too_many_arguments)]
async fn download_segment_once(
    client: &Client,
    target_url: &url::Url,
    headers: &[HeaderPair],
    writer: PositionedWriter,
    control: TaskControl,
    ctx: EngineContext,
    task_id: TaskId,
    downloaded: Arc<AtomicU64>,
    coordinator: Arc<SegmentCoordinator>,
    bounds: Arc<std::sync::Mutex<SegmentBounds>>,
    total: u64,
    resume_validator: Option<&str>,
    segment: &mut HttpSegment,
    throttle: &ProgressThrottle,
) -> Result<()> {
    let req_end = {
        let mut guard = bounds.lock().expect("segment bounds poisoned");
        segment.end_byte = guard.end_byte;
        guard.accepted_offset = segment.next_offset();
        guard.end_byte
    };
    let initial_segment_len = req_end - segment.start_byte + 1;
    if segment.downloaded_bytes > initial_segment_len {
        return Err(FluxionError::new(
            FluxionErrorKind::RangeNotSupported,
            "stored segment progress exceeds segment size",
        ));
    }
    let range_start = segment.next_offset();
    if range_start > req_end {
        segment.state = HttpSegmentState::Completed;
        coordinator
            .persist_segment(&ctx, task_id, segment, &bounds)
            .await?;
        return Ok(());
    }
    segment.state = HttpSegmentState::Downloading;
    coordinator
        .persist_segment(&ctx, task_id, segment, &bounds)
        .await?;
    let mut last_persisted = segment.downloaded_bytes;
    let mut request = client
        .get(target_url.clone())
        .headers(build_headers(headers)?)
        .header(RANGE, format!("bytes={range_start}-{req_end}"));
    if let Some(validator) = resume_validator {
        request = request.header(IF_RANGE, validator);
    }
    let response = cancellable(&control, request.send())
        .await?
        .map_err(network_error)?;
    if response.status() != StatusCode::PARTIAL_CONTENT {
        return Err(http_status_error(response.status()));
    }
    // The 206 must cover the exact range requested on the wire; a CDN answering
    // with a different window would otherwise be written to the wrong offsets.
    let content_range = response
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(parse_content_range);
    match content_range {
        Some((start, end, Some(response_total)))
            if start == range_start && end == req_end && response_total == total => {}
        other => {
            return Err(FluxionError::new(
                FluxionErrorKind::Network,
                format!(
                    "server returned mismatched Content-Range (requested bytes {range_start}-{req_end}, got {other:?})"
                ),
            ));
        }
    }
    let wire_requested_len = req_end - range_start + 1;
    let mut wire_received = 0_u64;
    let mut buf_offset = range_start;
    let mut write_buf = Vec::with_capacity(SEGMENT_WRITE_BUFFER_SIZE);
    let mut stream = response.bytes_stream();
    loop {
        let next = match cancellable(
            &control,
            tokio::time::timeout(CHUNK_IDLE_TIMEOUT, stream.next()),
        )
        .await
        {
            Ok(Ok(next)) => next,
            Ok(Err(_idle_timeout)) => {
                let _ = flush_segment_buffer(
                    &writer,
                    segment,
                    &mut buf_offset,
                    &mut write_buf,
                    &downloaded,
                )
                .await;
                let _ = coordinator
                    .persist_segment(&ctx, task_id, segment, &bounds)
                    .await;
                return Err(FluxionError::new(
                    FluxionErrorKind::Network,
                    "segment read stalled for 20s; reconnecting",
                ));
            }
            Err(cancelled) => {
                let _ = flush_segment_buffer(
                    &writer,
                    segment,
                    &mut buf_offset,
                    &mut write_buf,
                    &downloaded,
                )
                .await;
                coordinator
                    .persist_segment(&ctx, task_id, segment, &bounds)
                    .await?;
                return Err(cancelled);
            }
        };
        let Some(chunk) = next else {
            break;
        };
        let chunk = match chunk {
            Ok(chunk) => chunk,
            Err(error) => {
                let _ = flush_segment_buffer(
                    &writer,
                    segment,
                    &mut buf_offset,
                    &mut write_buf,
                    &downloaded,
                )
                .await;
                let _ = coordinator
                    .persist_segment(&ctx, task_id, segment, &bounds)
                    .await;
                return Err(network_error(error));
            }
        };
        // Never accept more bytes from the wire than the HTTP Range asked for.
        if wire_received + chunk.len() as u64 > wire_requested_len {
            let _ = flush_segment_buffer(
                &writer,
                segment,
                &mut buf_offset,
                &mut write_buf,
                &downloaded,
            )
            .await;
            coordinator
                .persist_segment(&ctx, task_id, segment, &bounds)
                .await?;
            return Err(FluxionError::new(
                FluxionErrorKind::Network,
                "server sent more bytes than the requested range",
            ));
        }
        wire_received += chunk.len() as u64;

        let (take, reached_end) = {
            let mut guard = bounds.lock().expect("segment bounds poisoned");
            if guard.accepted_offset > guard.end_byte {
                (0_usize, true)
            } else {
                let max_needed = guard.end_byte - guard.accepted_offset + 1;
                let take = (chunk.len() as u64).min(max_needed) as usize;
                guard.accepted_offset += take as u64;
                let reached_end = guard.accepted_offset > guard.end_byte;
                (take, reached_end)
            }
        };

        if take > 0 {
            control.acquire_download(take as u64).await;
            if control.is_cancelled() {
                bounds
                    .lock()
                    .expect("segment bounds poisoned")
                    .accepted_offset -= take as u64;
                let _ = flush_segment_buffer(
                    &writer,
                    segment,
                    &mut buf_offset,
                    &mut write_buf,
                    &downloaded,
                )
                .await;
                coordinator
                    .persist_segment(&ctx, task_id, segment, &bounds)
                    .await?;
                return Err(FluxionError::cancelled());
            }

            write_buf.extend_from_slice(&chunk[..take]);
            let current = downloaded.fetch_add(take as u64, Ordering::Relaxed) + take as u64;

            if write_buf.len() >= SEGMENT_WRITE_BUFFER_SIZE {
                flush_segment_buffer(
                    &writer,
                    segment,
                    &mut buf_offset,
                    &mut write_buf,
                    &downloaded,
                )
                .await?;
                if segment.downloaded_bytes.saturating_sub(last_persisted)
                    >= SEGMENT_PROGRESS_PERSIST_INTERVAL
                {
                    coordinator
                        .persist_segment(&ctx, task_id, segment, &bounds)
                        .await?;
                    last_persisted = segment.downloaded_bytes;
                }
            }
            emit_progress(&ctx, throttle, task_id, current, 0, Some(total), false).await;
        }

        if reached_end {
            break;
        }
    }

    flush_segment_buffer(
        &writer,
        segment,
        &mut buf_offset,
        &mut write_buf,
        &downloaded,
    )
    .await?;

    let expected_len = {
        let guard = bounds.lock().expect("segment bounds poisoned");
        guard.end_byte - segment.start_byte + 1
    };
    // A stream that ends cleanly but short (server clamped the range, file
    // shrank, proxy cut the body) must NOT mark the segment complete.
    if segment.downloaded_bytes != expected_len {
        coordinator
            .persist_segment(&ctx, task_id, segment, &bounds)
            .await?;
        return Err(FluxionError::new(
            FluxionErrorKind::Network,
            format!(
                "segment ended early: got {} of {} bytes",
                segment.downloaded_bytes, expected_len
            ),
        ));
    }
    segment.state = HttpSegmentState::Completed;
    coordinator
        .persist_segment(&ctx, task_id, segment, &bounds)
        .await?;
    Ok(())
}

async fn has_http_resume_state(
    ctx: &EngineContext,
    task_id: TaskId,
    previous_meta: Option<&HttpResourceMeta>,
) -> Result<bool> {
    let segments = ctx.storage.list_http_segments(task_id).await?;
    if segments.iter().any(|segment| {
        segment.downloaded_bytes > 0
            || matches!(
                segment.state,
                HttpSegmentState::Downloading | HttpSegmentState::Completed
            )
    }) {
        return Ok(true);
    }
    let Some(temp_path) = previous_meta.and_then(|meta| meta.temp_path.as_ref()) else {
        return Ok(false);
    };
    Ok(existing_len(temp_path).await? > 0 && segments.is_empty())
}

/// Whether at least one strong-ish validator (ETag or Last-Modified) exists on
/// both sides of the resume comparison. Without any validator, resuming risks
/// stitching together two different file versions of the same length.
fn resume_has_validators(previous: Option<&HttpResourceMeta>, current: &ResourceProbe) -> bool {
    let Some(previous) = previous else {
        return false;
    };
    (previous.etag.is_some() && current.etag.is_some())
        || (previous.last_modified.is_some() && current.last_modified.is_some())
}

fn http_resume_validator(meta: &HttpResourceMeta) -> Option<String> {
    meta.etag.clone().or_else(|| meta.last_modified.clone())
}

fn validate_resume_content_range(
    value: Option<&str>,
    expected_start: u64,
    expected_total: Option<u64>,
) -> Result<()> {
    let Some((start, _, total)) = value.and_then(parse_content_range) else {
        return Err(FluxionError::new(
            FluxionErrorKind::RangeNotSupported,
            "resume response is missing a valid Content-Range",
        ));
    };
    if start != expected_start || expected_total.is_some_and(|expected| total != Some(expected)) {
        return Err(FluxionError::new(
            FluxionErrorKind::RangeNotSupported,
            format!(
                "resume response range does not match local progress (expected start {expected_start} and total {expected_total:?}, got start {start} and total {total:?})"
            ),
        ));
    }
    Ok(())
}

fn validate_resume_meta(
    previous: Option<&HttpResourceMeta>,
    current: &ResourceProbe,
) -> Result<()> {
    let Some(previous) = previous else {
        return Ok(());
    };
    if previous.final_url != fluxion_core::redact_url(&current.final_url) {
        return Err(validator_mismatch("final URL changed"));
    }
    if let (Some(previous), Some(current)) = (&previous.etag, &current.etag)
        && previous != current
    {
        return Err(validator_mismatch("ETag changed"));
    }
    if let (Some(previous), Some(current)) = (&previous.last_modified, &current.last_modified)
        && previous != current
    {
        return Err(validator_mismatch("Last-Modified changed"));
    }
    if let (Some(previous), Some(current)) = (previous.content_length, current.total_bytes)
        && previous != current
    {
        return Err(validator_mismatch("content length changed"));
    }
    if previous.supports_ranges != current.supports_ranges {
        return Err(validator_mismatch("Range support changed"));
    }
    Ok(())
}

fn validator_mismatch(reason: &str) -> FluxionError {
    FluxionError::new(
        FluxionErrorKind::RangeNotSupported,
        format!("cannot safely resume HTTP task: {reason}"),
    )
}

fn is_retryable(error: &FluxionError) -> bool {
    // Network failures and transient HTTP statuses (5xx/429 — permanent 4xx
    // are mapped to other kinds in `http_status_error`). Everything else,
    // including DiskFull/PermissionDenied/Unknown, fails fast.
    matches!(
        error.kind(),
        FluxionErrorKind::Network | FluxionErrorKind::HttpStatus
    )
}

fn sanitize_file_name(input: &str) -> String {
    fluxion_core::sanitize_file_name(input)
}

fn part_path(path: &std::path::Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".fluxionpart");
    PathBuf::from(os)
}

async fn existing_len(path: &Path) -> Result<u64> {
    match tokio::fs::metadata(path).await {
        Ok(metadata) => Ok(metadata.len()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(error.into()),
    }
}

async fn validate_size(path: &Path, expected: Option<u64>) -> Result<()> {
    let Some(expected) = expected else {
        return Ok(());
    };
    let actual = tokio::fs::metadata(path).await?.len();
    if actual != expected {
        return Err(FluxionError::new(
            FluxionErrorKind::RangeNotSupported,
            format!("downloaded file size mismatch: expected {expected}, got {actual}"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_content_range_must_match_local_offset_and_total() {
        assert!(
            validate_resume_content_range(Some("bytes 512-1023/1024"), 512, Some(1024)).is_ok()
        );
        assert!(validate_resume_content_range(Some("bytes 0-511/1024"), 512, Some(1024)).is_err());
        assert!(
            validate_resume_content_range(Some("bytes 512-1023/2048"), 512, Some(1024)).is_err()
        );
        assert!(validate_resume_content_range(None, 512, Some(1024)).is_err());
    }
}
