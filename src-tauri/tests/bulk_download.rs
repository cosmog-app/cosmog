//! Folder and multi-file downloads: what the plan offers, and what ends up on disk.

mod common;
#[path = "common/mem_store.rs"]
mod mem_store;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cosmog_lib::bulk_download::dest::Dest;
use cosmog_lib::bulk_download::local::{self, LocalCheck};
use cosmog_lib::bulk_download::names::LocalRules;
use cosmog_lib::bulk_download::plan::{self, Plan, Source};
use cosmog_lib::bulk_download::run::{self, Job, Outcome, Progress};
use cosmog_lib::bulk_download::OnExisting;
use cosmog_lib::db::transfers::{TransferOrigin, TransferStatus};
use cosmog_lib::db::Db;
use cosmog_lib::error::{AppError, AppResult};
use cosmog_lib::folder_upload::tree_in_use;
use cosmog_lib::store::{GetOptions, ObjectStore};
use cosmog_lib::transfer::saf_dest::SafDest;
use cosmog_lib::transfer::{ProgressSink, TransferManager};
use mem_store::MemStore;
use tokio_util::sync::CancellationToken;

const LINUX: LocalRules = LocalRules { windows: false, android: false, ignores_case: false };

fn folder(prefix: &str) -> Source {
    Source::Folder { prefix: prefix.into() }
}

async fn plan_of(store: Arc<dyn ObjectStore>, acct: &str, bucket: &str, source: Source) -> AppResult<Plan> {
    plan::build(store, acct, bucket, source, LINUX, |_| {}, &CancellationToken::new()).await
}

struct Env {
    store: Arc<MemStore>,
    transfers: TransferManager,
    acct: String,
    dest: tempfile::TempDir,
    db: Db,
    _db: tempfile::TempDir,
}

async fn env(objects: &[(&str, &str)]) -> Env {
    let store = MemStore::new();
    for (k, v) in objects {
        store.put_object_bytes_sync(k, v.as_bytes());
    }
    let (db, _db, acct) = common::tmp_db_with_account().await;
    Env { store, transfers: TransferManager::new(db.clone(), 4).with_stage_dir(_db.path().join("stage")), acct, dest: tempfile::tempdir().unwrap(), db, _db }
}

impl Env {
    async fn plan(&self, source: Source) -> Plan {
        plan_of(self.store.clone(), &self.acct, "b", source).await.unwrap()
    }

    async fn run(&self, plan: Plan, on_existing: OnExisting) -> Outcome {
        self.run_with(plan, on_existing, |_| {}, CancellationToken::new()).await
    }

    async fn run_with(&self, plan: Plan, on_existing: OnExisting, progress: impl Fn(Progress), cancel: CancellationToken) -> Outcome {
        let root = local::resolve_root(&self.dest.path().to_string_lossy()).await.unwrap();
        let job = Job { plan: Arc::new(plan), dest: Dest::local(root), on_existing, window: 4 };
        run::run(&self.transfers, self.store.clone(), job, progress, cancel).await
    }

    fn read(&self, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.dest.path().join(rel)).ok()
    }
}

