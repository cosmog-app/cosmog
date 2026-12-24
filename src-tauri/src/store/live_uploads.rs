//! Multipart uploads this process is working on right now. Server-side copies have no transfer
//! row, so this is the only record that keeps the unfinished-uploads cleanup away from them.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};

#[derive(Debug, Clone)]
pub struct LiveUpload {
    pub bucket: String,
    pub key: String,
    /// None until the provider has answered with an id.
    pub upload_id: Option<String>,
}

static LIVE: LazyLock<Mutex<HashMap<u64, LiveUpload>>> = LazyLock::new(Default::default);
static NEXT: AtomicU64 = AtomicU64::new(0);

/// Unregisters on drop, so a canceled or failed operation never leaves a stale claim.
pub struct LiveGuard(u64);

/// Call before the upload is created, so there is no moment when it exists unregistered.
pub fn register(bucket: &str, key: &str) -> LiveGuard {
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let up = LiveUpload { bucket: bucket.into(), key: key.into(), upload_id: None };
    LIVE.lock().unwrap().insert(n, up);
    LiveGuard(n)
}

impl LiveGuard {
    pub fn set_id(&self, upload_id: &str) {
        if let Some(u) = LIVE.lock().unwrap().get_mut(&self.0) {
            u.upload_id = Some(upload_id.into());
        }
    }
}

impl Drop for LiveGuard {
    fn drop(&mut self) {
        LIVE.lock().unwrap().remove(&self.0);
    }
}

pub fn snapshot() -> Vec<LiveUpload> {
    LIVE.lock().unwrap().values().cloned().collect()
}
