//! Move or copy files and folders: plan (list and compare), start once accepted.
//! `op_id` is chosen by the caller, so `cancel_bulk_op` works from the first moment.

use std::collections::HashSet;
use std::sync::Arc;

use tauri::ipc::Channel;
use tauri::{Manager, State};

use crate::bulk_download::run::{Outcome, Progress};
use crate::bulk_download::OnExisting;
use crate::error::{AppError, AppResult};
use crate::move_copy::item::Env;
use crate::move_copy::plan::{self, PlanSummary, Request, Side};
use crate::move_copy::{run, BucketRef, Op, Source};
use crate::state::AppState;
use crate::validate;

const MAX_WINDOW: usize = 32;
/// Through this computer each file holds a few 8 MiB chunks in memory.
const MAX_WINDOW_LOCAL: usize = 4;

async fn side(state: &AppState, at: BucketRef) -> AppResult<Side> {
    let account_id = validate::require_non_empty("account_id", &at.account_id)?;
    let bucket = validate::require_non_empty("bucket", &at.bucket)?;
    let store = state.store_for(&account_id).await?;
    let recipient = state.db.get_encryption_config(&account_id, &bucket).await?.map(|c| c.recipient);
    Ok(Side { at: BucketRef { account_id, bucket }, store, recipient })
}

async fn identity(at: &BucketRef) -> AppResult<Option<age::x25519::Identity>> {
    let at = at.clone();
    tokio::task::spawn_blocking(move || crate::secrets::get_enc_identity(&at.account_id, &at.bucket))
        .await
        .map_err(|e| AppError::Internal(e.to_string()))??
        .map(|s| crate::crypto::parse_identity(&zeroize::Zeroizing::new(s)))
        .transpose()
}

/// Keys of this bucket with an unsaved plugin draft.
async fn drafts(state: &AppState, at: &BucketRef) -> AppResult<HashSet<String>> {
    let Some(root) = state.app.try_state::<crate::plugins::PluginRegistry>().map(|r| r.drafts_root()) else {
        return Ok(HashSet::new());
    };
    let at = at.clone();
    tokio::task::spawn_blocking(move || {
        crate::plugins::docs::draft_list(&root)
            .into_iter()
            .filter(|(_, _, m)| m.account_id.as_ref() == Some(&at.account_id) && m.bucket.as_ref() == Some(&at.bucket))
            .filter_map(|(_, _, m)| m.key)
            .collect()
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn move_copy_plan(
    state: State<'_, AppState>,
    op_id: String,
    op: Op,
    src: BucketRef,
    source: Source,
    dst: BucketRef,
    dst_prefix: String,
    on_found: Channel<usize>,
) -> AppResult<PlanSummary> {
    let op_id = validate::require_non_empty("op_id", &op_id)?;
    let (src, dst) = (side(&state, src).await?, side(&state, dst).await?);
    let crosses = src.at != dst.at;
    let src_key_missing = crosses && src.recipient.is_some() && identity(&src.at).await?.is_none();
    let dst_key_missing = crosses && dst.recipient.is_some() && identity(&dst.at).await?.is_none();
    let drafts = if op == Op::Move { drafts(&state, &src.at).await? } else { HashSet::new() };

    let cancel = state.register_bulk(&op_id);
    let found = move |n: usize| {
        let _ = on_found.send(n);
    };
    let built = plan::build(Request { op, src, source, dst, dst_prefix, drafts }, found, &cancel).await;
    state.unregister_bulk(&op_id);
    let mut built = built?;
    built.summary.src_key_missing = src_key_missing;
    built.summary.dst_key_missing = dst_key_missing;
    let summary = built.summary.clone();
    state.move_plan.set(op_id, Arc::new(built));
    Ok(summary)
}

/// Returns when every file has ended.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn move_copy_start(
    state: State<'_, AppState>,
    op_id: String,
    on_existing: OnExisting,
    on_progress: Channel<Progress>,
) -> AppResult<Outcome> {
    let plan = state.move_plan.get(&op_id).ok_or_else(|| AppError::NotFound("move or copy plan".into()))?;
    let (src, dst) = (side(&state, plan.src.clone()).await?, side(&state, plan.dst.clone()).await?);
    let identity = if plan.summary.via_computer { identity(&plan.src).await? } else { None };
    let settings = state.load_settings().await?;
    let most = if plan.summary.via_computer { MAX_WINDOW_LOCAL } else { MAX_WINDOW };
    let window = (2 * settings.transfer_concurrency as usize).clamp(1, most);
    // Emptied at startup, so parts left by a crash do not stay.
    let spool = state
        .db_path
        .parent()
        .ok_or_else(|| AppError::Internal("db_path has no parent".into()))?
        .join(crate::state::STAGE_DIR)
        .join(format!("move-{}", uuid::Uuid::new_v4()));
    // Taken only now, so a refused start can be tried again.
    state.move_plan.clear(&op_id);
    let cancel = state.register_bulk(&op_id);
    let env = Env {
        db: &state.db,
        plan: &plan,
        src,
        dst,
        identity,
        on_existing,
        part_size: settings.part_size_bytes as u64,
        spool: spool.clone(),
        cancel,
    };
    let service = crate::saf::BulkServiceHold::new();
    let outcome = run::run(&env, window, move |p| {
        let _ = on_progress.send(p);
    })
    .await;
    drop(service);
    state.unregister_bulk(&op_id);
    let _ = tokio::fs::remove_dir_all(&spool).await;
    Ok(outcome)
}
