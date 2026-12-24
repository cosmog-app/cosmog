//! Unfinished uploads against a local server that pages like AWS documents it: at most `page`
//! uploads per answer, sorted by key then upload id, continued with key-marker + upload-id-marker.
//! MinIO never pages a whole-bucket listing, so it cannot prove any of this.

mod common;

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use cosmog_lib::store::s3::{S3Config, S3Store};
use cosmog_lib::store::ObjectStore;
use cosmog_lib::unfinished_uploads::{self as uploads, InUse, UploadRef};
use tokio_util::sync::CancellationToken;

const OLD: &str = "2020-01-01T00:00:00.000Z";
const NEW: &str = "2020-03-01T00:00:00.000Z";
/// 2020-02-01, between the two.
const CUTOFF: i64 = 1_580_515_200;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Aws,
    /// Like MinIO with an exact-key prefix: NextKeyMarker stays empty.
    NoKeyMarker,
    /// Says there is more, but always sends the first page.
    Repeats,
    NotImplemented,
}

struct Fake {
    mode: Mode,
    page: usize,
    /// (key, upload id) -> Initiated.
    open: Mutex<std::collections::BTreeMap<(String, String), Option<&'static str>>>,
    lists: Mutex<usize>,
    /// Keys whose abort is refused; "*" refuses all.
    deny: Vec<&'static str>,
    aborts: Mutex<usize>,
    abort_delay: Duration,
    /// Holds UploadPartCopy until notified.
    copy_gate: tokio::sync::Semaphore,
}

impl Fake {
    fn new(mode: Mode, page: usize) -> Self {
        Self {
            mode,
            page,
            open: Default::default(),
            lists: Default::default(),
            deny: vec![],
            aborts: Default::default(),
            abort_delay: Duration::ZERO,
            copy_gate: tokio::sync::Semaphore::new(0),
        }
    }
    fn add(&self, key: &str, id: &str, at: Option<&'static str>) {
        self.open.lock().unwrap().insert((key.into(), id.into()), at);
    }
    fn left(&self) -> BTreeSet<(String, String)> {
        self.open.lock().unwrap().keys().cloned().collect()
    }

    fn list(&self, q: &HashMap<String, String>) -> String {
        *self.lists.lock().unwrap() += 1;
        let marker = q.get("key-marker").filter(|_| self.mode != Mode::Repeats);
        // As AWS: an upload-id-marker without a key-marker is ignored.
        let id_marker = marker.and(q.get("upload-id-marker"));
        let open = self.open.lock().unwrap();
        let mut rest = open.iter().filter(|((k, id), _)| match (marker, id_marker) {
            (None, _) => true,
            (Some(m), None) => k > m,
            (Some(m), Some(i)) => k > m || (k == m && id > i),
        });
        let page: Vec<_> = rest.by_ref().take(self.page).collect();
        let more = rest.next().is_some();
        let mut x = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?><ListMultipartUploadsResult>");
        x += &format!("<Bucket>b</Bucket><IsTruncated>{more}</IsTruncated>");
        if more {
            let (k, id) = page.last().unwrap().0;
            let k = if self.mode == Mode::NoKeyMarker { "" } else { k };
            x += &format!("<NextKeyMarker>{k}</NextKeyMarker><NextUploadIdMarker>{id}</NextUploadIdMarker>");
        }
        for ((k, id), at) in page {
            let at = at.map(|a| format!("<Initiated>{a}</Initiated>")).unwrap_or_default();
            x += &format!("<Upload><Key>{k}</Key><UploadId>{id}</UploadId>{at}</Upload>");
        }
        x + "</ListMultipartUploadsResult>"
    }
}

fn error(status: StatusCode, code: &str) -> Response {
    (status, format!("<?xml version=\"1.0\"?><Error><Code>{code}</Code><Message>no</Message></Error>")).into_response()
}

