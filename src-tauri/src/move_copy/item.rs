//! Moves or copies one object. The source is deleted last, and only if the copy is confirmed
//! and the source is still the object that was copied.

use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use super::pipe::{Pipe, Written};
use super::plan::{parent, same_object, Item, Plan, Side};
use super::Op;
use crate::bulk_download::OnExisting;
use crate::crypto;
use crate::db::Db;
use crate::error::{AppError, AppResult};
use crate::store::{etag_eq, lost_tags, ObjectMeta, PutOptions};
use crate::transfer::{ProgressSink, TransferCtx, TransferEvent};

const ATTEMPTS: u32 = 3;

pub struct Env<'a> {
    pub db: &'a Db,
    pub plan: &'a Plan,
    pub src: Side,
    pub dst: Side,
    /// Opens the source bucket's encrypted files; None when it is not on this device.
    pub identity: Option<age::x25519::Identity>,
    pub on_existing: OnExisting,
    pub part_size: u64,
    /// Directory for parts on their way through this computer.
    pub spool: PathBuf,
    pub cancel: CancellationToken,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Ended {
    Done,
    /// Something is at the destination and stays; so does the source.
    Skipped,
}

/// Bytes of one file in the shared total; taken back unless the file ends well.
struct Meter {
    total: Arc<AtomicI64>,
    seen: AtomicI64,
}

impl Meter {
    fn set(&self, now: i64) {
        self.total.fetch_add(now - self.seen.swap(now, Ordering::Relaxed), Ordering::Relaxed);
    }
}

/// `live` is the byte counter shared by all files of the job.
pub async fn process(env: &Env<'_>, item: &Item, live: Arc<AtomicI64>) -> AppResult<Ended> {
    let meter = Arc::new(Meter { total: live, seen: AtomicI64::new(0) });
    let r = env.transfer(item, &meter).await;
    meter.set(if matches!(r, Ok(Ended::Done)) { item.size as i64 } else { 0 });
    r
}

async fn retry<T, F: std::future::Future<Output = AppResult<T>>>(also: fn(&AppError) -> bool, mut f: impl FnMut() -> F) -> AppResult<T> {
    let mut attempt = 0;
    loop {
        match f().await {
            Err(e) if (e.is_retriable() || also(&e)) && attempt + 1 < ATTEMPTS => {
                tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                attempt += 1;
            }
            r => return r,
        }
    }
}

