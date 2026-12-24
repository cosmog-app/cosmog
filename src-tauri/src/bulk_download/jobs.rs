//! Saved downloads from start to end. A job is deleted once nothing is left to do; one that was
//! paused, gave up or has failed files stays until it is resumed or discarded.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::dest::Dest;
use super::plan::Plan;
use super::run::{run_saved, Job, Outcome, Progress};
use super::saved::Saved;
use super::OnExisting;
use crate::db::bulk_download::{BulkJobRow, PAUSED, RUNNING};
use crate::db::Db;
use crate::error::{AppError, AppResult};
use crate::store::ObjectStore;
use crate::transfer::TransferManager;

pub struct Ctx<'a> {
    pub db: &'a Db,
    pub transfers: &'a TransferManager,
    pub store: Arc<dyn ObjectStore>,
    /// Files in the transfer queue at once.
    pub window: usize,
}

/// Saves an accepted plan, then runs it.
pub async fn start(
    ctx: Ctx<'_>,
    id: &str,
    name: &str,
    plan: Arc<Plan>,
    dest: Dest,
    on_existing: OnExisting,
    progress: impl Fn(Progress),
    cancel: CancellationToken,
) -> AppResult<Outcome> {
    let row = BulkJobRow {
        id: id.into(),
        account_id: plan.account_id.clone(),
        bucket: plan.bucket.clone(),
        name: name.into(),
        root: dest.root(),
        mount: dest.mount(),
        on_existing: on_existing.as_str().into(),
        state: String::new(),
        files: plan.files.len() as i64,
        bytes: plan.summary.bytes as i64,
        done: 0,
        skipped: 0,
        failed: 0,
        bytes_done: 0,
        error: None,
        created_at: chrono::Utc::now().timestamp(),
    };
    let saved = match Saved::create(ctx.db, row, &plan, &dest, &cancel).await {
        Err(AppError::Canceled(_)) => return Ok(Outcome { canceled: true, ..Default::default() }),
        r => r?,
    };
    execute(ctx, id, Job { plan, dest, on_existing, window: 0 }, saved, progress, cancel).await
}

/// Runs what is left of a job. The caller makes sure that it is not running already.
pub async fn resume(ctx: Ctx<'_>, id: &str, progress: impl Fn(Progress), cancel: CancellationToken) -> AppResult<Outcome> {
    let job = ctx.db.bd_get_job(id).await?;
    let ready = async {
        let dest = Dest::reopen(&job.root, job.mount.as_deref()).await?;
        // One clear error instead of the same one for every file.
        match ctx.store.head_bucket(&job.bucket).await {
            // Keys limited to some prefixes may not ask about the bucket itself.
            Err(e) if !matches!(e, AppError::AccessDenied(_) | AppError::Unsupported(_)) => return Err(e),
            _ => {}
        }
        let (plan, saved) = Saved::load(ctx.db, ctx.transfers, id).await?;
        Ok((dest, plan, saved))
    };
    let (dest, plan, saved) = match ready.await {
        Ok(r) => r,
        Err(e) => {
            refused(ctx.db, id, &e).await;
            return Err(e);
        }
    };
    let on_existing = OnExisting::parse(&job.on_existing);
    execute(ctx, id, Job { plan: Arc::new(plan), dest, on_existing, window: 0 }, saved, progress, cancel).await
}

/// Keeps the job with the reason why it could not go on.
pub async fn refused(db: &Db, id: &str, e: &AppError) {
    if let Err(e) = db.bd_set_state(id, PAUSED, Some(e.to_wire_string())).await {
        tracing::warn!(job = %id, "download state not saved: {e}");
    }
}

async fn execute(ctx: Ctx<'_>, id: &str, job: Job, saved: Saved, progress: impl Fn(Progress), cancel: CancellationToken) -> AppResult<Outcome> {
    ctx.db.bd_set_state(id, RUNNING, None).await?;
    let job = Job { window: ctx.window, ..job };
    let mut out = run_saved(ctx.transfers, ctx.store, job, Some(saved), progress, cancel).await;
    if out.canceled {
        out.paused = ctx.db.bd_get_job(id).await?.state == PAUSED;
        if out.paused {
            // The job fetches these again; a retry by hand would be a second one.
            ctx.db.delete_transfer_rows(std::mem::take(&mut out.canceled_rows)).await?;
        } else {
            ctx.db.bd_delete_job(id).await?;
        }
        return Ok(out);
    }
    match out.stopped.clone().or_else(|| out.first_error.as_ref().map(|e| e.error.clone())) {
        Some(e) => ctx.db.bd_set_state(id, PAUSED, Some(e)).await?,
        None => ctx.db.bd_delete_job(id).await?,
    }
    Ok(out)
}
