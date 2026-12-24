//! Lists the objects of a download and decides which of them can be saved.

use std::collections::BTreeMap;
use std::sync::Arc;

use futures::{StreamExt, TryStreamExt};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::names::{self, LocalRules, SkipReason};
use crate::error::{AppError, AppResult};
use crate::store::{ListOptions, ObjectMeta, ObjectStore};

/// Same cap as folder upload: the plan is held in memory.
pub const MAX_ENTRIES: usize = 500_000;
/// Skipped keys named in the summary; `skipped` still counts every one.
const MAX_SKIPPED_SHOWN: usize = 100;
const HEAD_PARALLEL: usize = 16;

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Source {
    /// Everything under `prefix` (ends with `/`), saved in a local folder of the same name.
    Folder { prefix: String },
    /// Files of one remote folder, saved directly in the destination.
    Files { keys: Vec<String> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanFile {
    pub key: String,
    /// `/`-separated path under the destination, already checked.
    pub rel: String,
    pub size: u64,
}

#[derive(Debug)]
pub struct Plan {
    pub account_id: String,
    pub bucket: String,
    pub files: Vec<PlanFile>,
    /// Folder marker objects: created locally even when nothing is inside.
    pub dirs: Vec<String>,
    pub summary: PlanSummary,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PlanSummary {
    pub files: usize,
    pub bytes: u64,
    /// Files in an archive storage class: they only download if restored first.
    pub archived: usize,
    pub skipped: usize,
    pub skipped_by: BTreeMap<String, usize>,
    pub skipped_keys: Vec<SkippedKey>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkippedKey {
    pub key: String,
    pub reason: SkipReason,
}

impl PlanSummary {
    fn skip(&mut self, key: String, reason: SkipReason) {
        self.skipped += 1;
        let name = serde_json::to_value(reason).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
        *self.skipped_by.entry(name).or_default() += 1;
        if self.skipped_keys.len() < MAX_SKIPPED_SHOWN {
            self.skipped_keys.push(SkippedKey { key, reason });
        }
    }
}

/// `found` gets the number of objects listed so far.
pub async fn build(
    store: Arc<dyn ObjectStore>,
    account_id: &str,
    bucket: &str,
    source: Source,
    rules: LocalRules,
    found: impl Fn(usize),
    cancel: &CancellationToken,
) -> AppResult<Plan> {
    let mut summary = PlanSummary::default();
    let (objects, base) = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(AppError::Canceled("download plan".into())),
        r = async {
            match &source {
                Source::Folder { prefix } => {
                    Ok::<_, AppError>((list_all(&store, bucket, prefix, &found).await?, parent(prefix.trim_end_matches('/'))))
                }
                Source::Files { keys } => {
                    let base = keys.first().map(|k| parent(k)).unwrap_or_default();
                    Ok((head_all(&store, bucket, keys, &mut summary).await?, base))
                }
            }
        } => r?,
    };

    let (mut files, mut dirs) = (Vec::new(), Vec::new());
    for o in objects {
        let rel = o.key.strip_prefix(base).unwrap_or(&o.key);
        if let Some(dir) = rel.strip_suffix('/') {
            // An unsafe marker has no content to miss, but its files are reported one by one.
            if names::check(dir, rules).is_none() {
                dirs.push(dir.to_string());
            }
            continue;
        }
        match names::check(rel, rules) {
            Some(reason) => summary.skip(o.key.clone(), reason),
            None => files.push((PlanFile { rel: rel.to_string(), size: o.size.max(0) as u64, key: o.key.clone() }, is_archived(&o))),
        }
    }
    let clashes = names::clashes(&files.iter().map(|(f, _)| f.rel.as_str()).collect::<Vec<_>>(), rules);
    let mut kept = Vec::with_capacity(files.len());
    for (i, (f, archived)) in files.into_iter().enumerate() {
        if clashes.contains(&i) {
            summary.skip(f.key, SkipReason::NameClash);
            continue;
        }
        summary.archived += usize::from(archived);
        summary.bytes += f.size;
        kept.push(f);
    }
    summary.files = kept.len();
    Ok(Plan { account_id: account_id.into(), bucket: bucket.into(), files: kept, dirs, summary })
}

/// The folder part of a key, with its trailing `/`.
fn parent(key: &str) -> &str {
    key.rfind('/').map_or("", |i| &key[..=i])
}

fn is_archived(o: &ObjectMeta) -> bool {
    matches!(o.storage_class.as_deref(), Some("GLACIER" | "DEEP_ARCHIVE"))
}

async fn list_all(store: &Arc<dyn ObjectStore>, bucket: &str, prefix: &str, found: &impl Fn(usize)) -> AppResult<Vec<ObjectMeta>> {
    let mut out: Vec<ObjectMeta> = Vec::new();
    let mut continuation = None;
    loop {
        let opts = ListOptions {
            prefix: Some(prefix.to_string()),
            continuation: continuation.take(),
            max_keys: Some(1000),
            ..Default::default()
        };
        let page = store.list_objects(bucket, opts).await?;
        out.extend(page.objects);
        found(out.len());
        if out.len() > MAX_ENTRIES {
            return Err(AppError::FolderTooManyFiles(prefix.into()));
        }
        if !page.is_truncated {
            return Ok(out);
        }
        // Without a token the rest is unknown; a partial download must not look complete.
        continuation = page.continuation;
        if continuation.is_none() {
            return Err(AppError::S3("listing truncated without a continuation token".into()));
        }
    }
}

async fn head_all(store: &Arc<dyn ObjectStore>, bucket: &str, keys: &[String], summary: &mut PlanSummary) -> AppResult<Vec<ObjectMeta>> {
    let heads: Vec<Result<ObjectMeta, String>> = futures::stream::iter(keys.to_vec())
        .map(|key| async move {
            match store.head_object(bucket, &key).await {
                Ok(m) => Ok(Ok(ObjectMeta { key, ..m })),
                Err(e) if e.is_not_found() => Ok(Err(key)),
                Err(e) => Err(e),
            }
        })
        .buffered(HEAD_PARALLEL)
        .try_collect()
        .await?;
    let mut out = Vec::with_capacity(heads.len());
    for h in heads {
        match h {
            Ok(m) => out.push(m),
            Err(key) => summary.skip(key, SkipReason::Missing),
        }
    }
    Ok(out)
}
