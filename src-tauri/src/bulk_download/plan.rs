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
    /// Files and folders ticked together: files directly in the destination, folders by name.
    Selection { keys: Vec<String>, prefixes: Vec<String> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanFile {
    pub key: String,
    /// `/`-separated path under the destination, already checked.
    pub rel: String,
    pub size: u64,
    pub etag: Option<String>,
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
    if let Source::Selection { keys, prefixes } = &source {
        // Without the slash a prefix would also match its siblings (`photos` and `photos-old/`).
        if prefixes.iter().any(|p| !p.ends_with('/')) || (keys.is_empty() && prefixes.is_empty()) {
            return Err(AppError::InvalidInput("selection is empty or has a prefix without /".into()));
        }
    }
    let mut summary = PlanSummary::default();
    // Objects of each pick, with the remote folder their local paths start after.
    let picks: Vec<(&str, Vec<ObjectMeta>)> = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(AppError::Canceled("download plan".into())),
        r = async {
            match &source {
                Source::Folder { prefix } => {
                    Ok::<_, AppError>(vec![(folder_base(prefix), list_all(&store, bucket, prefix, 0, &found).await?)])
                }
                Source::Files { keys } => {
                    let base = keys.first().map(|k| parent(k)).unwrap_or_default();
                    Ok(vec![(base, head_all(&store, bucket, keys, &mut summary).await?)])
                }
                Source::Selection { keys, prefixes } => {
                    let base = keys.first().map(|k| parent(k)).unwrap_or_default();
                    let mut picks = vec![(base, head_all(&store, bucket, keys, &mut summary).await?)];
                    let mut total = picks[0].1.len();
                    for prefix in prefixes {
                        let objects = list_all(&store, bucket, prefix, total, &found).await?;
                        if objects.is_empty() {
                            summary.skip(prefix.clone(), SkipReason::Missing);
                        }
                        total += objects.len();
                        picks.push((folder_base(prefix), objects));
                    }
                    Ok(picks)
                }
            }
        } => r?,
    };

    let (mut files, mut dirs) = (Vec::new(), Vec::new());
    for (base, o) in picks.into_iter().flat_map(|(base, objects)| objects.into_iter().map(move |o| (base, o))) {
        let rel = o.key.strip_prefix(base).unwrap_or(&o.key);
        // The open folder's own marker, listed as a file by some views: nothing to save.
        if rel.is_empty() {
            continue;
        }
        if let Some(dir) = rel.strip_suffix('/') {
            // An unsafe marker has no content to miss, but its files are reported one by one.
            if names::check(dir, rules).is_none() {
                dirs.push(dir.to_string());
            }
            continue;
        }
        match names::check(rel, rules) {
            Some(reason) => summary.skip(o.key.clone(), reason),
            None => files.push((PlanFile { rel: rel.to_string(), size: o.size.max(0) as u64, key: o.key.clone(), etag: o.etag.clone() }, is_archived(&o))),
        }
    }
    // A folder with only a marker has no file to claim its name, so a stand-in does.
    let markers: Vec<String> = dirs.iter().map(|d| format!("{d}/.")).collect();
    let rels: Vec<&str> = files.iter().map(|(f, _)| f.rel.as_str()).chain(markers.iter().map(String::as_str)).collect();
    let clashes = names::clashes(&rels, rules);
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

/// What to cut off the keys under `prefix` so that they keep the folder's own name.
fn folder_base(prefix: &str) -> &str {
    parent(prefix.trim_end_matches('/'))
}

fn is_archived(o: &ObjectMeta) -> bool {
    matches!(o.storage_class.as_deref(), Some("GLACIER" | "DEEP_ARCHIVE"))
}

/// `before`: objects already found for this plan; they count towards the cap.
async fn list_all(
    store: &Arc<dyn ObjectStore>,
    bucket: &str,
    prefix: &str,
    before: usize,
    found: &impl Fn(usize),
) -> AppResult<Vec<ObjectMeta>> {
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
        found(before + out.len());
        if before + out.len() > MAX_ENTRIES {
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
