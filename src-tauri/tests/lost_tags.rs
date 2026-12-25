//! An in-app save goes through when the old tags cannot be read, and says so (MinIO).
mod common;
#[path = "common/tag_proxy.rs"]
mod tag_proxy;

use std::sync::Arc;

use cosmog_lib::error::AppResult;
use cosmog_lib::store::lost_tags::{self, LostTags};
use cosmog_lib::store::s3::{S3Config, S3Store};
use cosmog_lib::store::{ObjectStore, ObjectTag, PutCond};

async fn behind_proxy(answer: (&'static str, &'static str)) -> Arc<dyn ObjectStore> {
    let store = S3Store::new(S3Config {
        region: common::MINIO_REGION.into(),
        endpoint: Some(tag_proxy::start(&common::minio_endpoint(), answer).await),
        access_key_id: common::MINIO_ACCESS_KEY.into(),
        secret_access_key: common::MINIO_SECRET_KEY.into(),
        addressing_style: "path".into(),
    });
    Arc::new(store.await.unwrap())
}

/// Saves a tagged file through `store` and returns what the user is told and what is left.
async fn save_tagged(store: Option<Arc<dyn ObjectStore>>, opened: Option<&str>) -> (AppResult<Option<String>>, Vec<LostTags>, String, usize, String) {
    let direct = common::make_store().await;
    let b = common::create_test_bucket(&direct, "cosmog-losttags").await;
    direct.put_object_bytes(&b, "d/k.txt", "text/plain", b"old".to_vec(), Default::default()).await.unwrap();
    let etag = direct.head_object(&b, "d/k.txt").await.unwrap().etag.unwrap();
    direct.put_object_tagging(&b, "d/k.txt", &[ObjectTag { key: "env".into(), value: "prod".into() }]).await.unwrap();

    let mut told = lost_tags::subscribe();
    let cond = PutCond { if_match: Some(opened.unwrap_or(&etag).into()), if_none_match: false, keep_props: true };
    let r = store.unwrap_or(direct.clone()).put_object_bytes_if(&b, "d/k.txt", "text/plain", b"new".to_vec(), Default::default(), cond).await;

    let seen = std::iter::from_fn(|| told.try_recv().ok()).filter(|l| l.bucket == b).collect();
    let body = String::from_utf8(direct.read_object_full(&b, "d/k.txt", 100).await.unwrap()).unwrap();
    let tags = direct.get_object_tagging(&b, "d/k.txt").await.unwrap().len();
    common::cleanup_bucket(&direct, &b).await;
    (r, seen, body, tags, b)
}

#[tokio::test]
#[serial_test::serial]
async fn a_save_without_the_right_to_read_tags_succeeds_and_is_reported_once() {
    require_minio!();
    let (r, told, body, tags, bucket) = save_tagged(Some(behind_proxy(tag_proxy::DENIED).await), None).await;
    r.unwrap();
    assert_eq!((body.as_str(), tags), ("new", 0));
    assert_eq!(told, [LostTags { bucket, key: "d/k.txt".into() }]);
}

#[tokio::test]
#[serial_test::serial]
async fn nothing_is_reported_when_no_tags_were_lost() {
    require_minio!();
    let (r, told, body, tags, _) = save_tagged(None, None).await;
    r.unwrap();
    assert_eq!((told.len(), body.as_str(), tags), (0, "new", 1), "tags were readable");

    let (r, told, _, _, _) = save_tagged(Some(behind_proxy(tag_proxy::UNSUPPORTED).await), None).await;
    r.unwrap();
    assert_eq!(told, [], "a provider without tags has none to lose");

    let (r, told, body, tags, _) = save_tagged(Some(behind_proxy(tag_proxy::DENIED).await), Some("\"other\"")).await;
    assert!(r.is_err());
    assert_eq!((told.len(), body.as_str(), tags), (0, "old", 1), "a refused save leaves the file alone");
}
