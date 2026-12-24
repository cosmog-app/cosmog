//! The saved side of a running download: what is still to do, and which local files it may replace.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::dest::Dest;
use super::plan::{Plan, PlanFile};
use super::run::Progress;
use super::tree::split;
use super::{local, OnExisting};
use crate::db::bulk_download::{BulkCounts, BulkItem, BulkJobRow};
use crate::db::Db;
use crate::error::{AppError, AppResult};
use crate::saf::docs::DIRECT;
use crate::transfer::saf_dest::SafDest;
use crate::transfer::saved_file::SavedFile;
use crate::transfer::TransferManager;

const SAVE_BATCH: usize = 1000;
const LOAD_BATCH: i64 = 5000;
/// Finished files are written in groups; a crash before that is caught by their stamps.
const SETTLE_BATCH: usize = 500;

/// Stamps of one file, see `BulkItem`.
#[derive(Debug, Clone, Default)]
struct Mark {
    old: Option<String>,
    wrote: Option<String>,
}

/// What to do about a file that is already at the destination.
#[derive(Debug, PartialEq)]
pub enum Verdict {
    Replace,
    Keep,
    /// This job wrote it just before it was killed.
    Ours,
    /// Cut off by the kill, and maybe edited since: only the user can tell.
    Unfinished,
}

pub struct Saved {
    db: Db,
    job_id: String,
    resumed: bool,
    pub base: Progress,
    /// By index in the plan; most files have none.
    marks: HashMap<usize, Mark>,
    finished: Vec<String>,
    changed: Vec<String>,
    /// Failures counted in the saved row.
    failed: usize,
}

fn dir_key(rel: &str) -> String {
    format!("{rel}/")
}

/// The user agreed to replace the file seen when they accepted, and no other.
fn may_replace(policy: OnExisting, old: Option<&str>, now: &str, resumed: bool) -> bool {
    // A provider without mtimes cannot show that a file is still the same after a restart.
    let provable = !resumed || !now.ends_with(":0");
    policy == OnExisting::Overwrite && provable && old == Some(now)
}

impl Saved {
    /// Writes the accepted plan. `Canceled` when `cancel` fires; nothing is left behind then.
    pub async fn create(db: &Db, job: BulkJobRow, plan: &Arc<Plan>, dest: &Dest, cancel: &CancellationToken) -> AppResult<Self> {
        let mut s = Self {
            db: db.clone(),
            job_id: job.id.clone(),
            resumed: false,
            base: Progress { files: plan.files.len(), bytes: plan.summary.bytes, ..Default::default() },
            marks: HashMap::new(),
            finished: Vec::new(),
            changed: Vec::new(),
            failed: 0,
        };
        let policy = OnExisting::parse(&job.on_existing);
        db.bd_insert_job(job).await?;
        if let Err(e) = s.write_items(plan, dest, policy, cancel).await {
            let _ = db.bd_delete_job(&s.job_id).await;
            return Err(e);
        }
        Ok(s)
    }

    async fn write_items(&mut self, plan: &Arc<Plan>, dest: &Dest, policy: OnExisting, cancel: &CancellationToken) -> AppResult<()> {
        for dirs in plan.dirs.chunks(SAVE_BATCH) {
            let items = dirs.iter().map(|d| BulkItem { key: dir_key(d), rel: d.clone(), dir: true, ..Default::default() });
            self.db.bd_insert_items(&self.job_id, items.collect()).await?;
        }
        for (n, files) in plan.files.chunks(SAVE_BATCH).enumerate() {
            if cancel.is_cancelled() {
                return Err(AppError::Canceled("download".into()));
            }
            let start = n * SAVE_BATCH;
            let old = match policy {
                OnExisting::Overwrite => dest.stamps(plan.clone(), start..start + files.len()).await?,
                OnExisting::Skip => vec![None; files.len()],
            };
            let mut items = Vec::with_capacity(files.len());
            for (i, (f, old)) in files.iter().zip(old).enumerate() {
                if old.is_some() {
                    self.marks.insert(start + i, Mark { old: old.clone(), wrote: None });
                }
                items.push(BulkItem {
                    key: f.key.clone(),
                    rel: f.rel.clone(),
                    size: f.size as i64,
                    etag: f.etag.clone(),
                    old,
                    ..Default::default()
                });
            }
            self.db.bd_insert_items(&self.job_id, items).await?;
        }
        Ok(())
    }

