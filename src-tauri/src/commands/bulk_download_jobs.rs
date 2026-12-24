//! Saved downloads: list, resume, pause, discard. Thin shells over `bulk_download::jobs`.

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::State;
use tokio_util::sync::CancellationToken;

use crate::bulk_download::jobs::{self, Ctx};
use crate::bulk_download::run::{Outcome, Progress};
use crate::db::bulk_download::BulkJobRow;
use crate::error::{AppError, AppResult};
use crate::state::AppState;

const MAX_WINDOW: usize = 32;

#[derive(Debug, Serialize)]
pub struct BulkDownloadJob {
    #[serde(flatten)]
    row: BulkJobRow,
    /// Running in this process; a `running` job that is not was cut off by a crash or quit.
    live: bool,
}

pub(super) async fn ctx_for<'a>(state: &'a AppState, account_id: &str) -> AppResult<Ctx<'a>> {
    let store = state.store_for(account_id).await?;
    let window = (2 * state.load_settings().await?.transfer_concurrency as usize).clamp(1, MAX_WINDOW);
    Ok(Ctx { db: &state.db, transfers: &state.transfers, store, window })
}

/// Marks an op as running until dropped, whatever way the command ends.
pub(super) struct Claim<'a> {
    state: &'a AppState,
    id: &'a str,
    pub cancel: CancellationToken,
}

impl<'a> Claim<'a> {
    pub fn new(state: &'a AppState, id: &'a str) -> AppResult<Self> {
        let cancel = state.try_register_bulk(id).ok_or_else(|| AppError::InvalidInput("this download is already running".into()))?;
        Ok(Self { state, id, cancel })
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.state.unregister_bulk(self.id);
    }
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn bulk_download_list_jobs(state: State<'_, AppState>) -> AppResult<Vec<BulkDownloadJob>> {
    let rows = state.db.bd_list_jobs().await?;
    Ok(rows.into_iter().map(|row| BulkDownloadJob { live: state.bulk_running(&row.id), row }).collect())
}

/// Returns when every file left has ended. A refusal keeps the job, with the reason.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn bulk_download_resume(state: State<'_, AppState>, op_id: String, on_progress: Channel<Progress>) -> AppResult<Outcome> {
    let claim = Claim::new(&state, &op_id)?;
    let job = state.db.bd_get_job(&op_id).await?;
    let ctx = match ctx_for(&state, &job.account_id).await {
        Ok(c) => c,
        Err(e) => {
            jobs::refused(&state.db, &op_id, &e).await;
            return Err(e);
        }
    };
    let progress = move |p: Progress| {
        let _ = on_progress.send(p);
    };
    let service = crate::saf::BulkServiceHold::new();
    let out = jobs::resume(ctx, &op_id, progress, claim.cancel.clone()).await;
    drop(service);
    crate::folder_upload::release_pick(&*state, &job.root).await;
    out
}

/// Stops a running job but keeps it. Files in flight start over on resume.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn bulk_download_pause(state: State<'_, AppState>, op_id: String) -> AppResult<()> {
    if !state.db.bd_pause(&op_id).await? {
        return Err(AppError::InvalidInput("this download is not running".into()));
    }
    state.cancel_bulk(&op_id);
    Ok(())
}

/// Forgets a job that is not running. Files already saved stay.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn bulk_download_discard(state: State<'_, AppState>, op_id: String) -> AppResult<()> {
    let _claim = Claim::new(&state, &op_id)?;
    let job = state.db.bd_get_job(&op_id).await?;
    state.db.bd_delete_job(&op_id).await?;
    crate::folder_upload::release_pick(&*state, &job.root).await;
    Ok(())
}

/// Before an account or bucket goes away. The jobs stay, so the user sees what was not finished.
pub(super) async fn pause_jobs_for(state: &AppState, account_id: &str, bucket: Option<&str>) {
    let Ok(jobs) = state.db.bd_list_jobs().await else { return };
    for j in jobs.iter().filter(|j| j.account_id == account_id && bucket.is_none_or(|b| b == j.bucket)) {
        if let Ok(true) = state.db.bd_pause(&j.id).await {
            state.cancel_bulk(&j.id);
        }
    }
}
