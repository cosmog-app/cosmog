//! What an in-app save and a rename do to the properties of an existing object (MinIO).
mod common;

use aws_sdk_s3::primitives::ByteStream;
use aws_sdk_s3::types::StorageClass;
use cosmog_lib::store::{ObjectStore, PutCond};
use std::sync::Arc;

/// Raw client: sets and reads headers the app's own types do not expose.
fn raw() -> aws_sdk_s3::Client {
    let creds = aws_credential_types::Credentials::new(common::MINIO_ACCESS_KEY, common::MINIO_SECRET_KEY, None, None, "test");
    aws_sdk_s3::Client::from_conf(
        aws_sdk_s3::Config::builder()
            .behavior_version(aws_sdk_s3::config::BehaviorVersion::latest())
            .region(aws_sdk_s3::config::Region::new(common::MINIO_REGION))
            .endpoint_url(common::minio_endpoint())
            .credentials_provider(creds)
            .force_path_style(true)
            .build(),
    )
}

async fn put_rich(c: &aws_sdk_s3::Client, bucket: &str, key: &str) -> String {
    c.put_object()
        .bucket(bucket)
        .key(key)
        .content_type("text/css")
        .cache_control("max-age=3600")
        .content_disposition("inline")
        .content_language("en")
        .metadata("owner", "team-a")
        .tagging("env=prod")
        .storage_class(StorageClass::ReducedRedundancy)
        .body(ByteStream::from_static(b"v1"))
        .send()
        .await
        .unwrap()
        .e_tag()
        .unwrap()
        .to_string()
}

/// The store call behind `put_object_text` / `put_object_bytes_cmd`.
async fn save(store: &Arc<dyn ObjectStore>, bucket: &str, key: &str, body: &[u8], opened: &str) -> cosmog_lib::error::AppResult<()> {
    let cond = PutCond { if_match: Some(opened.into()), if_none_match: false, keep_props: true };
    store.put_object_bytes_if(bucket, key, "text/css", body.to_vec(), Default::default(), cond).await.map(|_| ())
}

#[tokio::test]
#[serial_test::serial]
async fn in_app_save_keeps_the_objects_properties() {
    require_minio!();
    let store = common::make_store().await;
    let c = raw();
    let bucket = common::create_test_bucket(&store, "cosmog-props").await;
    let etag = put_rich(&c, &bucket, "a.css").await;

    save(&store, &bucket, "a.css", b"v2", &etag).await.unwrap();

    let h = c.head_object().bucket(&bucket).key("a.css").send().await.unwrap();
    let tags = c.get_object_tagging().bucket(&bucket).key("a.css").send().await.unwrap();
    common::cleanup_bucket(&store, &bucket).await;
    let got = (
        h.cache_control().map(str::to_string),
        h.content_disposition().map(str::to_string),
        h.content_language().map(str::to_string),
        h.metadata().and_then(|m| m.get("owner").cloned()),
        tags.tag_set().iter().map(|t| format!("{}={}", t.key(), t.value())).collect::<Vec<_>>(),
        h.storage_class().map(|s| s.as_str().to_string()),
    );
    let s = |v: &str| Some(v.to_string());
    assert_eq!(got, (s("max-age=3600"), s("inline"), s("en"), s("team-a"), vec!["env=prod".to_string()], s("REDUCED_REDUNDANCY")));
}

#[tokio::test]
#[serial_test::serial]
async fn in_app_save_refuses_to_replace_a_newer_remote_edit() {
    require_minio!();
    let store = common::make_store().await;
    let c = raw();
    let bucket = common::create_test_bucket(&store, "cosmog-lostupd").await;
    let opened = put_rich(&c, &bucket, "a.css").await;
    // Someone else saves while our editor is open.
    c.put_object().bucket(&bucket).key("a.css").body(ByteStream::from_static(b"theirs")).send().await.unwrap();

    let res = save(&store, &bucket, "a.css", b"ours", &opened).await;

    let now = store.read_object_full(&bucket, "a.css", 1024).await.unwrap();
    common::cleanup_bucket(&store, &bucket).await;
    assert_eq!(String::from_utf8(now).unwrap(), "theirs", "the other edit was overwritten; save returned {res:?}");
    assert!(matches!(res, Err(cosmog_lib::error::AppError::Conflict(_))), "{res:?}");
}

#[tokio::test]
#[serial_test::serial]
async fn copy_keeps_the_storage_class() {
    require_minio!();
    let store = common::make_store().await;
    let c = raw();
    let bucket = common::create_test_bucket(&store, "cosmog-class").await;
    put_rich(&c, &bucket, "old").await;
    let before = c.head_object().bucket(&bucket).key("old").send().await.unwrap();
    assert_eq!(before.storage_class(), Some(&StorageClass::ReducedRedundancy), "test setup");

    // Rename = this copy, then delete of the source.
    store.copy_object(&bucket, "old", &bucket, "new").await.unwrap();

    let after = c.head_object().bucket(&bucket).key("new").send().await.unwrap();
    common::cleanup_bucket(&store, &bucket).await;
    assert_eq!(after.storage_class(), Some(&StorageClass::ReducedRedundancy), "None means STANDARD");
    assert_eq!(after.cache_control(), Some("max-age=3600"));
}

/// Two distinct S3 objects whose keys differ only in a trailing space.
#[tokio::test]
#[serial_test::serial]
async fn validated_key_still_names_the_same_object() {
    require_minio!();
    let store = common::make_store().await;
    let bucket = common::create_test_bucket(&store, "cosmog-space").await;
    store.put_object_bytes(&bucket, "a.txt", "text/plain", b"other file".to_vec(), Default::default()).await.unwrap();
    store.put_object_bytes(&bucket, "a.txt ", "text/plain", b"wanted".to_vec(), Default::default()).await.unwrap();

    // What enqueue_download / enqueue_upload do with the key they are given.
    let key = cosmog_lib::validate::require_key("key", "a.txt ".into()).unwrap();
    let got = store.read_object_full(&bucket, &key, 1024).await.unwrap();
    common::cleanup_bucket(&store, &bucket).await;
    assert_eq!(String::from_utf8(got).unwrap(), "wanted", "asked for \"a.txt \", used {key:?}");
}
