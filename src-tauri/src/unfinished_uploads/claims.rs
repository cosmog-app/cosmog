//! Uploads Cosmog itself is running, has paused or can resume: these are never aborted here.

use std::collections::HashMap;

use serde::Serialize;

use crate::db::transfers::TransferStatus;
use crate::db::Db;
use crate::error::AppResult;
use crate::store::live_uploads;

/// Ordered: when several rows claim one upload, the most active one wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum InUse {
    /// Stopped, but Retry in Transfers continues it.
    Resumable,
    Paused,
    Running,
}

#[derive(Default)]
pub struct Claims {
    by_id: HashMap<String, InUse>,
    /// (bucket, key) of uploads whose id is not known yet: any upload of that key may be theirs.
    starting: HashMap<(String, String), InUse>,
}

impl Claims {
    /// Load after listing: an upload that starts in between is then still recognised.
    pub async fn load(db: &Db) -> AppResult<Self> {
        let mut c = Self::default();
        for r in db.upload_claims().await? {
            let state = match r.status {
                TransferStatus::Pending | TransferStatus::Active => InUse::Running,
                TransferStatus::Paused => InUse::Paused,
                _ => InUse::Resumable,
            };
            c.add(r.bucket, r.key, r.upload_id, state);
        }
        for u in live_uploads::snapshot() {
            c.add(u.bucket, u.key, u.upload_id, InUse::Running);
        }
        Ok(c)
    }

    fn add(&mut self, bucket: String, key: String, upload_id: Option<String>, state: InUse) {
        let slot = match upload_id {
            Some(id) => self.by_id.entry(id).or_insert(state),
            None => self.starting.entry((bucket, key)).or_insert(state),
        };
        *slot = state.max(*slot);
    }

    pub fn of(&self, bucket: &str, key: &str, upload_id: &str) -> Option<InUse> {
        let starting = self.starting.get(&(bucket.to_string(), key.to_string()));
        self.by_id.get(upload_id).copied().max(starting.copied())
    }
}
