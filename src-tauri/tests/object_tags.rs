//! File tags: against MinIO, and against a scripted server for answers MinIO never gives.
mod common;

use std::sync::{Arc, Mutex};

use cosmog_lib::error::AppError;
use cosmog_lib::object_tags::{save, TagSave};
use cosmog_lib::store::s3::{S3Config, S3Store};
use cosmog_lib::store::{ObjectStore, ObjectTag, PutOptions};
use cosmog_lib::transfer::TransferCtx;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn tag(k: &str, v: &str) -> ObjectTag {
    ObjectTag { key: k.into(), value: v.into() }
}

async fn tags_of(store: &Arc<dyn ObjectStore>, bucket: &str, key: &str) -> Vec<(String, String)> {
    let mut v: Vec<_> = store.get_object_tagging(bucket, key).await.unwrap().into_iter().map(|t| (t.key, t.value)).collect();
    v.sort();
    v
}

fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

async fn put(store: &Arc<dyn ObjectStore>, bucket: &str, key: &str) {
    store.put_object_bytes(bucket, key, "text/plain", b"body".to_vec(), Default::default()).await.unwrap();
}

#[tokio::test]
#[serial_test::serial]
async fn tags_are_added_edited_and_removed_without_touching_the_file() {
    require_minio!();
    let store = common::make_store().await;
    let b = common::create_test_bucket(&store, "cosmog-tags").await;
    let key = "dir/a b+é.txt";
    put(&store, &b, key).await;
    assert_eq!(tags_of(&store, &b, key).await, vec![]);

    let one = [tag("env", "prod"), tag("Cost center", "a+b-c=d._:/@ 1"), tag("empty", "")];
    assert_eq!(save(store.as_ref(), &b, key, &[], &one).await.unwrap(), TagSave::Saved);
    assert_eq!(tags_of(&store, &b, key).await, pairs(&[("Cost center", "a+b-c=d._:/@ 1"), ("empty", ""), ("env", "prod")]));

    let two = [tag("env", "dev")];
    assert_eq!(save(store.as_ref(), &b, key, &one, &two).await.unwrap(), TagSave::Saved);
    assert_eq!(tags_of(&store, &b, key).await, pairs(&[("env", "dev")]));

    assert_eq!(save(store.as_ref(), &b, key, &two, &[]).await.unwrap(), TagSave::Saved);
    assert_eq!(tags_of(&store, &b, key).await, vec![]);
    let body = store.read_object_full(&b, key, 100).await.unwrap();
    common::cleanup_bucket(&store, &b).await;
    assert_eq!(body, b"body");
}

#[tokio::test]
#[serial_test::serial]
async fn a_change_made_elsewhere_is_reported_and_kept() {
    require_minio!();
    let store = common::make_store().await;
    let b = common::create_test_bucket(&store, "cosmog-tags").await;
    put(&store, &b, "k").await;
    let loaded = [tag("a", "1")];
    store.put_object_tagging(&b, "k", &loaded).await.unwrap();
    let theirs = [tag("a", "1"), tag("theirs", "x")];
    store.put_object_tagging(&b, "k", &theirs).await.unwrap();

    let edit = save(store.as_ref(), &b, "k", &loaded, &[tag("a", "2")]).await.unwrap();
    let clear = save(store.as_ref(), &b, "k", &loaded, &[]).await.unwrap();
    let kept = tags_of(&store, &b, "k").await;
    // After seeing them the user may still replace them.
    let forced = save(store.as_ref(), &b, "k", &theirs, &[tag("a", "2")]).await.unwrap();
    let end = tags_of(&store, &b, "k").await;
    common::cleanup_bucket(&store, &b).await;

    for r in [edit, clear] {
        let TagSave::Changed { current } = r else { panic!("{r:?}") };
        assert!(current.len() == 2 && current.contains(&theirs[1]), "{current:?}");
    }
    assert_eq!(kept, pairs(&[("a", "1"), ("theirs", "x")]));
    assert_eq!(forced, TagSave::Saved);
    assert_eq!(end, pairs(&[("a", "2")]));
}

#[tokio::test]
#[serial_test::serial]
async fn invalid_tags_and_missing_files_change_nothing() {
    require_minio!();
    let store = common::make_store().await;
    let b = common::create_test_bucket(&store, "cosmog-tags").await;
    put(&store, &b, "k").await;
    let old = [tag("a", "1")];
    store.put_object_tagging(&b, "k", &old).await.unwrap();

    let bad = save(store.as_ref(), &b, "k", &old, &[tag("aws:x", "1")]).await;
    // Valid on AWS, refused by MinIO: the provider's own rule surfaces as invalid input.
    let refused = save(store.as_ref(), &b, "k", &old, &[tag("Größe", "1")]).await;
    let gone = save(store.as_ref(), &b, "missing", &[], &[tag("a", "1")]).await;
    let kept = tags_of(&store, &b, "k").await;
    common::cleanup_bucket(&store, &b).await;
    assert!(matches!(bad, Err(AppError::InvalidInput(_))), "{bad:?}");
    assert!(matches!(refused, Err(AppError::InvalidInput(_))), "{refused:?}");
    assert!(gone.as_ref().is_err_and(|e| e.is_not_found()), "{gone:?}");
    assert_eq!(kept, pairs(&[("a", "1")]));
}