fn write(root: &Path, rel: &str, body: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

#[tokio::test]
async fn a_folder_lands_under_its_own_name_with_its_structure() {
    let e = env(&[("a/photos/1.jpg", "one"), ("a/photos/trip/2.jpg", "two!"), ("a/photos/empty/", ""), ("a/photos2/x", "no")]).await;
    let plan = e.plan(folder("a/photos/")).await;
    assert_eq!((plan.summary.files, plan.summary.bytes, plan.summary.skipped), (2, 7, 0));
    let out = e.run(plan, OnExisting::Skip).await;
    assert_eq!((out.progress.done, out.progress.failed, out.progress.bytes_done), (2, 0, 7));
    assert!(!out.canceled && out.stopped.is_none());
    assert_eq!(e.read("photos/1.jpg").as_deref(), Some("one"));
    assert_eq!(e.read("photos/trip/2.jpg").as_deref(), Some("two!"));
    assert!(e.dest.path().join("photos/empty").is_dir());
    assert!(!e.dest.path().join("photos2").exists());
}

#[tokio::test]
async fn selected_files_land_directly_in_the_destination() {
    let e = env(&[("d/a.txt", "A"), ("d/b.txt", "B"), ("d/c.txt", "C")]).await;
    let plan = e.plan(Source::Files { keys: vec!["d/a.txt".into(), "d/gone.txt".into(), "d/c.txt".into()] }).await;
    assert_eq!((plan.summary.files, plan.summary.skipped_by.get("missing")), (2, Some(&1)));
    e.run(plan, OnExisting::Skip).await;
    assert_eq!((e.read("a.txt").as_deref(), e.read("b.txt"), e.read("c.txt").as_deref()), (Some("A"), None, Some("C")));
}

fn selection(keys: &[&str], prefixes: &[&str]) -> Source {
    let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect();
    Source::Selection { keys: own(keys), prefixes: own(prefixes) }
}

#[tokio::test]
async fn a_mixed_selection_keeps_folder_names_and_puts_files_beside_them() {
    let e = env(&[
        ("d/", ""), ("d/a.txt", "A"), ("d/b.txt", "B"), ("d/photos/1.jpg", "one"), ("d/photos/in/2.jpg", "two"),
        ("d/photos-old/3.jpg", "no"), ("d/empty/", ""), ("d/photosfile", "no"),
    ])
    .await;
    let plan = e.plan(selection(&["d/", "d/a.txt"], &["d/photos/", "d/empty/", "d/gone/"])).await;
    assert_eq!((plan.summary.files, plan.summary.bytes, plan.summary.skipped), (3, 7, 1));
    assert_eq!(plan.summary.skipped_keys[0].key, "d/gone/");
    let out = e.run(plan, OnExisting::Skip).await;
    assert_eq!((out.progress.done, out.progress.failed), (3, 0));
    assert_eq!(e.read("a.txt").as_deref(), Some("A"));
    assert_eq!(e.read("photos/1.jpg").as_deref(), Some("one"));
    assert_eq!(e.read("photos/in/2.jpg").as_deref(), Some("two"));
    let mut top: Vec<_> = std::fs::read_dir(e.dest.path()).unwrap().map(|d| d.unwrap().file_name().into_string().unwrap()).collect();
    top.sort();
    assert_eq!(top, ["a.txt", "empty", "photos"]);
}

#[tokio::test]
async fn picks_that_need_the_same_name_are_reported() {
    let e = env(&[("d/photos", "file"), ("d/photos/1.jpg", "one"), ("d/bare", "file"), ("d/bare/", "")]).await;
    let plan = e.plan(selection(&["d/photos", "d/bare"], &["d/photos/", "d/bare/"])).await;
    assert_eq!((plan.summary.files, plan.summary.skipped_by.get("name_clash")), (1, Some(&2)));
    let skipped: Vec<_> = plan.summary.skipped_keys.iter().map(|s| s.key.as_str()).collect();
    assert_eq!(skipped, ["d/photos", "d/bare"]);

    let e = env(&[("d/A.txt", "1"), ("d/a.txt", "2"), ("d/Pics/x", "3"), ("d/pics/X", "4")]).await;
    let mac = LocalRules { ignores_case: true, ..LINUX };
    let source = selection(&["d/A.txt", "d/a.txt"], &["d/Pics/", "d/pics/"]);
    let plan = plan::build(e.store.clone(), &e.acct, "b", source, mac, |_| {}, &CancellationToken::new()).await.unwrap();
    let kept: Vec<_> = plan.files.iter().map(|f| f.key.as_str()).collect();
    assert_eq!(kept, ["d/A.txt", "d/Pics/x"]);
}

#[tokio::test]
async fn a_selection_needs_picks_and_whole_folder_names() {
    let e = env(&[("photos/1", "1"), ("photos-old/2", "2")]).await;
    for bad in [selection(&[], &[]), selection(&["photos/1"], &["photos"]), selection(&[], &[""])] {
        let err = plan_of(e.store.clone(), &e.acct, "b", bad).await.unwrap_err();
        assert_eq!(err.code(), "invalid_input");
    }
}

#[tokio::test]
#[serial_test::serial]
async fn minio_mixed_selection_leaves_siblings_alone() {
    require_minio!();
    let store = common::make_store().await;
    let (db, _td, acct) = common::tmp_db_with_account().await;
    let bucket = common::create_test_bucket(&store, "cosmog-seldl").await;
    for k in ["photos/1.jpg", "photos/in/2.jpg", "photos-old/3.jpg", "readme.txt"] {
        store.put_object_bytes(&bucket, k, "text/plain", format!("body of {k}").into_bytes(), Default::default()).await.unwrap();
    }
    let source = selection(&["readme.txt"], &["photos/"]);
    let plan = plan_of(store.clone(), &acct, &bucket, source).await.unwrap();
    assert_eq!((plan.summary.files, plan.summary.skipped), (3, 0));
    let dest = tempfile::tempdir().unwrap();
    let root = local::resolve_root(&dest.path().to_string_lossy()).await.unwrap();
    let job = Job { plan: Arc::new(plan), dest: Dest::local(root), on_existing: OnExisting::Skip, window: 4 };
    let out = run::run(&TransferManager::new(db, 4), store.clone(), job, |_| {}, CancellationToken::new()).await;
    assert_eq!((out.progress.done, out.progress.failed), (3, 0), "{out:?}");
    for k in ["photos/1.jpg", "photos/in/2.jpg", "readme.txt"] {
        assert_eq!(std::fs::read_to_string(dest.path().join(k)).unwrap(), format!("body of {k}"));
    }
    assert!(!dest.path().join("photos-old").exists());
    common::cleanup_bucket(&store, &bucket).await;
}

#[tokio::test]
async fn keys_that_escape_the_folder_are_reported_and_never_written() {
    let e = env(&[("d/ok", "1"), ("d/../../evil", "2"), ("d//double", "3"), ("d/..\\win", "4")]).await;
    let plan = e.plan(folder("d/")).await;
    assert_eq!((plan.summary.files, plan.summary.skipped), (1, 3));
    assert_eq!(plan.summary.skipped_by.get("unsafe_path"), Some(&3));
    e.run(plan, OnExisting::Overwrite).await;
    assert_eq!(*e.store.gets.lock().unwrap(), ["d/ok"]);
}

#[cfg(unix)]
#[tokio::test]
async fn a_local_link_out_of_the_destination_is_not_followed() {
    let e = env(&[("d/link/new/x", "1"), ("d/ok", "2")]).await;
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir(e.dest.path().join("d")).unwrap();
    std::os::unix::fs::symlink(outside.path(), e.dest.path().join("d/link")).unwrap();
    let plan = e.plan(folder("d/")).await;
    let out = e.run(plan, OnExisting::Overwrite).await;
    assert_eq!((out.progress.done, out.progress.failed), (1, 1));
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0, "wrote outside the destination");
}

