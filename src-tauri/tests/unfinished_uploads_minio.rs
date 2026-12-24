//! Unfinished uploads against MinIO: real uploads that Cosmog runs, has paused or can resume are
//! kept and still complete; uploads by another client are listed with size and removed.

mod common;
#[path = "common/fu_ctx.rs"]
mod fu_ctx;

use cosmog_lib::db::transfers::{Transfer, TransferOrigin, TransferStatus};
use cosmog_lib::folder_upload as fu;
use cosmog_lib::store::PutOptions;
use cosmog_lib::transfer::ProgressSink;
use cosmog_lib::unfinished_uploads::{self as uploads, InUse, ListedUpload, UploadRef};
use fu_ctx::{analyze_checked, body, make_ctx, small_parts, wait_settled, wait_until, write, Ctx};
use futures::StreamExt;
use tokio_util::sync::CancellationToken;

const MIB: usize = 1024 * 1024;

/// Another program: a plain SDK client that knows nothing of Cosmog's records.
fn other_client() -> aws_sdk_s3::Client {
    use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};
    let creds = Credentials::new(common::MINIO_ACCESS_KEY, common::MINIO_SECRET_KEY, None, None, "test");
    let conf = aws_sdk_s3::Config::builder()
        .behavior_version(BehaviorVersion::latest())
        .region(Region::new(common::MINIO_REGION))
        .endpoint_url(common::minio_endpoint())
        .credentials_provider(creds)
        .force_path_style(true)
        .build();
    aws_sdk_s3::Client::from_conf(conf)
}

async fn begin(c: &aws_sdk_s3::Client, bucket: &str, key: &str, parts: &[usize]) -> UploadRef {
    let up = c.create_multipart_upload().bucket(bucket).key(key).send().await.unwrap();
    let id = up.upload_id().unwrap().to_string();
    for (i, len) in parts.iter().enumerate() {
        let part = c.upload_part().bucket(bucket).key(key).upload_id(&id).part_number(i as i32 + 1);
        part.body(vec![7u8; *len].into()).send().await.unwrap();
    }
    UploadRef { key: key.into(), upload_id: id }
}

async fn listed(ctx: &Ctx, bucket: &str) -> Vec<ListedUpload> {
    let p = uploads::list_page(&ctx.db, &ctx.store, bucket, None).await.unwrap();
    assert!(p.continuation.is_none());
    p.uploads
}

/// Everything on MinIO is seconds old, so "older than" here means "started before next minute".
async fn remove_all_old(ctx: &Ctx, bucket: &str) -> uploads::CleanupResult {
    let cutoff = chrono::Utc::now().timestamp() + 60;
    uploads::remove_stale(&ctx.db, &ctx.store, bucket, cutoff, |_, _| {}, &CancellationToken::new()).await.unwrap()
}

/// Neither way of removing touches the only upload in the bucket.
async fn assert_protected(ctx: &Ctx, bucket: &str, state: InUse) {
    let l = listed(ctx, bucket).await;
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].in_use, Some(state));
    let up = UploadRef { key: l[0].upload.key.clone(), upload_id: l[0].upload.upload_id.clone() };
    assert_eq!(uploads::remove(&ctx.db, &ctx.store, bucket, &up).await.unwrap_err().code(), "conflict");
    let r = remove_all_old(ctx, bucket).await;
    assert_eq!((r.removed, r.failed, r.in_use), (0, 0, 1));
}

async fn enqueue(ctx: &Ctx, acct: &str, bucket: &str, path: &std::path::Path, origin: TransferOrigin) -> String {
    let (store, sink) = (ctx.store.clone(), ProgressSink::from_fn(|_| {}));
    ctx.transfers
        .enqueue_upload(store, acct.into(), bucket.into(), "big.bin".into(), path.into(), PutOptions::default(), sink, origin)
        .await
        .unwrap()
}

async fn row(ctx: &Ctx, id: &str) -> Transfer {
    ctx.db.get_transfer(id).await.unwrap()
}

async fn wait_done(ctx: &Ctx, id: &str) {
    wait_until(60, || async { row(ctx, id).await.status == TransferStatus::Done }).await;
}

