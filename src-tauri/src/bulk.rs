//! Folder-scoped bulk ops (recursive delete) composing store/transfer
//! primitives into single actions, with ProgressSink reporting and cancellation support.

use std::sync::Arc;

use serde::Serialize;
use tokio_util::sync::CancellationToken;

use crate::db::Db;
use crate::error::{AppError, AppResult};
use crate::store::{ListOptions, ObjectStore};
use crate::transfer::{ProgressSink, TransferEvent};

/// Per-key errors kept in a result; `failed` still counts every one.
pub const MAX_DELETE_ERRORS: usize = 100;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BulkDeleteError {
    pub key: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct BulkDeleteResult {
    pub deleted: u64,
    pub failed: u64,
    /// Keys listed so far.
    pub found: u64,
    /// First `MAX_DELETE_ERRORS` per-key failures.
    pub errors: Vec<BulkDeleteError>,
    pub canceled: bool,
    /// Wire error of a hard failure (listing or a whole batch); counts cover the work before it.
    pub error: Option<String>,
}

const DELETE_BATCH: usize = 1000;

struct DeleteRun<'a> {
    db: &'a Db,
    store: Arc<dyn ObjectStore>,
    account_id: &'a str,
    bucket: &'a str,
    sink: ProgressSink,
    transfer_id: String,
    cancel: CancellationToken,
    result: BulkDeleteResult,
}

impl DeleteRun<'_> {
    fn canceled(&self) -> AppResult<()> {
        if self.cancel.is_cancelled() {
            return Err(AppError::Canceled("delete_folder".into()));
        }
        Ok(())
    }

    /// Progress: `bytes_done` = deleted, `bytes_total` = keys found so far (not final).
    fn progress(&self) {
        self.sink.emit(TransferEvent::Progress {
            transfer_id: self.transfer_id.clone(),
            bytes_done: self.result.deleted,
            bytes_total: Some(self.result.found),
        });
    }

    async fn flush(&mut self, buffer: &mut Vec<String>) -> AppResult<()> {
        if buffer.is_empty() {
            return Ok(());
        }
        self.canceled()?;
        let keys = std::mem::take(buffer);
        let outcome = self.store.delete_objects(self.bucket, &keys).await?;
        for k in &outcome.deleted {
            let _ = self.db.cache_remove_object(self.account_id, self.bucket, k).await;
            self.result.deleted += 1;
        }
        for e in outcome.errors {
            self.result.failed += 1;
            if self.result.errors.len() < MAX_DELETE_ERRORS {
                self.result.errors.push(BulkDeleteError {
                    key: e.key,
                    message: e.message.or(e.code).unwrap_or_else(|| "unknown".into()),
                });
            }
        }
        self.progress();
        Ok(())
    }

    async fn run(&mut self, prefix: &str) -> AppResult<()> {
        let mut continuation: Option<String> = None;
        let mut buffer: Vec<String> = Vec::with_capacity(DELETE_BATCH);
        let mut deleted_at_restart: u64 = 0;
        loop {
            self.canceled()?;
            let page = tokio::select! {
                _ = self.cancel.cancelled() => return Err(AppError::Canceled("delete_folder".into())),
                p = self.store.list_objects(
                    self.bucket,
                    ListOptions {
                        prefix: Some(prefix.to_string()),
                        delimiter: None,
                        continuation: continuation.clone(),
                        max_keys: Some(1000),
                    },
                ) => p?,
            };
            self.result.found += page.objects.len() as u64;
            self.progress();

            for obj in page.objects {
                buffer.push(obj.key);
                if buffer.len() >= DELETE_BATCH {
                    self.flush(&mut buffer).await?;
                }
            }

            if !page.is_truncated {
                break;
            }
            continuation = page.continuation;
            if continuation.is_none() {
                // No token: relisting from the top only advances while keys keep
                // disappearing. Stop once a round deletes nothing.
                self.flush(&mut buffer).await?;
                if self.result.deleted == deleted_at_restart {
                    return Err(AppError::Internal(
                        "listing is truncated without a continuation token and no further keys could be deleted".into(),
                    ));
                }
                deleted_at_restart = self.result.deleted;
            }
        }
        self.flush(&mut buffer).await
    }
}

/// Recursively delete under `prefix` via batched DeleteObjects (1000 keys/call),
/// mirroring deletions into the local cache. Cancel and hard failures still return
/// Ok with partial counts (`canceled` / `error`); the sink gets the matching terminal.
#[allow(clippy::too_many_arguments)]
pub async fn delete_folder(
    db: &Db,
    store: Arc<dyn ObjectStore>,
    account_id: &str,
    bucket: &str,
    prefix: &str,
    sink: ProgressSink,
    transfer_id: String,
    cancel: CancellationToken,
) -> AppResult<BulkDeleteResult> {
    // Without the slash the prefix would also match siblings (`photos` and `photos-old/`).
    if !prefix.ends_with('/') {
        return Err(AppError::InvalidInput("prefix must end with /".into()));
    }
    sink.emit(TransferEvent::Started {
        transfer_id: transfer_id.clone(),
        bytes_total: None,
    });
    let mut run = DeleteRun {
        db,
        store,
        account_id,
        bucket,
        sink,
        transfer_id,
        cancel,
        result: BulkDeleteResult::default(),
    };
    let job = run.run(prefix).await;
    let DeleteRun { sink, transfer_id, mut result, .. } = run;
    match job {
        Ok(()) => sink.emit(TransferEvent::Done { transfer_id, etag: None }),
        Err(AppError::Canceled(_)) => {
            result.canceled = true;
            sink.emit(TransferEvent::Canceled { transfer_id });
        }
        Err(e) => {
            let wire = e.to_wire_string();
            result.error = Some(wire.clone());
            sink.emit(TransferEvent::Failed { transfer_id, error: wire });
        }
    }
    Ok(result)
}
