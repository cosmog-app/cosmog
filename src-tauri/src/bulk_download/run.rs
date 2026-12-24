//! Runs an accepted plan. Only a small window of files is in the transfer queue at a time, so
//! a huge folder does not create a row and a task per file up front.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::dest::Dest;
use super::local::State;
use super::plan::{Plan, PlanFile};
use super::saved::{Saved, Verdict};
use super::OnExisting;
use crate::error::{AppError, AppResult};
use crate::store::{GetOptions, ObjectStore};
use crate::transfer::saf_dest::SafDest;
use crate::transfer::{remove_leftovers, ProgressSink, TransferEvent, TransferManager};

/// This many failures in a row means the cause is shared (offline, disk full): stop trying.
const MAX_FAILURES_IN_A_ROW: usize = 20;
/// Above this, finished rows are dropped so they don't push failed ones out of the history.
const KEEP_DONE_ROWS: usize = 200;
const TICK: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Default, Serialize)]
pub struct Progress {
    pub files: usize,
    pub done: usize,
    pub failed: usize,
    /// Left alone because a local file was already there.
    pub skipped: usize,
    pub bytes: u64,
    pub bytes_done: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Outcome {
    #[serde(flatten)]
    pub progress: Progress,
    pub canceled: bool,
    /// Canceled to go on later: the job is kept.
    pub paused: bool,
    #[serde(skip)]
    pub canceled_rows: Vec<String>,
    /// Wire error when it gave up early; files never tried are neither done nor failed.
    pub stopped: Option<String>,
    pub first_error: Option<FileError>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileError {
    pub key: String,
    pub error: String,
}

pub struct Job {
    pub plan: Arc<Plan>,
    pub dest: Dest,
    pub on_existing: OnExisting,
    /// Files in the transfer queue at once.
    pub window: usize,
}

enum Started {
    /// Transfer id, and whether the worker left a local file alone.
    Queued(String, Arc<AtomicBool>),
    Kept,
    /// Already downloaded before a crash.
    Done,
}

struct Run<'a> {
    plan: &'a Plan,
    on_existing: OnExisting,
    transfers: &'a TransferManager,
    store: Arc<dyn ObjectStore>,
    dest: Dest,
    out: Outcome,
    live_bytes: Arc<AtomicI64>,
    ended: mpsc::UnboundedSender<(usize, TransferEvent)>,
    failures_in_a_row: usize,
    saved: Option<Saved>,
    /// Bytes of finished files, without those still running.
    finished_bytes: u64,
    cancel: CancellationToken,
}

pub async fn run(
    transfers: &TransferManager,
    store: Arc<dyn ObjectStore>,
    job: Job,
    progress: impl Fn(Progress),
    cancel: CancellationToken,
) -> Outcome {
    run_saved(transfers, store, job, None, progress, cancel).await
}

/// With `saved`, what is done is recorded so that a restart can go on from there.
pub async fn run_saved(
    transfers: &TransferManager,
    store: Arc<dyn ObjectStore>,
    job: Job,
    saved: Option<Saved>,
    progress: impl Fn(Progress),
    cancel: CancellationToken,
) -> Outcome {
    let Job { plan, dest, on_existing, window } = job;
    let files = &plan.files;
    let (ended, mut ended_rx) = mpsc::unbounded_channel();
    let base = match &saved {
        Some(s) => s.base.clone(),
        None => Progress { files: files.len(), bytes: plan.summary.bytes, ..Default::default() },
    };
    let mut r = Run {
        plan: &plan,
        on_existing,
        transfers,
        store,
        dest,
        live_bytes: Arc::new(AtomicI64::new(base.bytes_done as i64)),
        finished_bytes: base.bytes_done,
        out: Outcome { progress: base, ..Default::default() },
        ended,
        failures_in_a_row: 0,
        saved,
        cancel: cancel.clone(),
    };

    for d in &plan.dirs {
        if cancel.is_cancelled() {
            break;
        }
        if let Err(e) = r.dest.make_dir(d).await {
            tracing::warn!("folder marker not created locally: {e}");
        }
        if let Some(s) = &mut r.saved {
            s.dir_made(d);
        }
        r.save(false).await;
    }

    let mut in_flight: HashMap<usize, (String, Arc<AtomicBool>)> = HashMap::new();
    let mut next = 0;
    let mut tick = tokio::time::interval(TICK);
    loop {
        // Skipped files never wait below, so report and check for a cancel here too.
        while in_flight.len() < window.max(1) && next < files.len() && r.out.stopped.is_none() && !cancel.is_cancelled() {
            match r.start(next, &files[next]).await {
                Ok(Started::Queued(id, kept)) => {
                    in_flight.insert(next, (id, kept));
                }
                Ok(Started::Kept) => r.kept(&files[next]),
                Ok(Started::Done) => {
                    r.live_bytes.fetch_add(files[next].size as i64, Ordering::Relaxed);
                    r.done(&files[next]);
                }
                Err(e) => r.failed(&files[next], e.to_wire_string(), e.code()),
            }
            next += 1;
            if next % 500 == 0 {
                progress(r.snapshot());
                r.save(false).await;
            }
        }
        if cancel.is_cancelled() && !r.out.canceled {
            r.out.canceled = true;
            for (id, _) in in_flight.values() {
                let _ = transfers.cancel(id);
            }
        }
        if in_flight.is_empty() {
            break;
        }
        tokio::select! {
            Some((i, event)) = ended_rx.recv() => {
                if let Some((id, kept)) = in_flight.remove(&i) {
                    r.settle(&files[i], id, kept.load(Ordering::SeqCst), event).await;
                }
            }
            _ = cancel.cancelled(), if !r.out.canceled => {}
            _ = tick.tick() => {
                progress(r.snapshot());
                r.save(true).await;
            }
        }
    }
    r.save(true).await;
    r.out.progress = r.snapshot();
    progress(r.out.progress.clone());
    r.out
}

impl Run<'_> {
    /// Queues one file, unless the local one stays.
    async fn start(&mut self, index: usize, f: &PlanFile) -> AppResult<Started> {
        // Checked again here: the folder may have changed since the user accepted.
        let (dest, state) = self.dest.place(&f.rel).await?;
        let verdict = match (&state, &self.saved) {
            (State::File(now), Some(s)) => s.verdict(index, self.on_existing, now),
            (State::File(_), None) if self.on_existing == OnExisting::Skip => Verdict::Keep,
            _ => Verdict::Replace,
        };
        if verdict != Verdict::Replace && self.saved.as_ref().is_some_and(Saved::resumed) && SafDest::parse(&dest).is_none() {
            remove_leftovers(&dest).await;
        }
        match verdict {
            Verdict::Replace => {}
            Verdict::Keep => return Ok(Started::Kept),
            Verdict::Ours => return Ok(Started::Done),
            Verdict::Unfinished => return Err(AppError::Io(format!("an unfinished copy is in the way, delete it and resume: {}", f.rel))),
        }
        match state {
            State::Blocked => return Err(AppError::Io(format!("a folder is in the way: {}", f.rel))),
            _ => {}
        }
        let (live, ended, size) = (self.live_bytes.clone(), self.ended.clone(), f.size as i64);
        let seen = AtomicI64::new(0);
        let sink = ProgressSink::from_fn(move |e| match e {
            TransferEvent::Progress { bytes_done, .. } => {
                let now = bytes_done as i64;
                live.fetch_add(now - seen.swap(now, Ordering::Relaxed), Ordering::Relaxed);
            }
            TransferEvent::Done { .. } | TransferEvent::Failed { .. } | TransferEvent::Canceled { .. } => {
                let end = if matches!(e, TransferEvent::Done { .. }) { size } else { 0 };
                live.fetch_add(end - seen.swap(end, Ordering::Relaxed), Ordering::Relaxed);
                let _ = ended.send((index, e));
            }
            _ => {}
        });
        let (saved, kept) = match &self.saved {
            Some(s) => {
                let (file, kept) = s.file(index, f, self.on_existing);
                (Some(file), kept)
            }
            None => (None, Arc::default()),
        };
        let id = self
            .transfers
            .enqueue_bulk_download(
                self.store.clone(),
                self.plan.account_id.clone(),
                self.plan.bucket.clone(),
                f.key.clone(),
                dest,
                GetOptions { saved, ..Default::default() },
                sink,
            )
            .await?;
        Ok(Started::Queued(id, kept))
    }

