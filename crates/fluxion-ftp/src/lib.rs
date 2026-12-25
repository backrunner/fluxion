use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use fluxion_core::{
    DownloadEngine, DownloadKind, EngineContext, EngineExit, FluxionError, FluxionErrorKind,
    FtpTaskConfig, PreparedTask, Result, SECRET_FTP_SOURCE_URL, TaskControl, TaskKind,
};
use suppaftp::types::FileType;
use suppaftp::{Mode, tokio::AsyncFtpStream};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

const BUFFER_SIZE: usize = 256 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(300);

pub struct FtpEngine;

impl FtpEngine {
    pub fn new() -> Self {
        Self
    }
}

impl Default for FtpEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl DownloadEngine for FtpEngine {
    fn kind(&self) -> DownloadKind {
        DownloadKind::Ftp
    }

    async fn prepare(&self, ctx: EngineContext, mut task: PreparedTask) -> Result<PreparedTask> {
        let TaskKind::Ftp(stored_config) = &task.task.kind else {
            return Err(FluxionError::new(
                FluxionErrorKind::InvalidConfig,
                "not an FTP task",
            ));
        };
        let name = task
            .task
            .file_name
            .clone()
            .or_else(|| inferred_file_name(&stored_config.url))
            .unwrap_or_else(|| "download".to_string());
        task.task.file_name = Some(fluxion_core::sanitize_file_name(&name));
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
        let TaskKind::Ftp(stored_config) = &task.task.kind else {
            return Err(FluxionError::new(
                FluxionErrorKind::InvalidConfig,
                "not an FTP task",
            ));
        };
        let mut config = stored_config.clone();
        if let Some(url) = task.credentials.extra.get(SECRET_FTP_SOURCE_URL) {
            config.url = Url::parse(url).map_err(|error| {
                FluxionError::new(
                    FluxionErrorKind::InvalidConfig,
                    format!("stored FTP source URL is invalid: {error}"),
                )
            })?;
        }
        run_ftp_download(&ctx, &task, &config, control).await
    }
}

async fn run_ftp_download(
    ctx: &EngineContext,
    task: &PreparedTask,
    config: &FtpTaskConfig,
    control: TaskControl,
) -> Result<EngineExit> {
    if config.ftps {
        return Err(FluxionError::new(
            FluxionErrorKind::Unsupported,
            "FTPS requires enabling a suppaftp async TLS feature; plain FTP is supported",
        ));
    }
    tokio::fs::create_dir_all(&task.task.save_dir).await?;
    let file_name = task
        .task
        .file_name
        .clone()
        .or_else(|| inferred_file_name(&config.url))
        .unwrap_or_else(|| "download".to_string());
    let output = task.task.save_dir.join(sanitize_file_name(&file_name));
    let part = part_path(&output);
    let remote_path = remote_path(&config.url)?;
    let addr = ftp_addr(&config.url)?;
    let username = task
        .credentials
        .username
        .as_deref()
        .or(config.username.as_deref())
        .unwrap_or("anonymous");
    let password = task.credentials.password.as_deref().unwrap_or("anonymous@");

    let mut ftp = control
        .network_io(async { AsyncFtpStream::connect(addr).await.map_err(ftp_error) })
        .await?;
    if !config.passive {
        ftp.set_mode(Mode::Active);
    }
    control
        .network_io(async { ftp.login(username, password).await.map_err(ftp_error) })
        .await?;
    control
        .network_io(async { ftp.transfer_type(FileType::Binary).await.map_err(ftp_error) })
        .await?;
    let total = match control
        .network_io(async { ftp.size(&remote_path).await.map_err(ftp_error) })
        .await
    {
        Ok(value) => Some(value as u64),
        Err(error) if error.kind() == FluxionErrorKind::Cancelled => return Err(error),
        Err(_) => None,
    };
    let existing = existing_len(&part).await?;
    if let Some(total) = total
        && existing > total
    {
        return Err(FluxionError::new(
            FluxionErrorKind::RangeNotSupported,
            format!("partial FTP file is larger than remote file: {existing} > {total}"),
        ));
    }
    if existing > 0 {
        control
            .network_io(async {
                ftp.resume_transfer(existing as usize)
                    .await
                    .map_err(ftp_error)
            })
            .await?;
    }
    let mut stream = control
        .network_io(async { ftp.retr_as_stream(&remote_path).await.map_err(ftp_error) })
        .await?;
    let raw_file = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&part)
        .await?;
    let mut file = tokio::io::BufWriter::with_capacity(BUFFER_SIZE, raw_file);
    let mut downloaded = existing;
    let mut last_progress = Instant::now() - PROGRESS_INTERVAL;
    let transfer: Result<bool> = async {
        let mut buffer = vec![0_u8; BUFFER_SIZE];
        loop {
            if control.is_cancelled() {
                return Ok(false);
            }
            let read = control
                .network_io(async { stream.read(&mut buffer).await.map_err(FluxionError::from) })
                .await?;
            if read == 0 {
                return Ok(true);
            }
            control.acquire_download(read as u64).await;
            if control.is_cancelled() {
                return Ok(false);
            }
            file.write_all(&buffer[..read]).await?;
            downloaded += read as u64;
            throttled_progress(
                ctx,
                task.task.id,
                downloaded,
                total,
                &mut last_progress,
                false,
            )
            .await?;
        }
    }
    .await;
    file.flush().await?;
    match transfer {
        Ok(true) => {
            let finalized = control
                .network_io(async { ftp.finalize_retr_stream(stream).await.map_err(ftp_error) })
                .await;
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), ftp.quit()).await;
            finalized?;
        }
        Ok(false) => {
            let _ =
                tokio::time::timeout(std::time::Duration::from_secs(1), ftp.abort(stream)).await;
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), ftp.quit()).await;
            return Err(FluxionError::cancelled());
        }
        Err(error) => {
            let _ =
                tokio::time::timeout(std::time::Duration::from_secs(1), ftp.abort(stream)).await;
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), ftp.quit()).await;
            return Err(error);
        }
    }
    throttled_progress(
        ctx,
        task.task.id,
        downloaded,
        total,
        &mut last_progress,
        true,
    )
    .await?;
    validate_size(&part, total).await?;
    tokio::fs::rename(part, &output).await?;
    Ok(EngineExit::Completed {
        file_path: Some(output),
    })
}

