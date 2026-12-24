//! Lists the source, maps every object to its new key and finds what is already there.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use futures::{StreamExt, TryStreamExt};
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use super::{BucketRef, Op, Source};
use crate::error::{AppError, AppResult};
use crate::store::{etag_eq, ListOptions, ObjectMeta, ObjectStore};

/// Same cap as folder upload: the plan is held in memory.
pub const MAX_ENTRIES: usize = 500_000;
/// Keys named in the summary; the counts still cover every one.
const MAX_SHOWN: usize = 100;
const HEAD_PARALLEL: usize = 16;
const MAX_KEY: usize = 1024;

/// One end of the operation.
#[derive(Clone)]
pub struct Side {
    pub at: BucketRef,
    pub store: Arc<dyn ObjectStore>,
    /// Public key of the bucket's client-side encryption, when it is on.
    pub recipient: Option<String>,
}

pub struct Request {
    pub op: Op,
    pub src: Side,
    pub source: Source,
    pub dst: Side,
    /// Destination folder: empty, or ends with `/`.
    pub dst_prefix: String,
    /// Source keys with an unsaved draft; a move would orphan it.
    pub drafts: HashSet<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub key: String,
    pub dst_key: String,
    pub size: u64,
    /// Zero-byte `folder/` object.
    pub marker: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// Selected file is gone from the bucket.
    Missing,
    /// Its new key belongs to another file of this operation.
    NameClash,
    KeyTooLong,
    UnsavedDraft,
}

/// What client-side encryption does to files that change buckets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Encryption {
    #[default]
    None,
    Encrypt,
    Decrypt,
    Reencrypt,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PlanSummary {
    pub files: usize,
    /// Folder marker objects, processed but not counted as files.
    pub folders: usize,
    pub bytes: u64,
    /// Files in an archive storage class: they fail unless restored first.
    pub archived: usize,
    /// Files whose new key already exists.
    pub clashes: usize,
    pub clash_keys: Vec<String>,
    pub skipped: usize,
    pub skipped_by: BTreeMap<String, usize>,
    pub skipped_keys: Vec<SkippedKey>,
    /// Content goes through this computer instead of being copied by the provider.
    pub via_computer: bool,
    pub encryption: Encryption,
    /// The key that opens the source's encrypted files is not on this device.
    pub src_key_missing: bool,
    /// Files will be encrypted for a key this device cannot open.
    pub dst_key_missing: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkippedKey {
    pub key: String,
    pub reason: SkipReason,
}

#[derive(Debug)]
pub struct Plan {
    pub op: Op,
    pub src: BucketRef,
    pub dst: BucketRef,
    pub src_recipient: Option<String>,
    pub dst_recipient: Option<String>,
    /// Files first, then folder markers, so a canceled move still shows its source folder.
    pub items: Vec<Item>,
    pub summary: PlanSummary,
}

impl PlanSummary {
    fn skip(&mut self, key: String, reason: SkipReason) {
        self.skipped += 1;
        let name = serde_json::to_value(reason).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
        *self.skipped_by.entry(name).or_default() += 1;
        if self.skipped_keys.len() < MAX_SHOWN {
            self.skipped_keys.push(SkippedKey { key, reason });
        }
    }
}

/// The folder part of a key, with its trailing `/`.
pub fn parent(key: &str) -> &str {
    key.rfind('/').map_or("", |i| &key[..=i])
}

/// Where a file, a folder or a lone `folder/` marker sits; its name is the rest.
fn own_parent(key: &str) -> &str {
    parent(key.strip_suffix('/').unwrap_or(key))
}

/// Same bytes written at the same moment: one object seen twice, not a copy of it.
pub fn same_object(a: &ObjectMeta, b: &ObjectMeta) -> bool {
    let etag = matches!((&a.etag, &b.etag), (Some(x), Some(y)) if etag_eq(x, y));
    etag && a.size == b.size && a.last_modified == b.last_modified
}

/// Drops what is listed twice: folders inside selected folders, and files inside them.
fn tidy(source: Source) -> AppResult<Source> {
    let Source { mut keys, mut prefixes } = source;
    if keys.is_empty() && prefixes.is_empty() {
        return Err(AppError::InvalidInput("nothing selected".into()));
    }
    if prefixes.iter().any(|p| !p.ends_with('/')) || keys.iter().any(String::is_empty) {
        return Err(AppError::InvalidInput("prefixes must end with / and keys must not be empty".into()));
    }
    prefixes.sort();
    let mut kept: Vec<String> = Vec::new();
    for p in prefixes {
        // Sorted, so a containing folder is always the last one kept.
        if !kept.last().is_some_and(|k| p.starts_with(k.as_str())) {
            kept.push(p);
        }
    }
    keys.sort();
    keys.dedup();
    keys.retain(|k| !kept.iter().any(|p| k.starts_with(p.as_str())));
    Ok(Source { keys, prefixes: kept })
}

fn refuse_same_place(source: &Source, dst_prefix: &str) -> AppResult<()> {
    for p in &source.prefixes {
        if dst_prefix.starts_with(p.as_str()) {
            return Err(AppError::InvalidInput(format!("cannot put a folder into itself: {p}")));
        }
        if own_parent(p) == dst_prefix {
            return Err(AppError::InvalidInput(format!("source equals destination: {p}")));
        }
    }
    match source.keys.iter().find(|k| own_parent(k) == dst_prefix) {
        Some(k) => Err(AppError::InvalidInput(format!("source equals destination: {k}"))),
        None => Ok(()),
    }
}

/// `found` gets the number of objects listed so far.
pub async fn build(req: Request, found: impl Fn(usize), cancel: &CancellationToken) -> AppResult<Plan> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(AppError::Canceled("move or copy plan".into())),
        r = build_inner(req, found) => r,
    }
}

