//! Runs an accepted plan, a few files at a time.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures::stream::FuturesUnordered;
use futures::StreamExt;

use super::item::{process, Ended, Env};
use super::plan::Item;
use crate::bulk_download::run::{FileError, Outcome, Progress};
use crate::error::AppError;

/// This many failures in a row means the cause is shared (offline, no access): stop trying.
const MAX_FAILURES_IN_A_ROW: usize = 20;
const TICK: Duration = Duration::from_millis(250);

pub async fn run(env: &Env<'_>, window: usize, progress: impl Fn(Progress)) -> Outcome {
    let live = Arc::new(AtomicI64::new(0));
    let mut out = Outcome::default();
    out.progress.files = env.plan.summary.files;
    out.progress.bytes = env.plan.summary.bytes;
    let snapshot = |p: &Progress| Progress { bytes_done: live.load(Ordering::Relaxed).max(0) as u64, ..p.clone() };

    let mut waiting = env.plan.items.iter();
    let mut running = FuturesUnordered::new();
    let mut failures_in_a_row = 0;
    let mut tick = tokio::time::interval(TICK);
    loop {
        while running.len() < window.max(1) && out.stopped.is_none() && !env.cancel.is_cancelled() {
            let Some(item) = waiting.next() else { break };
            let live = live.clone();
            running.push(async move { (item, process(env, item, live).await) });
        }
        tokio::select! {
            ended = running.next() => match ended {
                Some((item, r)) => settle(&mut out, &mut failures_in_a_row, item, r),
                None => break,
            },
            _ = tick.tick() => progress(snapshot(&out.progress)),
        }
    }
    out.canceled = env.cancel.is_cancelled() && (out.canceled || waiting.next().is_some());
    out.progress = snapshot(&out.progress);
    progress(out.progress.clone());
    out
}

fn settle(out: &mut Outcome, failures_in_a_row: &mut usize, item: &Item, r: Result<Ended, AppError>) {
    // Markers are not files, so only their failures are counted.
    let one = usize::from(!item.marker);
    match r {
        Ok(Ended::Done) => {
            out.progress.done += one;
            *failures_in_a_row = 0;
        }
        Ok(Ended::Skipped) => out.progress.skipped += one,
        Err(AppError::Canceled(_)) => out.canceled = true,
        Err(e) => {
            out.progress.failed += 1;
            // These say something about one object only.
            if !matches!(e, AppError::Archived(_) | AppError::ObjectNotFound(_) | AppError::NotFound(_) | AppError::Conflict(_) | AppError::DecryptionFailed(_)) {
                *failures_in_a_row += 1;
            }
            let shared = matches!(e, AppError::FolderEncryptionChanged(_)) || *failures_in_a_row >= MAX_FAILURES_IN_A_ROW;
            let error = e.to_wire_string();
            if shared && out.stopped.is_none() {
                out.stopped = Some(error.clone());
            }
            out.first_error.get_or_insert(FileError { key: item.key.clone(), error });
        }
    }
}