/// Rename and restore are server copies, which carry tags. A re-upload is a new object.
#[tokio::test]
#[serial_test::serial]
async fn copy_and_restore_keep_tags_and_a_new_upload_drops_them() {
    require_minio!();
    let store = common::make_store().await;
    let b = common::create_test_bucket(&store, "cosmog-tags").await;
    put(&store, &b, "k").await;
    store.put_object_tagging(&b, "k", &[tag("a b", "1+2")]).await.unwrap();
    store.copy_object(&b, "k", &b, "renamed").await.unwrap();
    let copied = tags_of(&store, &b, "renamed").await;

    let tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp.path(), b"new").unwrap();
    store.put_object(&b, "k", tmp.path().into(), PutOptions::default(), TransferCtx::new("t".to_string())).await.unwrap();
    let uploaded = tags_of(&store, &b, "k").await;

    store.put_bucket_versioning(&b, true).await.unwrap();
    put(&store, &b, "v").await;
    store.put_object_tagging(&b, "v", &[tag("ver", "1")]).await.unwrap();
    let first = store.list_object_versions(&b, Some("v"), None).await.unwrap().0[0].version_id.clone().unwrap();
    put(&store, &b, "v").await;
    let second = tags_of(&store, &b, "v").await;
    store.restore_object_version(&b, "v", &first).await.unwrap();
    let restored = tags_of(&store, &b, "v").await;

    for v in store.list_object_versions(&b, None, None).await.unwrap().0 {
        store.delete_object_version(&b, &v.key, v.version_id.as_deref().unwrap()).await.unwrap();
    }
    common::cleanup_bucket(&store, &b).await;
    assert_eq!(copied, pairs(&[("a b", "1+2")]));
    assert_eq!(uploaded, vec![]);
    assert_eq!(second, vec![]);
    assert_eq!(restored, pairs(&[("ver", "1")]));
}

/// Answers every GET with `get` and every write with 200; records the methods it saw.
async fn scripted(get: (&'static str, &'static str)) -> (Arc<dyn ObjectStore>, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let mut buf = Vec::new();
            let mut b = [0u8; 4096];
            // Read head and body, so the client is never cut off mid-request.
            loop {
                let n = s.read(&mut b).await.unwrap_or(0);
                buf.extend_from_slice(&b[..n]);
                let text = String::from_utf8_lossy(&buf).to_lowercase();
                let Some((head, body)) = text.split_once("\r\n\r\n") else {
                    if n == 0 { break } else { continue }
                };
                let want: usize = head.lines().find_map(|l| l.strip_prefix("content-length:")).map_or(0, |v| v.trim().parse().unwrap());
                if n == 0 || body.len() >= want { break }
            }
            let method = String::from_utf8_lossy(&buf).split(' ').next().unwrap_or_default().to_string();
            let (status, body) = if method == "GET" { get } else { ("200 OK", "") };
            log.lock().unwrap().push(method);
            let _ = s.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
        }
    });
    let store = S3Store::new(S3Config {
        region: "us-east-1".into(),
        endpoint: Some(format!("http://127.0.0.1:{port}")),
        access_key_id: "test".into(),
        secret_access_key: "test".into(),
        addressing_style: "path".into(),
    });
    (Arc::new(store.await.unwrap()), seen)
}

#[tokio::test]
async fn a_denied_read_is_an_error_and_never_leads_to_a_write() {
    let (store, seen) = scripted(("403 Forbidden", "<Error><Code>AccessDenied</Code><Message>no</Message></Error>")).await;
    let read = store.get_object_tagging("b", "k").await;
    assert!(matches!(&read, Err(AppError::AccessDenied(d)) if d.starts_with("get_object_tagging")), "{read:?}");
    for tags in [vec![], vec![tag("a", "1")]] {
        let r = save(store.as_ref(), "b", "k", &[tag("old", "1")], &tags).await;
        assert!(matches!(r, Err(AppError::AccessDenied(_))), "{r:?}");
    }
    assert_eq!(*seen.lock().unwrap(), ["GET", "GET", "GET"]);
}

#[tokio::test]
async fn a_provider_without_tagging_is_reported_as_unsupported() {
    let (store, _) = scripted(("501 Not Implemented", "<Error><Code>NotImplemented</Code><Message>no</Message></Error>")).await;
    let r = store.get_object_tagging("b", "k").await;
    assert!(matches!(r, Err(AppError::Unsupported(_))), "{r:?}");

    // Accepts the write but keeps nothing.
    let (store, seen) = scripted(("200 OK", "<Tagging><TagSet></TagSet></Tagging>")).await;
    let r = save(store.as_ref(), "b", "k", &[], &[tag("a", "1")]).await;
    assert!(matches!(r, Err(AppError::Unsupported(_))), "{r:?}");
    assert_eq!(*seen.lock().unwrap(), ["GET", "PUT", "GET"]);
}

#[tokio::test]
async fn no_such_tag_set_means_no_tags() {
    let (store, _) = scripted(("404 Not Found", "<Error><Code>NoSuchTagSet</Code><Message>none</Message></Error>")).await;
    assert_eq!(store.get_object_tagging("b", "k").await.unwrap(), vec![]);
}
