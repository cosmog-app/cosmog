//! Backup/restore commands. The export file holds accounts (no secrets) and settings, see `crate::portable`.

use serde::Serialize;
use tauri::State;

use crate::error::{AppError, AppResult};
use crate::portable::format::{self, Reject};
use crate::portable::plan::{plan, Planned, Summary};
use crate::portable::{apply, io};
use crate::state::AppState;

/// `dest_path`: a path, or a SAF `content://` URI on Android.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn export_config(state: State<'_, AppState>, dest_path: String) -> AppResult<()> {
    let accounts = state.db.list_accounts().await?;
    let settings = state.load_settings().await?;
    io::write(&dest_path, format::build(accounts, &settings)?).await
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ImportPreview {
    Ready { fingerprint: String, summary: Summary },
    Rejected { reason: Reject },
}

async fn load_plan(state: &AppState, src: &str) -> AppResult<Result<(String, Planned), Reject>> {
    let bytes = match io::read(src).await? {
        Ok(b) => b,
        Err(r) => return Ok(Err(r)),
    };
    let file = match format::parse(&bytes) {
        Ok(f) => f,
        Err(r) => return Ok(Err(r)),
    };
    let accounts = state.db.list_accounts().await?;
    // Not the cache: this is compared with what is stored.
    let settings = state.db.settings_load().await?;
    Ok(match plan(file, &accounts, &settings).await? {
        Ok(p) => Ok((p.fingerprint(&bytes)?, p)),
        Err(r) => Err(r),
    })
}

/// Reads the file and says what an import would do. Changes nothing.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn preview_import(state: State<'_, AppState>, src_path: String) -> AppResult<ImportPreview> {
    Ok(match load_plan(&state, &src_path).await? {
        Ok((fingerprint, p)) => ImportPreview::Ready { fingerprint, summary: p.summary },
        Err(reason) => ImportPreview::Rejected { reason },
    })
}

/// Applies what `preview_import` showed. `Conflict` if the file or the local data changed since.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn import_config(state: State<'_, AppState>, src_path: String, fingerprint: String) -> AppResult<()> {
    static IMPORT_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = IMPORT_LOCK.lock().await;

    let planned = match load_plan(&state, &src_path).await? {
        Ok((now, p)) if now == fingerprint => p,
        _ => return Err(AppError::Conflict("the file or the local data changed since the summary".into())),
    };
    let ids: Vec<String> = planned.summary.accounts.iter().map(|a| a.id.clone()).collect();
    apply(&state.db, planned, |ids| ids.iter().try_for_each(|id| crate::secrets::delete_secret(id))).await?;
    for id in &ids {
        state.invalidate(id);
    }
    state.invalidate_settings().await;
    // The import is stored by now; a failed read here must not report it as failed.
    if let Ok(s) = state.load_settings().await {
        state.set_transfer_concurrency(s.transfer_concurrency as usize);
    }
    Ok(())
}

/// Copies the live SQLite file to `dest_path` after a WAL checkpoint; does NOT
/// include OS-keyring secrets.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn backup_database(
    state: State<'_, AppState>,
    dest_path: String,
) -> AppResult<()> {
    let dest = std::path::PathBuf::from(dest_path);
    state.db.backup_to(dest).await
}

/// Validates the source is a SQLite DB, then stages it as
/// `<db_path>.restore_pending` for atomic application at next boot.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn stage_restore(
    state: State<'_, AppState>,
    src_path: String,
) -> AppResult<String> {
    static STAGE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = STAGE_LOCK.lock().await;

    let src = std::path::PathBuf::from(&src_path);
    let meta = tokio::fs::metadata(&src)
        .await
        .map_err(|e| AppError::InvalidInput(format!("src_path: {e}")))?;
    if !meta.is_file() {
        return Err(AppError::InvalidInput(
            "src_path must point to a regular file".into(),
        ));
    }
    if meta.len() < 16 {
        return Err(AppError::InvalidInput(
            "src_path too small to be a SQLite database".into(),
        ));
    }
    let mut f = tokio::fs::File::open(&src)
        .await
        .map_err(|e| AppError::InvalidInput(format!("src_path: {e}")))?;
    let mut header = [0u8; 16];
    use tokio::io::AsyncReadExt;
    f.read_exact(&mut header)
        .await
        .map_err(|e| AppError::InvalidInput(format!("src_path header: {e}")))?;
    if &header != b"SQLite format 3\0" {
        return Err(AppError::InvalidInput(
            "src_path is not a SQLite database".into(),
        ));
    }
    drop(f);

    let dir = state
        .db_path
        .parent()
        .ok_or_else(|| AppError::Internal("db_path has no parent directory".into()))?
        .to_path_buf();
    let pending = state.db_path.with_extension("restore_pending");
    // Unique temp name in the SAME directory as the target so the final
    // rename is atomic; a crash can't leave a half-written pending file.
    let staging = dir.join(format!(".restore_stage.{}", uuid::Uuid::new_v4()));
    let copied = tokio::fs::copy(&src, &staging).await;
    if let Err(e) = copied {
        let _ = tokio::fs::remove_file(&staging).await;
        return Err(AppError::from(e));
    }
    if let Err(e) = tokio::fs::rename(&staging, &pending).await {
        let _ = tokio::fs::remove_file(&staging).await;
        return Err(AppError::from(e));
    }
    Ok(pending.to_string_lossy().to_string())
}

/// Wipes local data and exits: deletes every keyring secret, writes a
/// `pending_wipe` marker the next boot consumes to remove the app data dir.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn clear_app_data(state: State<'_, AppState>) -> AppResult<()> {
    #[cfg(not(target_os = "android"))]
    crate::mcp::stop().await;
    let accounts = state.db.list_accounts().await?;
    for account in accounts {
        let enc_buckets = state
            .db
            .list_encrypted_buckets_for_account(&account.id)
            .await
            .unwrap_or_default();
        super::accounts::delete_account_secrets(account.id, enc_buckets).await;
    }
    #[cfg(not(target_os = "android"))]
    if let Err(e) = crate::mcp::delete_token().await {
        tracing::warn!("MCP token delete failed: {e}");
    }

    let app_dir = state
        .db_path
        .parent()
        .ok_or_else(|| AppError::Internal("db_path has no parent directory".into()))?;
    tokio::fs::write(app_dir.join("pending_wipe"), b"1").await?;

    // Delay exit so the IPC response lands first; app.exit() mid-response
    // tears down Tauri synchronously and can crash.
    tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        std::process::exit(0);
    });

    Ok(())
}
