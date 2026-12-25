use std::sync::atomic::{AtomicU64, Ordering};

use aws_smithy_types::error::metadata::ProvideErrorMetadata;
use aws_sdk_s3::types::{CompletedMultipartUpload, CompletedPart, StorageClass};
use futures::stream::{self, StreamExt, TryStreamExt};

use super::util::canceled;
use super::{classify_aws, S3Store};
use crate::error::{AppError, AppResult};
use crate::store::{lost_tags, ObjectMeta, PutOptions};
use crate::transfer::{TransferCtx, TransferEvent};

// CopyObject's hard limit.
const SINGLE_COPY_MAX: i64 = 5 * 1024 * 1024 * 1024;
const MIN_PART: i64 = 512 * 1024 * 1024;
const MAX_PARTS: i64 = 10_000;
const PART_CONCURRENCY: usize = 4;

fn copy_source(bucket: &str, key: &str, version_id: Option<&str>) -> String {
    let encoded_key: String = key
        .split('/')
        .map(|seg| urlencoding::encode(seg).into_owned())
        .collect::<Vec<_>>()
        .join("/");
    match version_id {
        // Version ids are opaque (B2/others may use '+', '='); encode like the key.
        Some(v) => format!("{bucket}/{encoded_key}?versionId={}", urlencoding::encode(v)),
        None => format!("{bucket}/{encoded_key}"),
    }
}

/// A source object whose HEAD is already known.
pub(super) struct CopyFrom<'a> {
    pub bucket: &'a str,
    pub version_id: Option<&'a str>,
    pub meta: &'a ObjectMeta,
    pub props: &'a PutOptions,
}

impl CopyFrom<'_> {
    /// None for STANDARD, which `ObjectMeta` fills in when the provider sent no class.
    fn storage_class(&self) -> Option<StorageClass> {
        self.meta.storage_class.as_deref().filter(|c| *c != "STANDARD").map(StorageClass::from)
    }
}

fn part_ranges(size: i64, min_part: i64) -> Vec<(i32, i64, i64)> {
    let part_size = min_part.max((size + MAX_PARTS - 1) / MAX_PARTS);
    let mut out = Vec::new();
    let mut start = 0;
    let mut n = 1;
    while start < size {
        let end = (start + part_size).min(size) - 1;
        out.push((n, start, end));
        start = end + 1;
        n += 1;
    }
    out
}

impl S3Store {
    /// Current tags in `x-amz-tagging` form, `None` when there are none; and whether the read
    /// failed, so that tags may be lost.
    pub(super) async fn tagging_header(&self, bucket: &str, key: &str, version_id: Option<&str>) -> (Option<String>, bool) {
        let read = self
            .client
            .get_object_tagging()
            .bucket(bucket)
            .key(key)
            .set_version_id(version_id.map(str::to_string))
            .send()
            .await;
        let tags = match read {
            Ok(t) => t,
            Err(e) => {
                let none = e.as_service_error().and_then(|se| se.code()) == Some("NoSuchTagSet");
                return (None, !none && lost_tags::may_have_tags(&classify_aws("get_object_tagging", e)));
            }
        };
        let enc: Vec<_> = tags
            .tag_set()
            .iter()
            .map(|t| format!("{}={}", urlencoding::encode(t.key()), urlencoding::encode(t.value())))
            .collect();
        ((!enc.is_empty()).then(|| enc.join("&")), false)
    }

