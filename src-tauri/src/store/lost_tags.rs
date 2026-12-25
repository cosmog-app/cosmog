//! Writes that went through although the file's old tags could not be read or carried over.
//! They happen deep inside saves, renames and move jobs, so they are announced to whoever listens.

use std::sync::LazyLock;

use serde::Serialize;
use tokio::sync::broadcast;

use crate::error::AppError;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LostTags {
    pub bucket: String,
    pub key: String,
}

static LOST: LazyLock<broadcast::Sender<LostTags>> = LazyLock::new(|| broadcast::channel(1024).0);

/// Call once the write succeeded: a failed one leaves the old tags in place.
pub fn report(bucket: &str, key: &str) {
    // Fails only when nobody listens.
    let _ = LOST.send(LostTags { bucket: bucket.into(), key: key.into() });
}

pub fn subscribe() -> broadcast::Receiver<LostTags> {
    LOST.subscribe()
}

/// False when the failed read means that there was nothing to lose.
pub fn may_have_tags(e: &AppError) -> bool {
    !e.is_not_found() && !matches!(e, AppError::Unsupported(_))
}
