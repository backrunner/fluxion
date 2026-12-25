use std::{
    fs::{File, OpenOptions},
    path::Path,
    sync::Arc,
};

use fluxion_core::{FluxionError, FluxionErrorKind, Result};

/// Lock-free (on Unix via `pwrite`) concurrent positioned file writer.
///
/// Multiple segment workers can flush 256 KiB buffers concurrently to disjoint
/// byte offsets without serializing on a shared async `Mutex<tokio::fs::File>`
/// or issuing separate `seek` + `write` syscalls.
#[derive(Clone)]
pub struct PositionedWriter {
    #[cfg(unix)]
    file: Arc<File>,
    #[cfg(not(unix))]
    file: Arc<std::sync::Mutex<File>>,
}

impl PositionedWriter {
    pub async fn open(path: &Path) -> Result<Self> {
        let path = path.to_path_buf();
        let file = tokio::task::spawn_blocking(move || {
            OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(path)
        })
        .await
        .map_err(|error| FluxionError::new(FluxionErrorKind::Unknown, error.to_string()))??;
        Ok(Self {
            #[cfg(unix)]
            file: Arc::new(file),
            #[cfg(not(unix))]
            file: Arc::new(std::sync::Mutex::new(file)),
        })
    }

    /// Write `buf` at `offset` and return the cleared `Vec<u8>` so the worker
    /// reuses its existing buffer allocation across flushes.
    pub async fn write_at_reuse(&self, offset: u64, mut buf: Vec<u8>) -> Result<Vec<u8>> {
        if buf.is_empty() {
            return Ok(buf);
        }
        let file = self.file.clone();
        let buf = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<u8>> {
            #[cfg(unix)]
            {
                use std::os::unix::fs::FileExt;
                file.write_all_at(&buf, offset)?;
            }
            #[cfg(not(unix))]
            {
                use std::io::{Seek, SeekFrom, Write};
                let mut guard = file.lock().expect("positioned writer mutex poisoned");
                guard.seek(SeekFrom::Start(offset))?;
                guard.write_all(&buf)?;
            }
            buf.clear();
            Ok(buf)
        })
        .await
        .map_err(|error| FluxionError::new(FluxionErrorKind::Unknown, error.to_string()))??;
        Ok(buf)
    }

    #[allow(dead_code)]
    pub async fn write_at(&self, offset: u64, data: &[u8]) -> Result<()> {
        let _ = self.write_at_reuse(offset, data.to_vec()).await?;
        Ok(())
    }

    pub async fn flush(&self) -> Result<()> {
        let file = self.file.clone();
        tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            #[cfg(unix)]
            {
                use std::io::Write;
                (&*file).flush()?;
                file.sync_data()?;
            }
            #[cfg(not(unix))]
            {
                use std::io::Write;
                let mut guard = file.lock().expect("positioned writer mutex poisoned");
                guard.flush()?;
                guard.sync_data()?;
            }
            Ok(())
        })
        .await
        .map_err(|error| FluxionError::new(FluxionErrorKind::Unknown, error.to_string()))??;
        Ok(())
    }
}
