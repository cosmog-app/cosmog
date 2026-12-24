//! Reads and writes the file at a path, or at a SAF `content://` URI on Android.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zeroize::Zeroizing;

use super::format::{Reject, MAX_BYTES};
use crate::error::{AppError, AppResult};

pub async fn read(src: &str) -> AppResult<Result<Vec<u8>, Reject>> {
    if crate::saf::is_content_uri(src) {
        return match crate::saf::read_saf_bytes(src.to_string(), MAX_BYTES).await {
            Ok(b) => Ok(Ok(b.to_vec())),
            Err(e) if e.starts_with("file larger") => Ok(Err(Reject::TooLarge)),
            Err(e) => Err(AppError::Io(format!("read file: {e}"))),
        };
    }
    // Opening a pipe or device could block forever.
    if !tokio::fs::metadata(src).await?.is_file() {
        return Err(AppError::InvalidInput("not a regular file".into()));
    }
    let mut bytes = Vec::new();
    tokio::fs::File::open(src).await?.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes).await?;
    Ok(if bytes.len() > MAX_BYTES { Err(Reject::TooLarge) } else { Ok(bytes) })
}

pub async fn write(dest: &str, bytes: Vec<u8>) -> AppResult<()> {
    if crate::saf::is_content_uri(dest) {
        // On failure the document stays: it may be an older backup the user chose to replace.
        return crate::saf::write_saf_bytes(dest.to_string(), Zeroizing::new(bytes))
            .await
            .map_err(|e| AppError::Io(format!("write file: {e}")));
    }
    let dest = crate::validate::validate_download_dest(dest).await?;
    // Beside the target and renamed, so a failed write leaves an older backup intact.
    let tmp = dest.with_file_name(format!(".cosmog-export-{}.tmp", uuid::Uuid::new_v4()));
    let written = write_new(&tmp, &bytes).await;
    let done = match written {
        Ok(()) => tokio::fs::rename(&tmp, &dest).await,
        Err(e) => Err(e),
    };
    if done.is_err() {
        let _ = tokio::fs::remove_file(&tmp).await;
    }
    done.map_err(AppError::from)
}

async fn write_new(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut opts = tokio::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    opts.mode(0o600);
    let mut f = opts.open(path).await?;
    f.write_all(bytes).await?;
    f.sync_all().await
}
