//! Transfers against a scripted HTTP server, for what MinIO cannot show: an object replaced
//! mid-download, a server that ignores `Range`, and the exact headers of a copy request.
mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use cosmog_lib::db::transfers::TransferStatus;
use cosmog_lib::store::s3::{S3Config, S3Store};
use cosmog_lib::store::{GetOptions, ObjectStore};
use cosmog_lib::transfer::{ProgressSink, TransferManager};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone)]
struct Object {
    body: Arc<Vec<u8>>,
    etag: &'static str,
    modified: chrono::DateTime<chrono::Utc>,
}

struct Server {
    object: Mutex<Object>,
    /// First GET: send half, replace the object with this, send a bit more, drop the connection.
    replace_with: Mutex<Option<Object>>,
    ignore_range: bool,
    gets: Mutex<Vec<String>>,
    copies: Mutex<Vec<String>>,
}

impl Server {
    fn new(object: Object) -> Self {
        Self { object: Mutex::new(object), replace_with: Mutex::default(), ignore_range: false, gets: Mutex::default(), copies: Mutex::default() }
    }
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

const HTTP_DATE: &str = "%a, %d %b %Y %H:%M:%S GMT";

async fn handle(srv: Arc<Server>, mut s: TcpStream) -> std::io::Result<()> {
    let mut buf = Vec::new();
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let mut b = [0u8; 4096];
        let n = s.read(&mut b).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&b[..n]);
    }
    let head = String::from_utf8_lossy(&buf).to_string();
    let obj = srv.object.lock().unwrap().clone();
    let total = obj.body.len();
    let common = format!(
        "ETag: {}\r\nLast-Modified: {}\r\nConnection: close\r\n",
        obj.etag,
        obj.modified.format(HTTP_DATE)
    );
    if head.starts_with("HEAD") {
        return s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nx-amz-storage-class: STANDARD_IA\r\n{common}\r\n").as_bytes()).await;
    }
    if head.starts_with("PUT") {
        srv.copies.lock().unwrap().push(head);
        let xml = "<CopyObjectResult><ETag>\"c\"</ETag></CopyObjectResult>";
        return s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{xml}", xml.len()).as_bytes()).await;
    }
    srv.gets.lock().unwrap().push(head.clone());

    let next = srv.replace_with.lock().unwrap().take();
    if let Some(next) = next {
        s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\n{common}\r\n").as_bytes()).await?;
        s.write_all(&obj.body[..total / 2]).await?;
        s.flush().await?;
        *srv.object.lock().unwrap() = Object { modified: chrono::Utc::now(), ..next };
        // Bytes of the old object keep arriving after the overwrite, as on a slow link.
        tokio::time::sleep(Duration::from_millis(2100)).await;
        s.write_all(&obj.body[total / 2..total / 2 + 64 * 1024]).await?;
        s.flush().await?;
        tokio::time::sleep(Duration::from_millis(200)).await;
        return Ok(());
    }

    let unmodified_ok = header(&head, "if-unmodified-since").is_none_or(|v| {
        let since = chrono::NaiveDateTime::parse_from_str(v, HTTP_DATE).unwrap().and_utc();
        obj.modified.timestamp() <= since.timestamp()
    });
    let match_ok = header(&head, "if-match").is_none_or(|v| v == obj.etag);
    if !unmodified_ok || !match_ok {
        return s.write_all(b"HTTP/1.1 412 Precondition Failed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
    }
    let range = header(&head, "range").filter(|_| !srv.ignore_range).map(|r| {
        let (a, b) = r.trim_start_matches("bytes=").split_once('-').unwrap();
        (a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap_or(total - 1).min(total - 1))
    });
    let (status, extra, body) = match range {
        Some((a, b)) => ("206 Partial Content", format!("Content-Range: bytes {a}-{b}/{total}\r\n"), &obj.body[a..=b]),
        None => ("200 OK", String::new(), &obj.body[..]),
    };
    s.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n{extra}{common}\r\n", body.len()).as_bytes()).await?;
    s.write_all(body).await
}

async fn serve(srv: Arc<Server>) -> Arc<dyn ObjectStore> {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            tokio::spawn(handle(srv.clone(), s));
        }
    });
    let store = S3Store::new(S3Config {
        region: "us-east-1".into(),
        endpoint: Some(format!("http://127.0.0.1:{port}")),
        access_key_id: "test".into(),
        secret_access_key: "test".into(),
        addressing_style: "path".into(),
    });
    Arc::new(store.await.unwrap())
}

