use anyhow::Result;
use fluxion_runtime::ipc::{
    BackendKind, default_pid_path, default_socket_path, listen, serve_listener,
};
use tokio_util::sync::CancellationToken;
use tracing_subscriber::EnvFilter;

use crate::runtime;

pub async fn run() -> Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .try_init();
    let core = runtime::build_core(runtime::default_data_dir()).await?;
    let socket = default_socket_path();
    let listener = listen(socket.clone()).await?;
    let pid_path = default_pid_path();
    write_pid_file(&pid_path)?;
    let shutdown = CancellationToken::new();
    tracing::info!(socket = %socket.display(), "fluxiond listening");
    serve_listener(
        listener,
        core.clone(),
        BackendKind::Daemon,
        Some(shutdown),
        None,
    )
    .await?;
    // Pause active tasks so their progress is persisted before exiting.
    if let Err(error) = core.pause_all().await {
        tracing::warn!(%error, "failed to pause tasks during shutdown");
    }
    cleanup_runtime_files(&pid_path, &socket).await;
    Ok(())
}

fn write_pid_file(pid_path: &std::path::Path) -> Result<()> {
    if let Some(parent) = pid_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(pid_path, std::process::id().to_string())?;
    Ok(())
}

async fn cleanup_runtime_files(pid_path: &std::path::Path, socket_path: &std::path::Path) {
    let _ = tokio::fs::remove_file(pid_path).await;
    let _ = tokio::fs::remove_file(socket_path).await;
}

#[cfg(test)]
mod tests {
    use fluxion_runtime::ipc::{IpcParams, create_params};

    #[test]
    fn creation_accepts_cli_envelope_and_legacy_input() {
        let raw = serde_json::json!({
            "kind": {"Http": {"url": "https://example.test/file", "method":"Get","headers": [], "redirect_limit":10}},
            "save_dir":"/tmp", "limits":{"download_bytes_per_second":null,"upload_bytes_per_second":null},
            "proxy":"Direct","credentials":{"headers":[],"extra":{}}
        });
        let input = create_params(raw).unwrap();
        let wrapped = serde_json::to_value(IpcParams::CreateTask(Box::new(input))).unwrap();
        assert_eq!(
            create_params(wrapped).unwrap().save_dir,
            std::path::Path::new("/tmp")
        );
        assert!(create_params(serde_json::to_value(IpcParams::Empty).unwrap()).is_err());
    }
}