    /// HEAD of one version, split into the object's facts and the options that recreate it.
    pub(super) async fn head_version(&self, ctx: &str, bucket: &str, key: &str, version_id: Option<&str>) -> AppResult<(ObjectMeta, PutOptions)> {
        let head = self
            .client
            .head_object()
            .bucket(bucket)
            .key(key)
            .set_version_id(version_id.map(str::to_string))
            .send()
            .await
            .map_err(|e| classify_aws(ctx, e))?;
        // SDK already strips the `x-amz-meta-` prefix from metadata keys.
        let user_metadata = head.metadata().cloned().unwrap_or_default();
        let props = PutOptions {
            content_type: head.content_type().map(str::to_string),
            cache_control: head.cache_control().map(str::to_string),
            content_disposition: head.content_disposition().map(str::to_string),
            content_encoding: head.content_encoding().map(str::to_string),
            content_language: head.content_language().map(str::to_string),
            user_metadata: user_metadata.clone(),
            ..Default::default()
        };
        let meta = ObjectMeta {
            key: key.to_string(),
            size: head.content_length().unwrap_or_default(),
            etag: head.e_tag().map(str::to_string),
            last_modified: head.last_modified().map(|d| d.secs()),
            // S3 omits the header for STANDARD objects.
            storage_class: Some(head.storage_class().map_or("STANDARD", |s| s.as_str()).to_string()),
            content_type: props.content_type.clone(),
            version_id: head.version_id().map(str::to_string),
            user_metadata,
        };
        Ok((meta, props))
    }

    pub(super) async fn server_copy(
        &self,
        ctx: &str,
        src_bucket: &str,
        src_key: &str,
        version_id: Option<&str>,
        dst_bucket: &str,
        dst_key: &str,
    ) -> AppResult<()> {
        let (meta, props) = self.head_version(ctx, src_bucket, src_key, version_id).await?;
        let from = CopyFrom { bucket: src_bucket, version_id, meta: &meta, props: &props };
        self.copy_known(ctx, from, dst_bucket, dst_key, &TransferCtx::new(ctx)).await
    }

    pub(super) async fn copy_known(
        &self,
        ctx: &str,
        from: CopyFrom<'_>,
        dst_bucket: &str,
        dst_key: &str,
        tctx: &TransferCtx,
    ) -> AppResult<()> {
        let size = from.meta.size;
        if size > SINGLE_COPY_MAX {
            return self.multipart_copy(ctx, from, dst_bucket, dst_key, part_ranges(size, MIN_PART), tctx).await;
        }
        // CopyObject falls back to the bucket's default class. Another bucket may not offer
        // the source's class, so only a rename or restore in place carries it over.
        let class = from.storage_class().filter(|_| from.bucket == dst_bucket);
        self.client
            .copy_object()
            .copy_source(copy_source(from.bucket, &from.meta.key, from.version_id))
            .bucket(dst_bucket)
            .key(dst_key)
            .set_storage_class(class)
            .send()
            .await
            .map_err(|e| classify_aws(ctx, e))?;
        Ok(())
    }