#[tokio::test]
#[serial_test::serial]
async fn other_programs_uploads_are_listed_with_size_and_removed() {
    require_minio!();
    let store = common::make_store().await;
    let bucket = common::create_test_bucket(&store, "cosmog-unf").await;
    let (ctx, _d, _acct) = make_ctx(store.clone(), 2).await;
    let c = other_client();
    assert!(listed(&ctx, &bucket).await.is_empty());

    let two = begin(&c, &bucket, "dir/ü two.bin", &[5 * MIB, 123]).await;
    let none = begin(&c, &bucket, "none.bin", &[]).await;
    let l = listed(&ctx, &bucket).await;
    let got: Vec<_> = l.iter().map(|u| (u.upload.key.as_str(), u.upload.upload_id.as_str(), u.in_use)).collect();
    assert_eq!(got, [(two.key.as_str(), two.upload_id.as_str(), None), (none.key.as_str(), none.upload_id.as_str(), None)]);
    let age = chrono::Utc::now().timestamp() - l[0].upload.initiated_at.unwrap();
    assert!((-5..60).contains(&age), "start time off by {age}s");
    let sizes = uploads::sizes(&store, &bucket, vec![two.clone(), none.clone()]).await;
    assert_eq!(sizes, [Some(5 * MIB as u64 + 123), Some(0)]);

    // The youngest allowed bulk cutoff leaves both alone.
    let cutoff = uploads::cutoff_for(chrono::Utc::now().timestamp(), 0);
    let r = uploads::remove_stale(&ctx.db, &store, &bucket, cutoff, |_, _| {}, &CancellationToken::new()).await.unwrap();
    assert_eq!(r.removed, 0);

    uploads::remove(&ctx.db, &store, &bucket, &two).await.unwrap();
    let left = listed(&ctx, &bucket).await;
    assert_eq!(left.iter().map(|u| &u.upload.upload_id).collect::<Vec<_>>(), [&none.upload_id]);
    let parts = c.list_parts().bucket(&bucket).key(&two.key).upload_id(&two.upload_id).send().await;
    assert!(parts.is_err(), "the parts are gone too");
    assert_eq!(remove_all_old(&ctx, &bucket).await.removed, 1);
    assert!(listed(&ctx, &bucket).await.is_empty());
    common::cleanup_bucket(&store, &bucket).await;
}

/// More than the 1000 that AWS puts on a page. MinIO sends all in one, so this is about volume.
#[tokio::test]
#[serial_test::serial]
async fn more_than_a_thousand_uploads_are_all_removed() {
    require_minio!();
    let store = common::make_store().await;
    let bucket = common::create_test_bucket(&store, "cosmog-unf-many").await;
    let (ctx, _d, _acct) = make_ctx(store.clone(), 2).await;
    let c = other_client();
    let keys: Vec<_> = (0..1100).map(|i| format!("k/{:04}", i / 2)).collect();
    futures::stream::iter(&keys).for_each_concurrent(32, |k| async { drop(begin(&c, &bucket, k, &[]).await) }).await;
    assert_eq!(listed(&ctx, &bucket).await.len(), 1100);
    let r = remove_all_old(&ctx, &bucket).await;
    assert_eq!((r.removed, r.failed), (1100, 0));
    assert!(listed(&ctx, &bucket).await.is_empty());
    common::cleanup_bucket(&store, &bucket).await;
}