    fn done(&mut self, f: &PlanFile) {
        self.out.progress.done += 1;
        self.finished_bytes += f.size;
        self.failures_in_a_row = 0;
        self.forget(f);
    }

    fn kept(&mut self, f: &PlanFile) {
        self.out.progress.skipped += 1;
        self.forget(f);
    }

    /// Nothing left to do for this file.
    fn forget(&mut self, f: &PlanFile) {
        if let Some(s) = &mut self.saved {
            s.finished(f);
        }
    }

    async fn save(&mut self, all: bool) {
        if let Some(s) = &mut self.saved {
            s.flush(&self.out.progress, self.finished_bytes, all).await;
        }
    }

    async fn settle(&mut self, f: &PlanFile, id: String, kept: bool, event: TransferEvent) {
        match event {
            // The row would offer a retry that replaces the file after all.
            _ if kept => {
                self.kept(f);
                let _ = self.transfers.delete_one(&id).await;
            }
            TransferEvent::Done { .. } => {
                self.done(f);
                if self.plan.files.len() > KEEP_DONE_ROWS {
                    let _ = self.transfers.delete_one(&id).await;
                }
            }
            TransferEvent::Failed { error, .. } => {
                let code = serde_json::from_str::<serde_json::Value>(&error)
                    .ok()
                    .and_then(|v| v["code"].as_str().map(String::from))
                    .unwrap_or_default();
                self.failed(f, error, &code);
            }
            _ if self.cancel.is_cancelled() => self.out.canceled_rows.push(id),
            // Canceled by hand in Transfers: not wanted any more.
            _ => self.forget(f),
        }
    }

    fn failed(&mut self, f: &PlanFile, error: String, code: &str) {
        self.out.progress.failed += 1;
        // These say something about one object only.
        if !matches!(code, "archived" | "object_not_found" | "conflict") {
            self.failures_in_a_row += 1;
        }
        if self.failures_in_a_row >= MAX_FAILURES_IN_A_ROW && self.out.stopped.is_none() {
            self.out.stopped = Some(error.clone());
        }
        if let Some(s) = self.saved.as_mut().filter(|_| code == "conflict") {
            s.changed(f);
        }
        self.out.first_error.get_or_insert(FileError { key: f.key.clone(), error });
    }

    fn snapshot(&self) -> Progress {
        Progress { bytes_done: self.live_bytes.load(Ordering::Relaxed).max(0) as u64, ..self.out.progress.clone() }
    }
}