    async fn multipart_copy(
        &self,
        ctx: &str,
        from: CopyFrom<'_>,
        dst_bucket: &str,
        dst_key: &str,
        ranges: Vec<(i32, i64, i64)>,
        tctx: &TransferCtx,
    ) -> AppResult<()> {
        // Multipart copy does not carry metadata or tags over; replay them (tags best-effort).
        let (tagging, unread) = self.tagging_header(from.bucket, &from.meta.key, from.version_id).await;
        let live = crate::store::live_uploads::register(dst_bucket, dst_key);
        let upload_id = self.create_upload(dst_bucket, dst_key, from.props, from.storage_class(), tagging).await?;
        live.set_id(&upload_id);
        let result = self.copy_parts(ctx, &from, ranges, dst_bucket, dst_key, &upload_id, tctx).await;
        if result.is_ok() && unread {
            lost_tags::report(dst_bucket, dst_key);
        }
        if result.is_err() {
            // Don't leave billable orphan parts behind.
            let _ = self
                .client
                .abort_multipart_upload()
                .bucket(dst_bucket)
                .key(dst_key)
                .upload_id(&upload_id)
                .send()
                .await;
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    async fn copy_parts(
        &self,
        ctx: &str,
        from: &CopyFrom<'_>,
        ranges: Vec<(i32, i64, i64)>,
        dst_bucket: &str,
        dst_key: &str,
        upload_id: &str,
        tctx: &TransferCtx,
    ) -> AppResult<()> {
        let source = &copy_source(from.bucket, &from.meta.key, from.version_id);
        let copied = &AtomicU64::new(0);
        let work = stream::iter(ranges)
            .map(|(n, start, end)| async move {
                // if-match pins every part to the same source bytes.
                let resp = self
                    .client
                    .upload_part_copy()
                    .bucket(dst_bucket)
                    .key(dst_key)
                    .upload_id(upload_id)
                    .part_number(n)
                    .copy_source(source)
                    .copy_source_range(format!("bytes={start}-{end}"))
                    .set_copy_source_if_match(from.meta.etag.clone())
                    .send()
                    .await
                    .map_err(|e| classify_aws(ctx, e))?;
                let etag = resp
                    .copy_part_result()
                    .and_then(|r| r.e_tag())
                    .ok_or_else(|| AppError::S3(format!("{ctx}: part {n} returned no etag")))?;
                let len = (end - start + 1) as u64;
                tctx.progress.emit(TransferEvent::Progress {
                    transfer_id: tctx.transfer_id.clone(),
                    bytes_done: copied.fetch_add(len, Ordering::Relaxed) + len,
                    bytes_total: Some(from.meta.size as u64),
                });
                Ok::<_, AppError>(CompletedPart::builder().part_number(n).e_tag(etag).build())
            })
            .buffer_unordered(PART_CONCURRENCY)
            .try_collect::<Vec<CompletedPart>>();
        let mut parts = tokio::select! {
            _ = tctx.cancel.cancelled() => return Err(canceled(&tctx.transfer_id)),
            r = work => r?,
        };
        parts.sort_by_key(|p| p.part_number());

        self.client
            .complete_multipart_upload()
            .bucket(dst_bucket)
            .key(dst_key)
            .upload_id(upload_id)
            .multipart_upload(CompletedMultipartUpload::builder().set_parts(Some(parts)).build())
            .send()
            .await
            .map_err(|e| classify_aws(ctx, e))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::ObjectStore;

    #[test]
    fn part_ranges_cover_size_contiguously() {
        let size = 6 * 1024 * 1024 * 1024 + 7;
        let r = part_ranges(size, MIN_PART);
        assert_eq!(r.first().map(|p| (p.0, p.1)), Some((1, 0)));
        assert_eq!(r.last().map(|p| p.2), Some(size - 1));
        for w in r.windows(2) {
            assert_eq!(w[1].1, w[0].2 + 1);
            assert_eq!(w[1].0, w[0].0 + 1);
        }
    }

    #[test]
    fn part_ranges_stay_under_part_cap_for_5tb() {
        let size: i64 = 5 * 1024 * 1024 * 1024 * 1024;
        assert!(part_ranges(size, MIN_PART).len() as i64 <= MAX_PARTS);
    }

    #[test]
    fn copy_source_encodes_segments_and_version() {
        assert_eq!(copy_source("b", "a b/c.txt", None), "b/a%20b/c.txt");
        assert_eq!(copy_source("b", "k", Some("v1")), "b/k?versionId=v1");
        assert_eq!(copy_source("b", "a+b/\u{e9}", Some("x+y=")), "b/a%2Bb/%C3%A9?versionId=x%2By%3D");
    }

    mod tag_proxy {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/common/tag_proxy.rs"));
    }

    fn endpoint() -> String {
        std::env::var("MINIO_ENDPOINT").unwrap_or_else(|_| "http://localhost:9000".into())
    }

    async fn minio() -> Option<S3Store> {
        minio_at(endpoint()).await
    }

    async fn minio_at(endpoint: String) -> Option<S3Store> {
        let store = S3Store::new(crate::store::s3::S3Config {
            region: "us-east-1".into(),
            endpoint: Some(endpoint),
            access_key_id: "cosmogtest".into(),
            secret_access_key: "cosmogtest123".into(),
            addressing_style: "path".into(),
        })
        .await
        .unwrap();
        match store.list_buckets().await {
            Ok(_) => Some(store),
            Err(e) => {
                assert!(std::env::var("REQUIRE_MINIO").is_err(), "MinIO required: {e}");
                None
            }
        }
    }

    // The over 5 GB path, with small parts so it can run here.
    #[tokio::test]
    async fn multipart_copy_keeps_content_and_headers_and_a_cancel_leaves_nothing() {
        let Some(s) = minio().await else { return };
        let bucket = format!("cosmog-mpcopy-{}", uuid::Uuid::new_v4().simple());
        s.create_bucket(&bucket, None).await.unwrap();
        let data: Vec<u8> = (0..11 * 1024 * 1024u32).map(|i| (i / 7) as u8).collect();
        let md = [("owner".to_string(), "me".to_string())].into();
        s.put_object_bytes(&bucket, "src", "image/x-test", data.clone(), md).await.unwrap();
        let (meta, props) = s.head_for_copy(&bucket, "src").await.unwrap();
        let from = || CopyFrom { bucket: &bucket, version_id: None, meta: &meta, props: &props };
        let ranges = part_ranges(meta.size, 5 * 1024 * 1024);
        assert_eq!(ranges.len(), 3);

        let ctx = TransferCtx::new("t");
        ctx.cancel.cancel();
        let r = s.multipart_copy("t", from(), &bucket, "canceled", ranges.clone(), &ctx).await;
        assert!(matches!(r, Err(AppError::Canceled(_))), "{r:?}");
        assert!(s.head_object(&bucket, "canceled").await.unwrap_err().is_not_found());
        assert!(s.list_multipart_uploads(&bucket, Some("canceled"), None).await.unwrap().0.is_empty());

        let seen = std::sync::Arc::new(AtomicU64::new(0));
        let max = seen.clone();
        let ctx = TransferCtx::new("t").with_progress(crate::transfer::ProgressSink::from_fn(move |e| {
            if let TransferEvent::Progress { bytes_done, .. } = e {
                max.fetch_max(bytes_done, Ordering::SeqCst);
            }
        }));
        s.multipart_copy("t", from(), &bucket, "dst", ranges, &ctx).await.unwrap();
        assert_eq!(seen.load(Ordering::SeqCst), data.len() as u64);
        assert_eq!(s.read_object_full(&bucket, "dst", u64::MAX).await.unwrap(), data);
        let got = s.head_object(&bucket, "dst").await.unwrap();
        assert_eq!(got.content_type.as_deref(), Some("image/x-test"));
        assert_eq!(got.user_metadata.get("owner").map(String::as_str), Some("me"));

        for k in ["src", "dst"] {
            s.delete_object(&bucket, k).await.unwrap();
        }
        s.delete_bucket(&bucket).await.unwrap();
    }
    #[tokio::test]
    async fn a_multipart_copy_that_cannot_read_tags_succeeds_and_is_reported() {
        let Some(s) = minio().await else { return };
        let bucket = format!("cosmog-mpcopy-{}", uuid::Uuid::new_v4().simple());
        s.create_bucket(&bucket, None).await.unwrap();
        s.put_object_bytes(&bucket, "src", "text/plain", b"body".to_vec(), Default::default()).await.unwrap();
        s.put_object_tagging(&bucket, "src", &[crate::store::ObjectTag { key: "env".into(), value: "prod".into() }]).await.unwrap();
        let (meta, props) = s.head_for_copy(&bucket, "src").await.unwrap();
        let from = || CopyFrom { bucket: &bucket, version_id: None, meta: &meta, props: &props };
        let denied = minio_at(tag_proxy::start(&endpoint(), tag_proxy::DENIED).await).await.unwrap();

        let mut told = lost_tags::subscribe();
        for (store, dst) in [(&s, "kept"), (&denied, "lost")] {
            store.multipart_copy("t", from(), &bucket, dst, part_ranges(meta.size, MIN_PART), &TransferCtx::new("t")).await.unwrap();
        }
        let seen: Vec<_> = std::iter::from_fn(|| told.try_recv().ok()).filter(|l| l.bucket == bucket).map(|l| l.key).collect();
        let tags = (s.get_object_tagging(&bucket, "kept").await.unwrap().len(), s.get_object_tagging(&bucket, "lost").await.unwrap().len());
        for k in ["src", "kept", "lost"] {
            s.delete_object(&bucket, k).await.unwrap();
        }
        s.delete_bucket(&bucket).await.unwrap();
        assert_eq!(tags, (1, 0));
        assert_eq!(seen, ["lost"]);
    }
}