/// Night Watcher uploads go through the same call with this origin.
#[tokio::test]
#[serial_test::serial]
async fn running_paused_and_resumable_uploads_are_kept_and_complete() {
    require_minio!();
    let store = common::make_store().await;
    let bucket = common::create_test_bucket(&store, "cosmog-unf-own").await;
    let (ctx, dir, acct) = make_ctx(store.clone(), 2).await;
    small_parts(&ctx).await;
    let data = body(120 * MIB, 3);
    let path = dir.path().join("big.bin");
    std::fs::write(&path, &data).unwrap();

    let id = enqueue(&ctx, &acct, &bucket, &path, TransferOrigin::NightWatch).await;
    wait_until(30, || async { row(&ctx, &id).await.upload_id.is_some() }).await;
    assert_protected(&ctx, &bucket, InUse::Running).await;

    ctx.transfers.suspend(&id);
    wait_until(30, || async { !ctx.transfers.is_live(&id) }).await;
    assert_eq!(row(&ctx, &id).await.status, TransferStatus::Paused, "still uploading when it was checked");
    assert_protected(&ctx, &bucket, InUse::Paused).await;

    // As after a crash: the row is failed but Retry can continue it.
    ctx.db.update_transfer_status(&id, TransferStatus::Failed, None).await.unwrap();
    assert_protected(&ctx, &bucket, InUse::Resumable).await;

    let upload_id = row(&ctx, &id).await.upload_id;
    let again = ctx.transfers.retry(store.clone(), &id, ProgressSink::from_fn(|_| {})).await.unwrap();
    assert_eq!(row(&ctx, &again).await.upload_id, upload_id, "resumed, not restarted");
    wait_done(&ctx, &again).await;
    assert!(store.read_object_full(&bucket, "big.bin", u64::MAX).await.unwrap() == data, "content differs");
    assert!(listed(&ctx, &bucket).await.is_empty());
    common::cleanup_bucket(&store, &bucket).await;
}

#[tokio::test]
#[serial_test::serial]
async fn a_paused_folder_upload_is_kept_and_resumes() {
    require_minio!();
    let store = common::make_store().await;
    let bucket = common::create_test_bucket(&store, "cosmog-unf-fu").await;
    let (ctx, _d, acct) = make_ctx(store.clone(), 2).await;
    small_parts(&ctx).await;
    let src = tempfile::tempdir().unwrap();
    let data = body(80 * MIB, 5);
    write(src.path(), "big.bin", &data);
    let job = analyze_checked(&ctx, &acct, &bucket, src.path(), "p/").await;
    fu::approve(&ctx, &job, None, true).await.unwrap();
    wait_until(30, || async { ctx.db.list_job_transfers(&job).await.unwrap().iter().any(|r| r.upload_id.is_some()) }).await;
    fu::pause(&ctx, &job).await.unwrap();
    assert_protected(&ctx, &bucket, InUse::Paused).await;
    fu::resume(&ctx, &job).await.unwrap();
    assert_eq!(wait_settled(&ctx, &job, 60).await.state, cosmog_lib::db::folder_upload::JobState::Completed);
    assert!(store.read_object_full(&bucket, "p/big.bin", u64::MAX).await.unwrap() == data, "content differs");
    common::cleanup_bucket(&store, &bucket).await;
}

/// Between "create upload" and the id reaching the row, only the key can tell.
#[tokio::test]
#[serial_test::serial]
async fn a_queued_upload_without_an_id_protects_its_key_only() {
    require_minio!();
    let store = common::make_store().await;
    let bucket = common::create_test_bucket(&store, "cosmog-unf-q").await;
    let (ctx, _d, acct) = make_ctx(store.clone(), 2).await;
    let c = other_client();
    let same = begin(&c, &bucket, "big.bin", &[]).await;
    begin(&c, &bucket, "other.bin", &[]).await;
    ctx.db
        .insert_transfer(cosmog_lib::db::transfers::NewTransfer {
            id: "q".into(),
            account_id: acct,
            bucket: bucket.clone(),
            key: "big.bin".into(),
            direction: cosmog_lib::db::transfers::Direction::Upload,
            local_path: "/x".into(),
            options_json: None,
            origin: TransferOrigin::User,
            job_id: None,
        })
        .await
        .unwrap();
    let r = remove_all_old(&ctx, &bucket).await;
    assert_eq!((r.removed, r.in_use), (1, 1));
    assert_eq!(listed(&ctx, &bucket).await[0].upload.upload_id, same.upload_id);
    ctx.db.delete_transfer("q").await.unwrap();
    uploads::remove(&ctx.db, &store, &bucket, &same).await.unwrap();
    common::cleanup_bucket(&store, &bucket).await;
}