#[tokio::test]
async fn existing_files_are_counted_then_kept_or_replaced_as_chosen() {
    let e = env(&[("d/a", "new"), ("d/b", "new"), ("d/c", "new")]).await;
    write(e.dest.path(), "d/a", "old");
    std::fs::create_dir(e.dest.path().join("d/b")).unwrap();
    let plan = e.plan(folder("d/")).await;
    assert_eq!(local::check(&plan, e.dest.path()), LocalCheck { existing: 1, blocked: 1 });

    let out = e.run(plan, OnExisting::Skip).await;
    assert_eq!((out.progress.done, out.progress.skipped, out.progress.failed), (1, 1, 1));
    assert_eq!((e.read("d/a").as_deref(), e.read("d/c").as_deref()), (Some("old"), Some("new")));

    let out = e.run(e.plan(folder("d/")).await, OnExisting::Overwrite).await;
    assert_eq!((out.progress.done, out.progress.skipped), (2, 0));
    assert_eq!(e.read("d/a").as_deref(), Some("new"));
}

#[tokio::test]
async fn an_incomplete_listing_is_an_error_not_a_short_download() {
    let e = env(&[("d/a", "1")]).await;
    *e.store.truncate_listing.lock().unwrap() = true;
    let err = plan_of(e.store.clone(), &e.acct, "b", folder("d/")).await.unwrap_err();
    assert_eq!(err.code(), "s3");
}