async fn handle(
    State(f): State<Arc<Fake>>, method: Method, uri: Uri, Query(q): Query<HashMap<String, String>>, headers: HeaderMap,
) -> Response {
    let key = uri.path().trim_start_matches("/b").trim_start_matches('/').to_string();
    if f.mode == Mode::NotImplemented {
        return error(StatusCode::NOT_IMPLEMENTED, "NotImplemented");
    }
    if method == Method::HEAD {
        // Over the 5 GiB CopyObject limit, so a copy has to be multipart.
        return Response::builder().header("content-length", 6u64 << 30).header("etag", "\"src\"").body(axum::body::Body::empty()).unwrap();
    }
    if method == Method::GET && q.contains_key("uploads") {
        return f.list(&q).into_response();
    }
    if method == Method::POST && q.contains_key("uploads") {
        f.add(&key, "copy-id", Some(OLD));
        return "<InitiateMultipartUploadResult><UploadId>copy-id</UploadId></InitiateMultipartUploadResult>".into_response();
    }
    let id = q.get("uploadId").cloned().unwrap_or_default();
    if method == Method::PUT && headers.contains_key("x-amz-copy-source") {
        f.copy_gate.acquire().await.unwrap().forget();
        return "<CopyPartResult><ETag>\"p\"</ETag></CopyPartResult>".into_response();
    }
    if method == Method::POST {
        f.open.lock().unwrap().remove(&(key, id));
        return "<CompleteMultipartUploadResult><ETag>\"done\"</ETag></CompleteMultipartUploadResult>".into_response();
    }
    if method == Method::DELETE {
        *f.aborts.lock().unwrap() += 1;
        tokio::time::sleep(f.abort_delay).await;
        if f.deny.iter().any(|d| *d == "*" || *d == key) {
            return error(StatusCode::FORBIDDEN, "AccessDenied");
        }
        return match f.open.lock().unwrap().remove(&(key, id)) {
            Some(_) => StatusCode::NO_CONTENT.into_response(),
            None => error(StatusCode::NOT_FOUND, "NoSuchUpload"),
        };
    }
    error(StatusCode::NOT_FOUND, "NoSuchKey")
}

async fn serve(f: Fake) -> (Arc<Fake>, Arc<dyn ObjectStore>) {
    let f = Arc::new(f);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", l.local_addr().unwrap());
    let app = axum::Router::new().fallback(handle).with_state(f.clone());
    tokio::spawn(async move { axum::serve(l, app).await });
    let store = S3Store::new(S3Config {
        region: "us-east-1".into(),
        endpoint: Some(endpoint),
        access_key_id: "test".into(),
        secret_access_key: "test".into(),
        addressing_style: "path".into(),
    });
    (f, Arc::new(store.await.unwrap()))
}

/// Page ends fall inside "same", whose uploads differ only by id.
fn fill(f: &Fake) -> BTreeSet<(String, String)> {
    f.add("a", "a1", Some(OLD));
    for i in 0..7 {
        f.add("same", &format!("s{i}"), Some(OLD));
    }
    f.add("young", "y1", Some(NEW));
    f.add("z", "z1", Some(OLD));
    f.add("zz-no-date", "n1", None);
    f.left()
}

async fn walk(db: &cosmog_lib::db::Db, store: &Arc<dyn ObjectStore>) -> Vec<(String, String)> {
    let (mut out, mut from) = (vec![], None);
    loop {
        let p = uploads::list_page(db, store, "b", from).await.unwrap();
        out.extend(p.uploads.into_iter().map(|u| (u.upload.key, u.upload.upload_id)));
        from = p.continuation;
        if from.is_none() {
            return out;
        }
    }
}

#[tokio::test]
async fn every_upload_is_listed_once_across_pages() {
    let (db, _d) = common::tmp_db().await;
    for mode in [Mode::Aws, Mode::NoKeyMarker] {
        for page in [1, 2, 3, 100] {
            let f = Fake::new(mode, page);
            let all = fill(&f);
            let (f, store) = serve(f).await;
            let got = walk(&db, &store).await;
            assert_eq!(got.len(), all.len(), "page size {page}: {got:?}");
            assert_eq!(got.into_iter().collect::<BTreeSet<_>>(), all, "page size {page}");
            assert_eq!(*f.lists.lock().unwrap(), all.len().div_ceil(page), "page size {page}");
        }
    }
}

#[tokio::test]
async fn removes_only_old_ones_on_every_page() {
    let (db, _d) = common::tmp_db().await;
    let f = Fake::new(Mode::Aws, 2);
    fill(&f);
    let (f, store) = serve(f).await;
    let cancel = CancellationToken::new();
    let s = uploads::count_stale(&db, &store, "b", CUTOFF, &cancel).await.unwrap();
    assert_eq!((s.count, s.in_use), (9, 0));
    assert_eq!(*f.aborts.lock().unwrap(), 0, "counting removes nothing");

    let seen = Mutex::new(vec![]);
    let r = uploads::remove_stale(&db, &store, "b", CUTOFF, |d, t| seen.lock().unwrap().push((d, t)), &cancel).await.unwrap();
    assert_eq!((r.removed, r.failed, r.in_use, r.canceled), (9, 0, 0, false));
    let left: Vec<_> = f.left().into_iter().map(|(k, _)| k).collect();
    assert_eq!(left, ["young", "zz-no-date"], "too young, and unknown age, both stay");
    assert_eq!(seen.into_inner().unwrap(), (0..=9).map(|d| (d, 9)).collect::<Vec<_>>());
}

#[tokio::test]
async fn a_provider_that_repeats_a_page_is_an_error_and_nothing_is_removed() {
    let (db, _d) = common::tmp_db().await;
    let f = Fake::new(Mode::Repeats, 2);
    let all = fill(&f);
    let (f, store) = serve(f).await;
    let e = uploads::remove_stale(&db, &store, "b", CUTOFF, |_, _| {}, &CancellationToken::new()).await.unwrap_err();
    assert_eq!(e.code(), "s3", "{e}");
    assert_eq!(f.left(), all);
}