fn part_path(path: &std::path::Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".fluxionpart");
    PathBuf::from(os)
}

fn ftp_addr(url: &Url) -> Result<String> {
    let host = url.host_str().ok_or_else(|| {
        FluxionError::new(FluxionErrorKind::InvalidConfig, "FTP host is required")
    })?;
    let port = url.port_or_known_default().unwrap_or(21);
    Ok(format!("{host}:{port}"))
}

fn remote_path(url: &Url) -> Result<String> {
    let path = url.path();
    if path.is_empty() || path == "/" {
        return Err(FluxionError::new(
            FluxionErrorKind::InvalidConfig,
            "FTP URL must point to a file path",
        ));
    }
    percent_decode(path)
}

fn percent_decode(input: &str) -> Result<String> {
    percent_encoding::percent_decode_str(input)
        .decode_utf8()
        .map(|value| value.into_owned())
        .map_err(|_| {
            FluxionError::new(
                FluxionErrorKind::InvalidConfig,
                "FTP URL path is not valid UTF-8 after percent-decoding",
            )
        })
}

fn inferred_file_name(url: &Url) -> Option<String> {
    url.path_segments()
        .and_then(|mut segments| segments.next_back())
        .filter(|value| !value.is_empty())
        .and_then(|value| percent_decode(value).ok())
}

fn sanitize_file_name(input: &str) -> String {
    fluxion_core::sanitize_file_name(input)
}

async fn existing_len(path: &std::path::Path) -> Result<u64> {
    match tokio::fs::metadata(path).await {
        Ok(metadata) => Ok(metadata.len()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(error.into()),
    }
}

async fn validate_size(path: &std::path::Path, expected: Option<u64>) -> Result<()> {
    let Some(expected) = expected else {
        return Ok(());
    };
    let actual = tokio::fs::metadata(path).await?.len();
    if actual != expected {
        return Err(FluxionError::new(
            FluxionErrorKind::RangeNotSupported,
            format!("downloaded FTP file size mismatch: expected {expected}, got {actual}"),
        ));
    }
    Ok(())
}

async fn throttled_progress(
    ctx: &EngineContext,
    task_id: fluxion_core::TaskId,
    downloaded: u64,
    total: Option<u64>,
    last_progress: &mut Instant,
    force: bool,
) -> Result<()> {
    if force || last_progress.elapsed() >= PROGRESS_INTERVAL {
        *last_progress = Instant::now();
        ctx.progress(task_id, downloaded, 0, total).await?;
    }
    Ok(())
}

fn ftp_error(error: suppaftp::FtpError) -> FluxionError {
    let kind = match error {
        suppaftp::FtpError::UnexpectedResponse(ref response) => match response.status.code() {
            401 | 430 | 530 => FluxionErrorKind::Unauthorized,
            450 | 550 => FluxionErrorKind::NotFound,
            _ => FluxionErrorKind::Network,
        },
        suppaftp::FtpError::ConnectionError(_) => FluxionErrorKind::Network,
        _ => FluxionErrorKind::Unknown,
    };
    FluxionError::new(kind, error.to_string())
}