async fn download(store: Arc<dyn ObjectStore>, dir: &std::path::Path) -> (TransferStatus, Option<Vec<u8>>, Option<String>) {
    let (db, _td, acct) = common::tmp_db_with_account().await;
    let mgr = TransferManager::new(db, 2);
    let dest = dir.join("out.bin");
    let id = mgr
        .enqueue_download(store, acct, "b".into(), "k".into(), dest.clone(), GetOptions::default(), ProgressSink::noop())
        .await
        .unwrap();
    for _ in 0..300 {
        let t = mgr.get(&id).await.unwrap();
        if matches!(t.status, TransferStatus::Done | TransferStatus::Failed | TransferStatus::Canceled) {
            return (t.status, tokio::fs::read(&dest).await.ok(), t.error);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("download never finished");
}

fn count(v: &[u8], b: u8) -> usize {
    v.iter().filter(|x| **x == b).count()
}

#[tokio::test]
async fn resume_never_mixes_two_versions_of_an_object() {
    const LEN: usize = 2 * 1024 * 1024;
    let v1 = Object { body: Arc::new(vec![b'A'; LEN]), etag: "\"v1\"", modified: chrono::Utc::now() - chrono::Duration::hours(1) };
    let v2 = Object { body: Arc::new(vec![b'B'; LEN]), etag: "\"v2\"", modified: chrono::Utc::now() };
    let srv = Arc::new(Server { replace_with: Mutex::new(Some(v2)), ..Server::new(v1) });
    let store = serve(srv.clone()).await;
    let dir = tempfile::tempdir().unwrap();

    let (status, body, err) = download(store, dir.path()).await;
    assert!(srv.gets.lock().unwrap().len() >= 2, "the first GET must have been cut and retried");
    assert_eq!(status, TransferStatus::Done, "{err:?}");
    let body = body.expect("file written");
    let (a, b) = (count(&body, b'A'), count(&body, b'B'));
    assert!(a == 0 && b == LEN, "Done, but the file mixes versions: {a} bytes of v1, {b} bytes of v2");
    let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left, ["out.bin"], "temp files left behind");
}

#[tokio::test]
async fn cut_download_of_an_unchanged_object_continues_where_it_stopped() {
    const LEN: usize = 2 * 1024 * 1024;
    let body: Vec<u8> = (0..LEN as u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    let obj = Object { body: Arc::new(body.clone()), etag: "\"v1\"", modified: chrono::Utc::now() };
    let srv = Arc::new(Server { replace_with: Mutex::new(Some(obj.clone())), ..Server::new(obj) });
    let store = serve(srv.clone()).await;
    let dir = tempfile::tempdir().unwrap();

    let (status, got, err) = download(store, dir.path()).await;
    assert_eq!(status, TransferStatus::Done, "{err:?}");
    assert!(got.expect("file written") == body, "content differs");
    let gets = srv.gets.lock().unwrap().clone();
    assert_eq!(gets.len(), 2);
    assert_eq!(header(&gets[1], "range"), Some(format!("bytes={}-", LEN / 2 + 64 * 1024).as_str()));
    assert_eq!(header(&gets[1], "if-match"), Some("\"v1\""));
}

#[tokio::test]
async fn large_download_from_a_server_ignoring_range_is_never_corrupt() {
    let want: Vec<u8> = (0..12 * 1024 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    let obj = Object { body: Arc::new(want.clone()), etag: "\"v1\"", modified: chrono::Utc::now() };
    let srv = Arc::new(Server { ignore_range: true, ..Server::new(obj) });
    let store = serve(srv).await;
    let dir = tempfile::tempdir().unwrap();

    let (status, body, _) = download(store, dir.path()).await;
    if status == TransferStatus::Done {
        let got = body.expect("file written");
        assert_eq!(got.len(), want.len(), "Done, but the file has the wrong size");
        assert!(got == want, "Done, but the content differs");
    }
}

/// AWS stores a copy in the bucket's default class unless the request names one.
#[tokio::test]
async fn rename_copy_asks_for_the_source_storage_class() {
    let obj = Object { body: Arc::new(b"x".to_vec()), etag: "\"v1\"", modified: chrono::Utc::now() };
    let srv = Arc::new(Server::new(obj));
    let store = serve(srv.clone()).await;
    store.copy_object("b", "old", "b", "new").await.unwrap();
    let copies = srv.copies.lock().unwrap().clone();
    assert_eq!(copies.len(), 1);
    assert!(header(&copies[0], "x-amz-copy-source").is_some());
    assert_eq!(header(&copies[0], "x-amz-storage-class"), Some("STANDARD_IA"));
}