async fn build_inner(req: Request, found: impl Fn(usize)) -> AppResult<Plan> {
    let Request { op, src, source, dst, dst_prefix, drafts } = req;
    if !dst_prefix.is_empty() && !dst_prefix.ends_with('/') {
        return Err(AppError::InvalidInput("destination folder must end with /".into()));
    }
    let source = tidy(source)?;
    let mut same_place = src.at == dst.at;
    if same_place {
        refuse_same_place(&source, &dst_prefix)?;
    }

    let mut summary = PlanSummary::default();
    let mut objects: Vec<(ObjectMeta, String)> = Vec::new();
    for o in head_all(&src, &source.keys).await? {
        match o {
            Ok(m) => {
                let to = format!("{dst_prefix}{}", &m.key[own_parent(&m.key).len()..]);
                objects.push((m, to));
            }
            Err(key) => summary.skip(key, SkipReason::Missing),
        }
    }
    for p in &source.prefixes {
        let base = own_parent(p).len();
        let before = objects.len();
        list_all(&src, p, |page| {
            objects.extend(page.into_iter().map(|m| {
                let to = format!("{dst_prefix}{}", &m.key[base..]);
                (m, to)
            }));
            found(objects.len());
            if objects.len() > MAX_ENTRIES { Err(AppError::FolderTooManyFiles(p.clone())) } else { Ok(()) }
        })
        .await?;
        tracing::debug!(count = objects.len() - before, "listed a source folder");
    }

    if !same_place && src.at.bucket == dst.at.bucket {
        // Two accounts can be two logins to one bucket: a move onto itself would delete the file.
        same_place = is_same_bucket(&src, &dst, &objects).await;
        if same_place {
            refuse_same_place(&source, &dst_prefix)?;
        }
    }

    let mut items = map_items(op, objects, same_place, &drafts, &mut summary);
    find_clashes(&dst, &source, &dst_prefix, &items, &mut summary).await?;
    items.sort_by_key(|i| i.marker);

    summary.encryption = match (&src.recipient, &dst.recipient) {
        _ if src.at == dst.at => Encryption::None,
        (None, None) => Encryption::None,
        (None, Some(_)) => Encryption::Encrypt,
        (Some(_), None) => Encryption::Decrypt,
        (Some(_), Some(_)) => Encryption::Reencrypt,
    };
    summary.via_computer = src.at.account_id != dst.at.account_id || summary.encryption != Encryption::None;
    Ok(Plan { op, src: src.at, dst: dst.at, src_recipient: src.recipient, dst_recipient: dst.recipient, items, summary })
}