#[tokio::test]
async fn unsupported_listing_has_its_own_code() {
    let (db, _d) = common::tmp_db().await;
    let (_f, store) = serve(Fake::new(Mode::NotImplemented, 2)).await;
    let e = uploads::list_page(&db, &store, "b", None).await.unwrap_err();
    assert_eq!(e.code(), "unsupported", "{e}");
    let size = uploads::sizes(&store, "b", vec![UploadRef { key: "a".into(), upload_id: "a1".into() }]).await;
    assert_eq!(size, [None]);
}

#[tokio::test]
async fn one_refused_upload_does_not_stop_the_rest() {
    let (db, _d) = common::tmp_db().await;
    let mut f = Fake::new(Mode::Aws, 3);
    f.deny = vec!["a"];
    fill(&f);
    let (f, store) = serve(f).await;
    let r = uploads::remove_stale(&db, &store, "b", CUTOFF, |_, _| {}, &CancellationToken::new()).await.unwrap();
    assert_eq!((r.removed, r.failed), (8, 1));
    assert!(r.error.unwrap().contains("access_denied"));
    assert!(f.left().contains(&("a".into(), "a1".into())));
}

#[tokio::test]
async fn gives_up_when_every_abort_is_refused() {
    let (db, _d) = common::tmp_db().await;
    let mut f = Fake::new(Mode::Aws, 50);
    f.deny = vec!["*"];
    for i in 0..200 {
        f.add(&format!("k{i:03}"), "u", Some(OLD));
    }
    let (f, store) = serve(f).await;
    let r = uploads::remove_stale(&db, &store, "b", CUTOFF, |_, _| {}, &CancellationToken::new()).await.unwrap();
    assert_eq!((r.removed, r.failed), (0, 20));
    assert!(*f.aborts.lock().unwrap() < 30, "stopped early");
    assert_eq!(f.left().len(), 200);
}

#[tokio::test]
async fn cancel_stops_and_reports_exactly_what_was_removed() {
    let (db, _d) = common::tmp_db().await;
    let mut f = Fake::new(Mode::Aws, 50);
    f.abort_delay = Duration::from_millis(10);
    for i in 0..200 {
        f.add(&format!("k{i:03}"), "u", Some(OLD));
    }
    let (f, store) = serve(f).await;
    let cancel = CancellationToken::new();
    let stop = |done, _| if done == 5 { cancel.cancel() };
    let r = uploads::remove_stale(&db, &store, "b", CUTOFF, stop, &cancel).await.unwrap();
    assert!(r.canceled);
    assert!((5..20).contains(&r.removed), "{}", r.removed);
    assert_eq!(f.left().len(), 200 - r.removed);
    let r = uploads::remove_stale(&db, &store, "b", CUTOFF, |_, _| {}, &cancel).await.unwrap();
    assert_eq!((r.canceled, r.removed), (true, 0), "canceled while listing");
}

#[tokio::test]
async fn an_upload_that_is_already_gone_counts_as_removed() {
    let (db, _d) = common::tmp_db().await;
    let (_f, store) = serve(Fake::new(Mode::Aws, 5)).await;
    uploads::remove(&db, &store, "b", &UploadRef { key: "a".into(), upload_id: "gone".into() }).await.unwrap();
}

/// A server-side copy over 5 GiB is multipart and has no transfer row.
#[tokio::test]
async fn a_running_server_side_copy_is_never_aborted() {
    let (db, _d) = common::tmp_db().await;
    let (f, store) = serve(Fake::new(Mode::Aws, 5)).await;
    let copying = store.clone();
    let copy = tokio::spawn(async move { copying.copy_object("b", "src", "b", "dst").await });
    while f.left().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let page = uploads::list_page(&db, &store, "b", None).await.unwrap();
    assert_eq!(page.uploads[0].in_use, Some(InUse::Running));
    let up = UploadRef { key: "dst".into(), upload_id: "copy-id".into() };
    assert_eq!(uploads::remove(&db, &store, "b", &up).await.unwrap_err().code(), "conflict");
    let r = uploads::remove_stale(&db, &store, "b", CUTOFF, |_, _| {}, &CancellationToken::new()).await.unwrap();
    assert_eq!((r.removed, r.in_use), (0, 1));
    assert_eq!(*f.aborts.lock().unwrap(), 0);

    f.copy_gate.add_permits(1000);
    copy.await.unwrap().expect("copy completes");
    assert!(f.left().is_empty());

    // The claim ends with the copy.
    f.add("dst", "copy-id", Some(OLD));
    uploads::remove(&db, &store, "b", &up).await.unwrap();
    assert!(f.left().is_empty());
}