#[tokio::test]
async fn only_a_window_of_files_is_queued_and_a_cancel_stops_the_rest() {
    let keys: Vec<String> = (0..60).map(|i| format!("d/{i:03}")).collect();
    let e = env(&keys.iter().map(|k| (k.as_str(), "x")).collect::<Vec<_>>()).await;
    *e.store.delay.lock().unwrap() = Duration::from_millis(100);
    let cancel = CancellationToken::new();
    let (rows, c) = (Arc::new(Mutex::new(0)), cancel.clone());
    let peak = rows.clone();
    let transfers = e.transfers.clone();
    let watch = tokio::spawn(async move {
        for _ in 0..12 {
            tokio::time::sleep(Duration::from_millis(25)).await;
            let open = transfers.list(None).await.unwrap().iter()
                .filter(|t| matches!(t.status, TransferStatus::Pending | TransferStatus::Active)).count();
            let mut p = peak.lock().unwrap();
            *p = open.max(*p);
        }
        c.cancel();
    });
    let out = e.run_with(e.plan(folder("d/")).await, OnExisting::Skip, |_| {}, cancel).await;
    watch.await.unwrap();
    let most = *rows.lock().unwrap();
    assert!((1..=4).contains(&most), "{most} rows queued at once");
    assert!(out.canceled);
    assert!(out.progress.done > 0 && out.progress.done < 60, "{out:?}");
    assert_eq!(out.progress.failed, 0);
    let on_disk = std::fs::read_dir(e.dest.path().join("d")).unwrap().count();
    assert_eq!(on_disk, out.progress.done, "partial files left behind");
    assert!(e.transfers.list(None).await.unwrap().iter().all(|t| matches!(t.status, TransferStatus::Done | TransferStatus::Canceled)));
}

#[tokio::test]
async fn a_shared_cause_stops_the_job_but_archived_files_do_not() {
    let keys: Vec<String> = (0..100).map(|i| format!("d/{i:03}")).collect();
    let objects: Vec<_> = keys.iter().map(|k| (k.as_str(), "x")).collect();
    let e = env(&objects).await;
    *e.store.fail.lock().unwrap() = Some("access_denied");
    let out = e.run(e.plan(folder("d/")).await, OnExisting::Skip).await;
    assert!(out.stopped.as_deref().unwrap().contains("access_denied"), "{out:?}");
    assert!(out.progress.failed < 30, "kept trying: {out:?}");

    let e = env(&objects).await;
    *e.store.get_archived.lock().unwrap() = keys[..50].to_vec();
    let out = e.run(e.plan(folder("d/")).await, OnExisting::Skip).await;
    assert!(out.stopped.is_none());
    assert_eq!((out.progress.done, out.progress.failed), (50, 50));
    assert!(out.first_error.unwrap().error.contains("archived"));
}

#[tokio::test]
async fn failed_files_stay_retriable_in_the_transfer_list() {
    let keys: Vec<String> = (0..250).map(|i| format!("d/{i:03}")).collect();
    let e = env(&keys.iter().map(|k| (k.as_str(), "x")).collect::<Vec<_>>()).await;
    e.store.get_archived.lock().unwrap().push("d/007".into());
    let out = e.run(e.plan(folder("d/")).await, OnExisting::Skip).await;
    assert_eq!((out.progress.done, out.progress.failed), (249, 1));
    // Finished rows of a big job are dropped; the failed one is what the user needs.
    let rows = e.transfers.list(None).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].key.as_str(), rows[0].status, rows[0].origin), ("d/007", TransferStatus::Failed, TransferOrigin::Bulk));
}

