//! Unfinished multipart uploads. `op_id` is chosen by the caller, so `cancel_bulk_op` works.

use tauri::ipc::Channel;
use tauri::State;

use crate::error::{AppError, AppResult};
use crate::state::AppState;
use crate::unfinished_uploads::{self as uploads, CleanupResult, StaleSummary, UploadRef, UploadsPage};

const MAX_SIZES: usize = 100;

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn list_multipart_uploads(
    state: State<'_, AppState>,
    account_id: String,
    bucket: String,
    continuation: Option<String>,
) -> AppResult<UploadsPage> {
    let store = state.store_for(&account_id).await?;
    uploads::list_page(&state.db, &store, &bucket, continuation).await
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn multipart_upload_sizes(
    state: State<'_, AppState>,
    account_id: String,
    bucket: String,
    uploads: Vec<UploadRef>,
) -> AppResult<Vec<Option<u64>>> {
    if uploads.len() > MAX_SIZES {
        return Err(AppError::InvalidInput(format!("at most {MAX_SIZES} uploads per call")));
    }
    let store = state.store_for(&account_id).await?;
    Ok(uploads::sizes(&store, &bucket, uploads).await)
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn abort_multipart_upload(
    state: State<'_, AppState>,
    account_id: String,
    bucket: String,
    upload: UploadRef,
) -> AppResult<()> {
    let store = state.store_for(&account_id).await?;
    uploads::remove(&state.db, &store, &bucket, &upload).await
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn count_stale_multiparts(
    state: State<'_, AppState>,
    op_id: String,
    account_id: String,
    bucket: String,
    older_than_secs: i64,
) -> AppResult<StaleSummary> {
    let store = state.store_for(&account_id).await?;
    let cutoff = uploads::cutoff_for(chrono::Utc::now().timestamp(), older_than_secs);
    let cancel = state.register_bulk(&op_id);
    let r = uploads::count_stale(&state.db, &store, &bucket, cutoff, &cancel).await;
    state.unregister_bulk(&op_id);
    r
}

/// `cutoff` comes from `count_stale_multiparts`, so exactly what the user accepted is removed.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn cleanup_stale_multiparts(
    state: State<'_, AppState>,
    op_id: String,
    account_id: String,
    bucket: String,
    cutoff: i64,
    on_progress: Channel<(usize, usize)>,
) -> AppResult<CleanupResult> {
    let store = state.store_for(&account_id).await?;
    let cutoff = cutoff.min(uploads::cutoff_for(chrono::Utc::now().timestamp(), 0));
    let cancel = state.register_bulk(&op_id);
    let progress = move |done, total| {
        let _ = on_progress.send((done, total));
    };
    let r = uploads::remove_stale(&state.db, &store, &bucket, cutoff, progress, &cancel).await;
    state.unregister_bulk(&op_id);
    r
}
