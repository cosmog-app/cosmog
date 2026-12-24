//! Unfinished multipart uploads of a bucket: list them, remove one, or all older than an age.
//! Every abort goes through [`remove`], which refuses uploads Cosmog still needs.

mod claims;

use std::sync::Arc;

use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

pub use claims::{Claims, InUse};

use crate::db::Db;
use crate::error::{AppError, AppResult};
use crate::store::{ObjectStore, PendingMultipartUpload};

/// Another program's upload may run for hours, so nothing younger is ever removed in bulk.
pub const MIN_AGE_SECS: i64 = 86_400;
const PARALLEL: usize = 4;
/// That many failures in a row means the rest would fail too.
const MAX_FAILS_IN_A_ROW: usize = 20;

#[derive(Debug, Serialize)]
pub struct ListedUpload {
    #[serde(flatten)]
    pub upload: PendingMultipartUpload,
    pub in_use: Option<InUse>,
}

#[derive(Debug, Serialize)]
pub struct UploadsPage {
    pub uploads: Vec<ListedUpload>,
    pub continuation: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UploadRef {
    pub key: String,
    pub upload_id: String,
}

/// What a bulk removal with this `cutoff` would do; shown before the user accepts.
#[derive(Debug, Clone, Serialize)]
pub struct StaleSummary {
    /// Unix seconds; only uploads started before it are removed.
    pub cutoff: i64,
    pub count: usize,
    pub in_use: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct CleanupResult {
    pub removed: usize,
    /// Became needed by Cosmog after the count.
    pub in_use: usize,
    pub failed: usize,
    /// First failure, as a wire error.
    pub error: Option<String>,
    pub canceled: bool,
}

/// Newest allowed cutoff is one day ago, whatever the caller asks for.
pub fn cutoff_for(now: i64, older_than_secs: i64) -> i64 {
    now.saturating_sub(older_than_secs.max(MIN_AGE_SECS))
}

async fn raw_page(
    store: &Arc<dyn ObjectStore>, bucket: &str, from: Option<String>,
) -> AppResult<(Vec<PendingMultipartUpload>, Option<String>)> {
    let (uploads, next) = store.list_multipart_uploads(bucket, None, from.clone()).await?;
    if next.is_some() && next == from {
        return Err(AppError::S3("list_multipart_uploads: the provider repeats the same page".into()));
    }
    Ok((uploads, next))
}

pub async fn list_page(db: &Db, store: &Arc<dyn ObjectStore>, bucket: &str, from: Option<String>) -> AppResult<UploadsPage> {
    let (uploads, continuation) = raw_page(store, bucket, from).await?;
    let claims = Claims::load(db).await?;
    let uploads = uploads
        .into_iter()
        .map(|u| ListedUpload { in_use: claims.of(bucket, &u.key, &u.upload_id), upload: u })
        .collect();
    Ok(UploadsPage { uploads, continuation })
}

/// Stored bytes per upload, one ListParts each; None where the provider does not tell.
pub async fn sizes(store: &Arc<dyn ObjectStore>, bucket: &str, uploads: Vec<UploadRef>) -> Vec<Option<u64>> {
    stream::iter(uploads)
        .map(|u| async move { store.multipart_upload_size(bucket, &u.key, &u.upload_id).await.ok() })
        .buffered(PARALLEL)
        .collect()
        .await
}

/// Aborts one upload unless Cosmog needs it (`conflict`). One that is already gone is a success.
pub async fn remove(db: &Db, store: &Arc<dyn ObjectStore>, bucket: &str, u: &UploadRef) -> AppResult<()> {
    if Claims::load(db).await?.of(bucket, &u.key, &u.upload_id).is_some() {
        return Err(AppError::Conflict(format!("{}: upload is in use by Cosmog", u.key)));
    }
    match store.abort_multipart_upload(bucket, &u.key, &u.upload_id).await {
        Err(AppError::UploadNotFound(_)) => Ok(()),
        r => r,
    }
}

/// Everything started before `cutoff`, split into removable uploads and a count of needed ones.
/// Uploads without a start time are left out: their age is unknown.
async fn stale(
    db: &Db, store: &Arc<dyn ObjectStore>, bucket: &str, cutoff: i64, cancel: &CancellationToken,
) -> AppResult<(Vec<UploadRef>, usize)> {
    let mut old = Vec::new();
    let mut from = None;
    loop {
        let (page, next) = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AppError::Canceled("listing unfinished uploads".into())),
            r = raw_page(store, bucket, from) => r?,
        };
        old.extend(
            page.into_iter()
                .filter(|u| u.initiated_at.is_some_and(|t| t < cutoff))
                .map(|u| UploadRef { key: u.key, upload_id: u.upload_id }),
        );
        if next.is_none() {
            break;
        }
        from = next;
    }
    let claims = Claims::load(db).await?;
    let all = old.len();
    old.retain(|u| claims.of(bucket, &u.key, &u.upload_id).is_none());
    let in_use = all - old.len();
    Ok((old, in_use))
}

pub async fn count_stale(
    db: &Db, store: &Arc<dyn ObjectStore>, bucket: &str, cutoff: i64, cancel: &CancellationToken,
) -> AppResult<StaleSummary> {
    let (old, in_use) = stale(db, store, bucket, cutoff, cancel).await?;
    Ok(StaleSummary { cutoff, count: old.len(), in_use })
}

/// Lists fully before the first abort, so removing never shifts a page. `progress` gets
/// (handled, total).
pub async fn remove_stale(
    db: &Db, store: &Arc<dyn ObjectStore>, bucket: &str, cutoff: i64,
    progress: impl Fn(usize, usize), cancel: &CancellationToken,
) -> AppResult<CleanupResult> {
    let mut out = CleanupResult::default();
    let old = match stale(db, store, bucket, cutoff, cancel).await {
        Ok((old, in_use)) => {
            out.in_use = in_use;
            old
        }
        Err(AppError::Canceled(_)) => return Ok(CleanupResult { canceled: true, ..out }),
        Err(e) => return Err(e),
    };
    let total = old.len();
    progress(0, total);
    let mut results = stream::iter(old)
        .map(|u| async move {
            // Checked before each abort: a started request is always counted.
            if cancel.is_cancelled() {
                return None;
            }
            Some(remove(db, store, bucket, &u).await)
        })
        .buffer_unordered(PARALLEL);
    let (mut handled, mut fails_in_a_row) = (0, 0);
    while let Some(r) = results.next().await {
        let Some(r) = r else {
            out.canceled = true;
            continue;
        };
        handled += 1;
        match r {
            Ok(()) => {
                out.removed += 1;
                fails_in_a_row = 0;
            }
            Err(AppError::Conflict(_)) => out.in_use += 1,
            Err(e) => {
                out.failed += 1;
                fails_in_a_row += 1;
                out.error.get_or_insert_with(|| e.to_wire_string());
                if fails_in_a_row >= MAX_FAILS_IN_A_ROW {
                    break;
                }
            }
        }
        progress(handled, total);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cutoff_is_never_younger_than_a_day() {
        let now = 1_800_000_000;
        assert_eq!(cutoff_for(now, 7 * 86_400), now - 7 * 86_400);
        for asked in [0, 60, -5, i64::MIN] {
            assert_eq!(cutoff_for(now, asked), now - MIN_AGE_SECS, "asked for {asked}");
        }
    }
}