fn map_items(op: Op, objects: Vec<(ObjectMeta, String)>, same_place: bool, drafts: &HashSet<String>, summary: &mut PlanSummary) -> Vec<Item> {
    let sources: HashSet<String> = if same_place { objects.iter().map(|(m, _)| m.key.clone()).collect() } else { HashSet::new() };
    let mut targets: HashMap<String, usize> = HashMap::new();
    for (_, to) in &objects {
        *targets.entry(to.clone()).or_default() += 1;
    }
    let mut items = Vec::with_capacity(objects.len());
    for (m, dst_key) in objects {
        let size = m.size.max(0) as u64;
        // `a//` is not a folder the app can recreate as a marker; it goes as a normal object.
        let marker = size == 0 && m.key.ends_with('/') && !m.key.ends_with("//");
        let reason = if dst_key.len() > MAX_KEY {
            Some(SkipReason::KeyTooLong)
        // Writing over a source that has not been handled yet would lose it.
        } else if targets[&dst_key] > 1 || sources.contains(&dst_key) {
            Some(SkipReason::NameClash)
        } else if op == Op::Move && drafts.contains(&m.key) {
            Some(SkipReason::UnsavedDraft)
        } else {
            None
        };
        if let Some(r) = reason {
            summary.skip(m.key, r);
            continue;
        }
        if marker {
            summary.folders += 1;
        } else {
            summary.files += 1;
            summary.bytes += size;
            summary.archived += usize::from(matches!(m.storage_class.as_deref(), Some("GLACIER" | "DEEP_ARCHIVE")));
        }
        items.push(Item { key: m.key, dst_key, size, marker });
    }
    items
}

async fn is_same_bucket(src: &Side, dst: &Side, objects: &[(ObjectMeta, String)]) -> bool {
    let Some((m, _)) = objects.first() else { return false };
    let (a, b) = tokio::join!(src.store.head_object(&src.at.bucket, &m.key), dst.store.head_object(&dst.at.bucket, &m.key));
    matches!((a, b), (Ok(a), Ok(b)) if same_object(&a, &b))
}

async fn find_clashes(dst: &Side, source: &Source, dst_prefix: &str, items: &[Item], summary: &mut PlanSummary) -> AppResult<()> {
    let roots: Vec<String> = source.prefixes.iter().map(|p| format!("{dst_prefix}{}", &p[own_parent(p).len()..])).collect();
    let files = items.iter().filter(|i| !i.marker);
    let (in_folders, loose): (Vec<&Item>, Vec<&Item>) = files.partition(|i| roots.iter().any(|r| i.dst_key.starts_with(r.as_str())));

    let mut taken: Vec<String> = head_all(dst, &loose.iter().map(|i| i.dst_key.clone()).collect::<Vec<_>>())
        .await?
        .into_iter()
        .filter_map(|r| r.ok().map(|m| m.key))
        .collect();
    let wanted: HashSet<&str> = in_folders.iter().map(|i| i.dst_key.as_str()).collect();
    for root in &roots {
        if wanted.iter().any(|k| k.starts_with(root.as_str())) {
            list_all(dst, root, |page| {
                taken.extend(page.into_iter().map(|m| m.key).filter(|k| wanted.contains(k.as_str())));
                Ok(())
            })
            .await?;
        }
    }
    taken.sort();
    taken.dedup();
    summary.clashes = taken.len();
    taken.truncate(MAX_SHOWN);
    summary.clash_keys = taken;
    Ok(())
}

async fn list_all(side: &Side, prefix: &str, mut page_fn: impl FnMut(Vec<ObjectMeta>) -> AppResult<()>) -> AppResult<()> {
    let mut continuation = None;
    loop {
        let opts = ListOptions {
            prefix: Some(prefix.to_string()),
            continuation: continuation.take(),
            max_keys: Some(1000),
            ..Default::default()
        };
        let page = side.store.list_objects(&side.at.bucket, opts).await?;
        page_fn(page.objects)?;
        if !page.is_truncated {
            return Ok(());
        }
        // Without a token the rest is unknown; a partial move must not look complete.
        continuation = page.continuation;
        if continuation.is_none() {
            return Err(AppError::S3("listing truncated without a continuation token".into()));
        }
    }
}

/// `Err(key)` for keys that do not exist.
async fn head_all(side: &Side, keys: &[String]) -> AppResult<Vec<Result<ObjectMeta, String>>> {
    futures::stream::iter(keys.to_vec())
        .map(|key| async move {
            match side.store.head_object(&side.at.bucket, &key).await {
                Ok(m) => Ok(Ok(ObjectMeta { key, ..m })),
                Err(e) if e.is_not_found() => Ok(Err(key)),
                Err(e) => Err(e),
            }
        })
        .buffered(HEAD_PARALLEL)
        .try_collect()
        .await
}
