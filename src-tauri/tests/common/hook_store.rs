//! Wraps a real store and calls a hook before and after each object operation, so a test can
//! fail it, change the bucket mid-way or cancel.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use cosmog_lib::error::{AppError, AppResult};
use cosmog_lib::store::*;
use cosmog_lib::transfer::{CompletedPart, DownloadResult, TransferCtx, UploadResult};
use futures::future::BoxFuture;

/// `(step, key)`; steps are `<op>` before and `<op>:done` after a success.
pub type Hook = Arc<dyn Fn(&'static str, String) -> BoxFuture<'static, AppResult<()>> + Send + Sync>;

pub struct HookStore {
    pub inner: Arc<dyn ObjectStore>,
    hook: Hook,
    pub steps: Mutex<Vec<(&'static str, String)>>,
}

impl HookStore {
    pub fn new(inner: Arc<dyn ObjectStore>, hook: Hook) -> Arc<Self> {
        Arc::new(Self { inner, hook, steps: Mutex::default() })
    }

    async fn at(&self, step: &'static str, key: &str) -> AppResult<()> {
        self.steps.lock().unwrap().push((step, key.into()));
        (self.hook)(step, key.into()).await
    }

    pub fn count(&self, step: &str) -> usize {
        self.steps.lock().unwrap().iter().filter(|(s, _)| *s == step).count()
    }
}

fn unsupported<T>() -> AppResult<T> {
    Err(AppError::Unsupported("hook store".into()))
}

#[async_trait]
impl ObjectStore for HookStore {
    async fn list_buckets(&self) -> AppResult<Vec<Bucket>> { unsupported() }
    async fn create_bucket(&self, _: &str, _: Option<&str>) -> AppResult<()> { unsupported() }
    async fn delete_bucket(&self, _: &str) -> AppResult<()> { unsupported() }
    async fn head_bucket(&self, b: &str) -> AppResult<()> { self.inner.head_bucket(b).await }
    async fn get_bucket_location(&self, b: &str) -> AppResult<Option<String>> { self.inner.get_bucket_location(b).await }
    async fn put_bucket_acl(&self, _: &str, _: CannedAcl) -> AppResult<()> { unsupported() }
    async fn get_bucket_versioning(&self, b: &str) -> AppResult<bool> { self.inner.get_bucket_versioning(b).await }
    async fn put_bucket_versioning(&self, _: &str, _: bool) -> AppResult<()> { unsupported() }
    async fn get_bucket_policy(&self, _: &str) -> AppResult<Option<String>> { Ok(None) }
    async fn put_bucket_policy(&self, _: &str, _: String) -> AppResult<()> { unsupported() }
    async fn delete_bucket_policy(&self, _: &str) -> AppResult<()> { unsupported() }
    async fn get_bucket_cors(&self, _: &str) -> AppResult<Option<CorsConfig>> { Ok(None) }
    async fn put_bucket_cors(&self, _: &str, _: CorsConfig) -> AppResult<()> { unsupported() }
    async fn delete_bucket_cors(&self, _: &str) -> AppResult<()> { unsupported() }
    async fn list_objects(&self, b: &str, o: ListOptions) -> AppResult<ListPage> { self.inner.list_objects(b, o).await }
    async fn head_object(&self, b: &str, k: &str) -> AppResult<ObjectMeta> {
        self.at("head", k).await?;
        self.inner.head_object(b, k).await
    }
    async fn head_for_copy(&self, b: &str, k: &str) -> AppResult<(ObjectMeta, PutOptions)> { self.inner.head_for_copy(b, k).await }
    async fn copy_object_from(&self, sb: &str, s: &ObjectMeta, p: &PutOptions, db: &str, dk: &str, c: &TransferCtx) -> AppResult<()> {
        self.at("copy", dk).await?;
        self.inner.copy_object_from(sb, s, p, db, dk, c).await?;
        self.at("copy:done", dk).await
    }
    async fn read_object_part(&self, b: &str, k: &str, s: u64, l: u64, m: Option<&str>) -> AppResult<Vec<u8>> {
        self.at("read", k).await?;
        self.inner.read_object_part(b, k, s, l, m).await
    }
    async fn create_multipart_upload(&self, b: &str, k: &str, o: &PutOptions) -> AppResult<String> { self.inner.create_multipart_upload(b, k, o).await }
    async fn upload_part_file(&self, b: &str, k: &str, id: &str, n: i32, f: &Path) -> AppResult<String> {
        self.at("part", k).await?;
        self.inner.upload_part_file(b, k, id, n, f).await
    }
    async fn complete_multipart_upload(&self, b: &str, k: &str, id: &str, p: &[CompletedPart], c: bool) -> AppResult<Option<String>> {
        self.at("complete", k).await?;
        self.inner.complete_multipart_upload(b, k, id, p, c).await
    }
    async fn create_folder(&self, b: &str, p: &str) -> AppResult<()> { self.inner.create_folder(b, p).await }
    async fn create_folder_if_absent(&self, b: &str, p: &str) -> AppResult<bool> { self.inner.create_folder_if_absent(b, p).await }
    async fn delete_object(&self, b: &str, k: &str) -> AppResult<()> {
        self.at("delete", k).await?;
        self.inner.delete_object(b, k).await
    }
    async fn delete_objects(&self, _: &str, _: &[String]) -> AppResult<DeleteObjectsResult> { unsupported() }
    async fn delete_object_version(&self, _: &str, _: &str, _: &str) -> AppResult<()> { unsupported() }
    async fn restore_object_version(&self, _: &str, _: &str, _: &str) -> AppResult<()> { unsupported() }
    async fn list_object_versions(&self, _: &str, _: Option<&str>, _: Option<String>) -> AppResult<(Vec<ObjectVersion>, Option<String>)> { unsupported() }
    async fn copy_object(&self, _: &str, _: &str, _: &str, _: &str) -> AppResult<()> { unsupported() }
    async fn put_object_acl(&self, _: &str, _: &str, _: CannedAcl) -> AppResult<()> { unsupported() }
    async fn presign_get(&self, _: &str, _: &str, _: u64) -> AppResult<String> { unsupported() }
    async fn read_object_range(&self, _: &str, _: &str, _: u64) -> AppResult<ObjectPreview> { unsupported() }
    async fn read_object_full(&self, b: &str, k: &str, m: u64) -> AppResult<Vec<u8>> { self.inner.read_object_full(b, k, m).await }
    async fn get_object_tagging(&self, b: &str, k: &str) -> AppResult<Vec<ObjectTag>> { self.inner.get_object_tagging(b, k).await }
    async fn put_object_tagging(&self, b: &str, k: &str, t: &[ObjectTag]) -> AppResult<()> { self.inner.put_object_tagging(b, k, t).await }
    async fn delete_object_tagging(&self, _: &str, _: &str) -> AppResult<()> { unsupported() }
    async fn put_object(&self, b: &str, k: &str, s: PathBuf, o: PutOptions, c: TransferCtx) -> AppResult<UploadResult> {
        self.at("put", k).await?;
        self.inner.put_object(b, k, s, o, c).await
    }
    async fn put_object_bytes(&self, _: &str, _: &str, _: &str, _: Vec<u8>, _: std::collections::HashMap<String, String>) -> AppResult<()> { unsupported() }
    async fn get_object(&self, _: &str, _: &str, _: PathBuf, _: GetOptions, _: TransferCtx) -> AppResult<DownloadResult> { unsupported() }
    async fn abort_multipart_upload(&self, b: &str, k: &str, id: &str) -> AppResult<()> {
        self.at("abort", k).await?;
        self.inner.abort_multipart_upload(b, k, id).await
    }
    async fn list_multipart_uploads(&self, b: &str, p: Option<&str>, m: Option<String>) -> AppResult<(Vec<PendingMultipartUpload>, Option<String>)> { self.inner.list_multipart_uploads(b, p, m).await }
}