impl Env<'_> {
    async fn transfer(&self, item: &Item, meter: &Arc<Meter>) -> AppResult<Ended> {
        if self.cancel.is_cancelled() {
            return Err(AppError::Canceled("move or copy canceled".into()));
        }
        self.check_encryption().await?;
        let (src, dst) = (&self.src, &self.dst);
        let (from, props) = src.store.head_for_copy(&src.at.bucket, &item.key).await?;
        let there = match dst.store.head_object(&dst.at.bucket, &item.dst_key).await {
            Ok(m) => Some(m),
            Err(e) if e.is_not_found() => None,
            Err(e) => return Err(e),
        };
        let marker = item.marker && from.size == 0;
        if let Some(t) = &there {
            if src.at.bucket == dst.at.bucket && item.key == item.dst_key && same_object(&from, t) {
                return Err(AppError::Conflict("source and destination are the same object".into()));
            }
            if !marker && self.on_existing == OnExisting::Skip {
                return Ok(Ended::Skipped);
            }
        }

        let wrote = if marker {
            // Merging into a folder that is already there is no overwrite.
            if there.is_none() {
                dst.store.create_folder_if_absent(&dst.at.bucket, &item.dst_key).await?;
            }
            None
        } else {
            match self.copy(item, &from, props, meter).await {
                Err(AppError::Conflict(_)) if self.on_existing == OnExisting::Skip && self.exists(&item.dst_key).await => return Ok(Ended::Skipped),
                r => Some(r?),
            }
        };
        let copy = self.confirm(item, wrote).await?;
        self.cached(self.db.cache_upsert_object(&dst.at.account_id, &dst.at.bucket, &copy).await, dst, &item.dst_key).await;

        if self.plan.op == Op::Move {
            self.check_encryption().await?;
            let now = src.store.head_object(&src.at.bucket, &item.key).await?;
            if !same_object(&from, &now) {
                return Err(AppError::Conflict(format!("{}: changed while it was moved, so it was kept", item.key)));
            }
            src.store.delete_object(&src.at.bucket, &item.key).await?;
            self.cached(self.db.cache_remove_object(&src.at.account_id, &src.at.bucket, &item.key).await, src, &item.key).await;
        }
        Ok(Ended::Done)
    }

    /// Files written for an old key could not be read, and the user accepted a summary that
    /// named the old setting.
    async fn check_encryption(&self) -> AppResult<()> {
        for (side, want) in [(&self.src, &self.plan.src_recipient), (&self.dst, &self.plan.dst_recipient)] {
            let now = self.db.get_encryption_config(&side.at.account_id, &side.at.bucket).await?.map(|c| c.recipient);
            if now != *want {
                return Err(AppError::FolderEncryptionChanged(side.at.bucket.clone()));
            }
        }
        Ok(())
    }

    async fn exists(&self, key: &str) -> bool {
        self.dst.store.head_object(&self.dst.at.bucket, key).await.is_ok()
    }

    /// The object at the destination, if it is what was written.
    async fn confirm(&self, item: &Item, wrote: Option<Written>) -> AppResult<ObjectMeta> {
        let dst = &self.dst;
        // Some providers list a new object a moment late.
        let copy = retry(AppError::is_not_found, || dst.store.head_object(&dst.at.bucket, &item.dst_key)).await?;
        if let Some(w) = wrote {
            let etag_ok = match (&w.etag, &copy.etag) {
                (Some(a), Some(b)) => etag_eq(a, b),
                _ => true,
            };
            if copy.size != w.size as i64 || !etag_ok {
                return Err(AppError::Conflict(format!("{}: the copy could not be confirmed", item.dst_key)));
            }
        }
        Ok(copy)
    }

    async fn copy(&self, item: &Item, from: &ObjectMeta, mut props: PutOptions, meter: &Arc<Meter>) -> AppResult<Written> {
        let (src, dst) = (&self.src, &self.dst);
        let (mut decrypt, mut encrypt) = (None, None);
        // Inside one bucket the key stays the same, so the stored bytes do too.
        if src.at != dst.at && (src.recipient.is_some() || dst.recipient.is_some()) {
            if self.is_encrypted(from).await? {
                let id = self.identity.clone().ok_or_else(|| {
                    AppError::EncryptionIdentityMissing(format!("identity for bucket '{}' not present on this device", src.at.bucket))
                })?;
                decrypt = Some(id);
            }
            encrypt = dst.recipient.as_deref().map(crypto::parse_recipient).transpose()?;
            // Our markers describe the old body.
            props.user_metadata.retain(|k, _| !k.starts_with("cosmog-"));
            if let Some(r) = &dst.recipient {
                crate::transfer::encrypt::mark(&mut props.user_metadata, r);
            }
        }

        if src.at.account_id == dst.at.account_id && decrypt.is_none() && encrypt.is_none() {
            let m = meter.clone();
            let ctx = TransferCtx::new("copy").with_cancel(self.cancel.clone()).with_progress(ProgressSink::from_fn(move |e| {
                if let TransferEvent::Progress { bytes_done, .. } = e {
                    m.set(bytes_done as i64);
                }
            }));
            let r = retry(|_| false, || src.store.copy_object_from(&src.at.bucket, from, &props, &dst.at.bucket, &item.dst_key, &ctx)).await;
            match r {
                Ok(()) => return Ok(Written { size: from.size.max(0) as u64, etag: None }),
                // The provider cannot copy between these buckets by itself.
                Err(AppError::RegionRedirect(_) | AppError::Unsupported(_)) => meter.set(0),
                Err(e) => return Err(e),
            }
        }

        props.if_none_match = (self.on_existing == OnExisting::Skip).then(|| "*".to_string());
        let on_read = |n: u64| meter.set(meter.seen.load(Ordering::Relaxed) + n as i64);
        let wrote = Pipe {
            src: src.store.as_ref(),
            src_bucket: &src.at.bucket,
            meta: from,
            dst: dst.store.as_ref(),
            dst_bucket: &dst.at.bucket,
            dst_key: &item.dst_key,
            opts: props,
            decrypt,
            encrypt,
            part_size: self.part_size,
            spool: self.spool.join(uuid::Uuid::new_v4().to_string()),
            cancel: &self.cancel,
            on_read: &on_read,
        }
        .run()
        .await?;
        self.copy_tags(item).await;
        Ok(wrote)
    }

    /// Trusts the bytes over the marker, which anyone who can write to the bucket can set.
    async fn is_encrypted(&self, from: &ObjectMeta) -> AppResult<bool> {
        let marked = from.user_metadata.get("cosmog-encrypted").is_some_and(|v| v == "1");
        // An age file in a bucket without encryption is the user's own file.
        if !marked && self.src.recipient.is_none() {
            return Ok(false);
        }
        let magic = crypto::AGE_MAGIC.len() as u64;
        let age = from.size as u64 >= magic
            && crypto::is_age_ciphertext(
                &retry(|_| false, || self.src.store.read_object_part(&self.src.at.bucket, &from.key, 0, magic, from.etag.as_deref())).await?,
            );
        if marked && !age {
            return Err(AppError::DecryptionFailed("payload is not in the expected age format".into()));
        }
        Ok(age)
    }

    /// Best-effort: many providers have no tags.
    async fn copy_tags(&self, item: &Item) {
        let tags = match self.src.store.get_object_tagging(&self.src.at.bucket, &item.key).await {
            Ok(t) => t,
            Err(e) => {
                if lost_tags::may_have_tags(&e) {
                    lost_tags::report(&self.dst.at.bucket, &item.dst_key);
                }
                return;
            }
        };
        if tags.is_empty() {
            return;
        }
        if let Err(e) = self.dst.store.put_object_tagging(&self.dst.at.bucket, &item.dst_key, &tags).await {
            tracing::warn!("tags not copied to {}: {e}", item.dst_key);
            lost_tags::report(&self.dst.at.bucket, &item.dst_key);
        }
    }

    /// The remote change stands whatever the cache says; a failed write makes the folder re-sync.
    async fn cached(&self, r: AppResult<()>, side: &Side, key: &str) {
        if let Err(e) = r {
            tracing::warn!("cache write failed for {key}: {e}");
            let prefix = parent(key.trim_end_matches('/'));
            let _ = self.db.prefix_sync_expire(&side.at.account_id, &side.at.bucket, prefix).await;
        }
    }
}
