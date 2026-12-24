//! What a saved bulk download asks of the worker for one file, so that a crash at any point
//! never leads to a second fetch or to replacing a file the user changed.

use std::path::Path;
use std::sync::Arc;

use futures::future::BoxFuture;

use crate::error::{AppError, AppResult};
use crate::store::{etag_eq, ObjectStore};

type PlaceFn = dyn Fn(Option<String>, String) -> BoxFuture<'static, AppResult<()>> + Send + Sync;

#[derive(Clone)]
pub struct SavedFile {
    /// The version the user accepted; another one is a conflict.
    pub expect_etag: Option<String>,
    /// Continue the `.cosmog-part` a killed run left.
    pub resume_part: bool,
    place: Arc<PlaceFn>,
}

impl std::fmt::Debug for SavedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SavedFile").finish_non_exhaustive()
    }
}

impl SavedFile {
    /// `place(now, new)` runs right before the finished file takes its name: `now` is the stamp of
    /// the file there, `new` the one it will have. An error leaves the file there alone.
    pub fn new<F>(expect_etag: Option<String>, resume_part: bool, place: F) -> Self
    where
        F: Fn(Option<String>, String) -> BoxFuture<'static, AppResult<()>> + Send + Sync + 'static,
    {
        Self { expect_etag, resume_part, place: Arc::new(place) }
    }

    pub async fn before_place(&self, now: Option<String>, new: String) -> AppResult<()> {
        (self.place)(now, new).await
    }

    pub(super) async fn check_version(&self, store: &Arc<dyn ObjectStore>, bucket: &str, key: &str) -> AppResult<()> {
        let Some(want) = &self.expect_etag else { return Ok(()) };
        let head = store.head_object(bucket, key).await?;
        if head.etag.as_deref().is_some_and(|got| !etag_eq(got, want)) {
            return Err(AppError::Conflict(format!("{key}: changed in the bucket since the download was accepted")));
        }
        Ok(())
    }
}

/// Identifies a file's content cheaply; a rename keeps it, an edit does not.
pub fn stamp(size: u64, mtime: u128) -> String {
    format!("{size}:{mtime}")
}

pub fn stamp_of(m: &std::fs::Metadata) -> String {
    let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
    stamp(m.len(), mtime.map_or(0, |d| d.as_nanos()))
}

/// Of the entry itself: a link is not followed.
pub(super) async fn stamp_at(path: &Path) -> Option<String> {
    tokio::fs::symlink_metadata(path).await.ok().map(|m| stamp_of(&m))
}