#[tokio::test]
async fn a_plan_can_be_canceled_and_needs_a_real_destination() {
    let e = env(&[("d/a", "1")]).await;
    let cancel = CancellationToken::new();
    cancel.cancel();
    let r = plan::build(e.store.clone(), &e.acct, "b", folder("d/"), LINUX, |_| {}, &cancel).await;
    assert!(matches!(r, Err(AppError::Canceled(_))));

    write(e.dest.path(), "file", "x");
    for bad in ["relative/dir".to_string(), e.dest.path().join("nope").display().to_string(), e.dest.path().join("file").display().to_string()] {
        assert_eq!(local::resolve_root(&bad).await.unwrap_err().code(), "invalid_input", "{bad}");
    }
}

/// Real listing pages, real GETs: more than one page of keys, odd names, byte-exact content.
#[tokio::test]
#[serial_test::serial]
async fn minio_roundtrip_over_several_listing_pages() {
    require_minio!();
    let store = common::make_store().await;
    let (db, _td, acct) = common::tmp_db_with_account().await;
    let bucket = common::create_test_bucket(&store, "cosmog-bulkdl").await;
    let keys: Vec<String> = (0..1100)
        .map(|i| format!("in/set/{}/{i:04}.txt", i % 7))
        .chain(["in/set/日本 語 +%.txt".into(), "in/set/ lead.txt".into()])
        .collect();
    futures::StreamExt::for_each_concurrent(futures::stream::iter(&keys), 32, |k| {
        let (store, bucket) = (store.clone(), bucket.clone());
        async move {
            store.put_object_bytes(&bucket, k, "text/plain", format!("body of {k}").into_bytes(), Default::default()).await.unwrap();
        }
    })
    .await;

    let plan = plan_of(store.clone(), &acct, &bucket, folder("in/set/")).await.unwrap();
    assert_eq!(plan.summary.files, keys.len());
    let dest = tempfile::tempdir().unwrap();
    let root = local::resolve_root(&dest.path().to_string_lossy()).await.unwrap();
    let job = Job { plan: Arc::new(plan), dest: Dest::local(root), on_existing: OnExisting::Skip, window: 16 };
    let out = run::run(&TransferManager::new(db, 8), store.clone(), job, |_| {}, CancellationToken::new()).await;
    assert_eq!((out.progress.done, out.progress.failed), (keys.len(), 0), "{out:?}");
    assert_eq!(out.progress.bytes_done, out.progress.bytes);
    for k in &keys {
        let body = std::fs::read_to_string(dest.path().join(k.strip_prefix("in/").unwrap())).unwrap();
        assert_eq!(body, format!("body of {k}"));
    }
    common::cleanup_bucket(&store, &bucket).await;
}

#[tokio::test]
async fn a_failed_android_file_keeps_its_folder_access_and_can_be_retried() {
    let e = env(&[("a.txt", "1")]).await;
    let tree = "content://com.android.externalstorage.documents/tree/primary%3APics";
    let dest = SafDest { tree_uri: tree.into(), parent_id: "primary:Pics/x".into(), name: "a #1.txt".into() }.to_path();
    let id = e
        .transfers
        .enqueue_bulk_download(e.store.clone(), e.acct.clone(), "b".into(), "a.txt".into(), dest.clone(), GetOptions::default(), ProgressSink::noop())
        .await
        .unwrap();
    // There is no provider here, so the file fails after its download.
    let failed = |id: String| {
        let db = e.db.clone();
        async move {
            for _ in 0..100 {
                let row = db.get_transfer(&id).await.unwrap();
                if row.status == TransferStatus::Failed {
                    return row;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("did not fail");
        }
    };
    failed(id.clone()).await;
    assert!(tree_in_use(&e.db, tree).await.unwrap());
    assert!(!tree_in_use(&e.db, "content://com.android.externalstorage.documents/tree/primary%3AOther").await.unwrap());

    let again = TransferManager::retry(&e.transfers, e.store.clone(), &id, ProgressSink::noop()).await.unwrap();
    assert_eq!(failed(again.clone()).await.local_path, dest.to_string_lossy());
    let left = std::fs::read_dir(e._db.path().join("stage")).unwrap().count();
    assert_eq!(left, 0, "the cached copy is removed");
    for i in [id, again] {
        e.transfers.delete_one(&i).await.unwrap();
    }
    assert!(!tree_in_use(&e.db, tree).await.unwrap(), "nothing left to retry");
}