    /// What is left of a saved job.
    pub async fn load(db: &Db, transfers: &TransferManager, id: &str) -> AppResult<(Plan, Self)> {
        claim_files(db, transfers, &db.bd_get_job(id).await?).await?;
        let job = db.bd_get_job(id).await?;
        let base = Progress {
            files: job.files.max(0) as usize,
            bytes: job.bytes.max(0) as u64,
            done: job.done.max(0) as usize,
            skipped: job.skipped.max(0) as usize,
            bytes_done: job.bytes_done.max(0) as u64,
            // Failed files are still items, so they are tried again.
            failed: 0,
        };
        let mut plan = Plan { account_id: job.account_id, bucket: job.bucket, files: vec![], dirs: vec![], summary: Default::default() };
        let mut marks = HashMap::new();
        let mut after = None;
        loop {
            let items = db.bd_items(id, after.take(), LOAD_BATCH).await?;
            let Some(last) = items.last() else { break };
            after = Some(last.key.clone());
            for i in items {
                if i.dir {
                    plan.dirs.push(i.rel);
                    continue;
                }
                if i.old.is_some() || i.wrote.is_some() {
                    marks.insert(plan.files.len(), Mark { old: i.old, wrote: i.wrote });
                }
                plan.files.push(PlanFile { key: i.key, rel: i.rel, size: i.size.max(0) as u64, etag: i.etag });
            }
        }
        let saved = Self { db: db.clone(), job_id: id.into(), resumed: true, base, marks, finished: vec![], changed: vec![], failed: 0 };
        Ok((plan, saved))
    }

    pub fn resumed(&self) -> bool {
        self.resumed
    }

    /// `now` is the stamp of the file at the destination.
    pub fn verdict(&self, index: usize, policy: OnExisting, now: &str) -> Verdict {
        let mark = self.marks.get(&index).cloned().unwrap_or_default();
        if let Some(size) = mark.wrote.as_deref().and_then(|w| w.strip_prefix(DIRECT)) {
            return if now.split(':').next() == Some(size) { Verdict::Ours } else { Verdict::Unfinished };
        }
        if mark.wrote.as_deref() == Some(now) {
            return Verdict::Ours;
        }
        if may_replace(policy, mark.old.as_deref(), now, self.resumed) { Verdict::Replace } else { Verdict::Keep }
    }

    /// The worker's checks for one file, and a flag it sets when it leaves a local file alone.
    pub fn file(&self, index: usize, f: &PlanFile, policy: OnExisting) -> (SavedFile, Arc<AtomicBool>) {
        let kept = Arc::new(AtomicBool::new(false));
        let old = self.marks.get(&index).and_then(|m| m.old.clone());
        let (db, id, key, flag, resumed) = (self.db.clone(), self.job_id.clone(), f.key.clone(), kept.clone(), self.resumed);
        let place = move |now: Option<String>, new: String| -> futures::future::BoxFuture<'static, AppResult<()>> {
            let (db, id, key, flag, old) = (db.clone(), id.clone(), key.clone(), flag.clone(), old.clone());
            Box::pin(async move {
                if now.is_some_and(|now| !may_replace(policy, old.as_deref(), &now, resumed)) {
                    flag.store(true, Ordering::SeqCst);
                    return Err(AppError::Canceled("a local file is in the way".into()));
                }
                db.bd_set_wrote(&id, &key, new).await
            })
        };
        // A first run downloads what is there now, as it always did; later the user may not expect a change.
        let etag = f.etag.clone().filter(|_| resumed);
        (SavedFile::new(etag, resumed, place), kept)
    }

    pub fn finished(&mut self, f: &PlanFile) {
        self.finished.push(f.key.clone());
    }

    pub fn dir_made(&mut self, rel: &str) {
        self.finished.push(dir_key(rel));
    }

    /// Reported once; the next try takes the version that is there.
    pub fn changed(&mut self, f: &PlanFile) {
        self.changed.push(f.key.clone());
    }

    /// Writes what ended since; unless `all`, only once it is worth a transaction.
    pub async fn flush(&mut self, p: &Progress, finished_bytes: u64, all: bool) {
        let n = self.finished.len() + self.changed.len();
        if (n == 0 && p.failed == self.failed) || (!all && n < SETTLE_BATCH) {
            return;
        }
        self.failed = p.failed;
        let c = BulkCounts { done: p.done as i64, skipped: p.skipped as i64, failed: p.failed as i64, bytes_done: finished_bytes as i64 };
        let (finished, changed) = (std::mem::take(&mut self.finished), std::mem::take(&mut self.changed));
        if let Err(e) = self.db.bd_settle(&self.job_id, finished, changed, c).await {
            tracing::warn!(job = %self.job_id, "download progress not saved: {e}");
        }
    }
}

/// Before a resume: each file belongs to the job or to a row in Transfers, never both. A row the
/// user retried keeps the file; ended rows go, since the job fetches the file itself.
async fn claim_files(db: &Db, transfers: &TransferManager, job: &BulkJobRow) -> AppResult<()> {
    let mut stale = Vec::new();
    for (row, item) in db.bd_rows_of_items(job).await? {
        if !is_target(&row.local_path, &job.root, &item.rel) {
            continue;
        }
        if transfers.is_live(&row.id) {
            db.bd_hand_over(&job.id, &item).await?;
        } else {
            stale.push(row.id);
        }
    }
    db.delete_transfer_rows(stale).await?;
    Ok(())
}

fn is_target(local_path: &str, root: &str, rel: &str) -> bool {
    let path = Path::new(local_path);
    match SafDest::parse(path) {
        Some(d) => d.tree_uri == root && d.name == split(rel).1,
        None => path == local::join(Path::new(root), rel),
    }
}

#[cfg(test)]
#[path = "saved_tests.rs"]
mod tests;
