//! Folder and multi-file downloads: plan (list), check the destination, start once accepted.
//! `op_id` is chosen by the caller, so `cancel_bulk_op` works from the first moment.

use std::sync::Arc;

use tauri::ipc::Channel;
use tauri::State;

use super::bulk_download_jobs::{ctx_for, Claim};
use crate::bulk_download::dest::Dest;
use crate::bulk_download::local::LocalCheck;
use crate::bulk_download::names::LocalRules;
use crate::bulk_download::plan::{self, Plan, PlanSummary, Source};
use crate::bulk_download::jobs;
use crate::bulk_download::run::{Outcome, Progress};
use crate::bulk_download::OnExisting;
use crate::error::{AppError, AppResult};
use crate::state::AppState;
use crate::validate;

/// Android: pick the destination, keeping write access. `fu_release_pick` drops an unused one.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn bulk_download_pick_tree() -> AppResult<crate::saf::SafTree> {
    let _active = crate::saf::PickActive::new();
    let t = crate::saf::pick_writable_tree().await.map_err(super::folder_upload::pick_err)?;
    crate::folder_upload::pick_started(&t.uri);
    Ok(t)
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn bulk_download_plan(
    state: State<'_, AppState>,
    op_id: String,
    account_id: String,
    bucket: String,
    source: Source,
    on_found: Channel<usize>,
) -> AppResult<PlanSummary> {
    let op_id = validate::require_non_empty("op_id", &op_id)?;
    let account_id = validate::require_non_empty("account_id", &account_id)?;
    let bucket = validate::require_non_empty("bucket", &bucket)?;
    match &source {
        Source::Folder { prefix } if !prefix.ends_with('/') => {
            return Err(AppError::InvalidInput("prefix must end with /".into()));
        }
        Source::Files { keys } if keys.is_empty() => {
            return Err(AppError::InvalidInput("keys must not be empty".into()));
        }
        _ => {}
    }
    let store = state.store_for(&account_id).await?;
    let cancel = state.register_bulk(&op_id);
    let found = move |n: usize| {
        let _ = on_found.send(n);
    };
    let built = plan::build(store, &account_id, &bucket, source, LocalRules::current(), found, &cancel).await;
    state.unregister_bulk(&op_id);
    let built = built?;
    let summary = built.summary.clone();
    state.set_download_plan(op_id, Arc::new(built));
    Ok(summary)
}

fn plan_of(state: &AppState, op_id: &str) -> AppResult<Arc<Plan>> {
    state.download_plan(op_id).ok_or_else(|| AppError::NotFound("download plan".into()))
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn bulk_download_check(state: State<'_, AppState>, op_id: String, local_root: String) -> AppResult<LocalCheck> {
    let plan = plan_of(&state, &op_id)?;
    Dest::open(&local_root).await?.check(plan).await
}

/// Returns when every file has ended. `name` is the folder's; empty for selected files.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn bulk_download_start(
    state: State<'_, AppState>,
    op_id: String,
    name: String,
    local_root: String,
    on_existing: OnExisting,
    on_progress: Channel<Progress>,
) -> AppResult<Outcome> {
    let plan = plan_of(&state, &op_id)?;
    let dest = Dest::open(&local_root).await?;
    let ctx = ctx_for(&state, &plan.account_id).await?;
    let claim = Claim::new(&state, &op_id)?;
    // Taken only now, so a refused start can be tried again.
    state.clear_download_plan(&op_id);
    let progress = move |p: Progress| {
        let _ = on_progress.send(p);
    };
    let service = crate::saf::BulkServiceHold::new();
    let outcome = jobs::start(ctx, &op_id, &name, plan, dest, on_existing, progress, claim.cancel.clone()).await;
    drop(service);
    // Kept while the job is saved or failed files can still be retried.
    crate::folder_upload::release_pick(&*state, &local_root).await;
    outcome
}
