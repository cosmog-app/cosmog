//! Saved downloads: a killed app, then a resume that fetches the rest and nothing else.

mod common;
#[path = "common/mem_store.rs"]
mod mem_store;

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cosmog_lib::bulk_download::dest::Dest;
use cosmog_lib::bulk_download::jobs::{self, Ctx};
use cosmog_lib::bulk_download::names::LocalRules;
use cosmog_lib::bulk_download::plan::{self, Source};
use cosmog_lib::bulk_download::run::{Outcome, Progress};
use cosmog_lib::bulk_download::OnExisting;
use cosmog_lib::db::bulk_download::{BulkItem, BulkJobRow, PAUSED, RUNNING};
use cosmog_lib::db::transfers::TransferStatus;
use cosmog_lib::db::Db;
use cosmog_lib::error::AppResult;
use cosmog_lib::folder_upload::tree_in_use;
use cosmog_lib::store::ObjectStore;
use cosmog_lib::transfer::{ProgressSink, TransferManager};
use mem_store::MemStore;
use tokio_util::sync::CancellationToken;

const JOB: &str = "job";

/// One life of the app: its tasks die with it, wherever they are.
fn process<T>(f: impl Future<Output = T>) -> T {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap();
    let out = rt.block_on(f);
    rt.shutdown_background();
    // Blocking file calls that were already under way end on their own.
    std::thread::sleep(Duration::from_millis(150));
    out
}

struct App {
    db: Db,
    transfers: TransferManager,
    store: Arc<dyn ObjectStore>,
}

impl App {
    /// Like the app's startup.
    async fn open(dir: &Path, store: Arc<dyn ObjectStore>) -> Self {
        let db = Db::open(&dir.join("test.sqlite")).await.unwrap();
        db.bd_drop_unsaved().await.unwrap();
        db.reap_orphan_transfers().await.unwrap();
        db.bd_purge_discarded().await.unwrap();
        Self { transfers: TransferManager::new(db.clone(), 4), db, store }
    }

    fn ctx(&self) -> Ctx<'_> {
        Ctx { db: &self.db, transfers: &self.transfers, store: self.store.clone(), window: 4 }
    }

    async fn start(&self, acct: &str, bucket: &str, dest: &Path, policy: OnExisting, progress: impl Fn(Progress), cancel: CancellationToken) -> Outcome {
        let rules = LocalRules { windows: false, android: false, ignores_case: false };
        let source = Source::Folder { prefix: "d/".into() };
        let plan = plan::build(self.store.clone(), acct, bucket, source, rules, |_| {}, &CancellationToken::new()).await.unwrap();
        let dest = Dest::open(&dest.to_string_lossy()).await.unwrap();
        jobs::start(self.ctx(), JOB, "d", Arc::new(plan), dest, policy, progress, cancel).await.unwrap()
    }

    async fn resume(&self) -> AppResult<Outcome> {
        jobs::resume(self.ctx(), JOB, |_| {}, CancellationToken::new()).await
    }

    async fn items(&self) -> Vec<BulkItem> {
        self.db.bd_items(JOB, None, 1_000_000).await.unwrap()
    }
}

struct World {
    dir: tempfile::TempDir,
    dest: PathBuf,
    acct: String,
    store: Arc<MemStore>,
}

fn world(objects: &[(String, String)]) -> World {
    let store = MemStore::new();
    for (k, v) in objects {
        store.put_object_bytes_sync(k, v.as_bytes());
    }
    let (dir, acct) = process(async {
        let (_, dir, acct) = common::tmp_db_with_account().await;
        (dir, acct)
    });
    let dest = dir.path().canonicalize().unwrap().join("dest");
    std::fs::create_dir(&dest).unwrap();
    World { dir, dest, acct, store }
}

fn objects(n: usize) -> Vec<(String, String)> {
    (0..n).map(|i| (format!("d/{}/{i:03}", i % 3), format!("remote {i}"))).collect()
}

impl World {
    async fn app(&self) -> App {
        App::open(self.dir.path(), self.store.clone()).await
    }

    /// Accepts the download and kills the app once `n` files are done.
    fn crash_after(&self, n: usize, policy: OnExisting) {
        self.crash(n, policy, false);
    }

    /// `mid_file`: also makes sure that files are in flight at that moment.
    fn crash(&self, n: usize, policy: OnExisting, mid_file: bool) {
        process(async {
            let app = self.app().await;
            let cancel = CancellationToken::new();
            let hit = Arc::new(tokio::sync::Notify::new());
            let h = hit.clone();
            // Progress is only sent now and then, so watch the disk instead.
            let (dest, acct) = (self.dest.clone(), self.acct.clone());
            let before = files(&dest);
            let d = dest.clone();
            tokio::spawn(async move { app.start(&acct, "b", &d, policy, |_| {}, cancel).await });
            tokio::spawn(async move {
                while files(&dest).iter().filter(|(k, v)| before.get(*k) != Some(*v)).count() < n {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
                h.notify_one();
            });
            tokio::time::timeout(Duration::from_secs(20), hit.notified()).await.expect("never got that far");
            if mid_file {
                // Running ones still finish; those that start now hang until the crash.
                let old = std::mem::replace(&mut *self.store.delay.lock().unwrap(), Duration::from_secs(60));
                tokio::time::sleep(old + Duration::from_millis(200)).await;
            }
        });
    }

    /// Accepts the download and pauses it while the first files are in flight.
    async fn paused(&self, policy: OnExisting) -> App {
        let app = self.app().await;
        *self.store.delay.lock().unwrap() = Duration::from_millis(300);
        let cancel = CancellationToken::new();
        let (out, ()) = tokio::join!(app.start(&self.acct, "b", &self.dest, policy, |_| {}, cancel.clone()), async {
            tokio::time::sleep(Duration::from_millis(150)).await;
            assert!(app.db.bd_pause(JOB).await.unwrap());
            cancel.cancel();
        });
        assert!(out.canceled && out.paused, "{out:?}");
        *self.store.delay.lock().unwrap() = Duration::ZERO;
        app
    }

    fn gets_of(&self, key: &str) -> usize {
        self.store.gets.lock().unwrap().iter().filter(|k| *k == key).count()
    }
}

/// Finished files under `root`, by relative path.
fn files(root: &Path) -> BTreeMap<String, String> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, String>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, root, out);
            } else if !p.to_string_lossy().contains(".cosmog-part") {
                let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
                out.insert(rel, std::fs::read_to_string(&p).unwrap_or_default());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn all_names(root: &Path) -> usize {
    std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| if e.path().is_dir() { all_names(&e.path()) } else { 1 }).sum()
}

fn expected(objects: &[(String, String)]) -> BTreeMap<String, String> {
    objects.iter().cloned().collect()
}

#[test]
fn a_crash_midway_then_resume_gives_every_file_and_fetches_none_twice() {
    let objs = objects(60);
    let w = world(&objs);
    w.store.put_object_bytes_sync("d/empty/", b"");
    *w.store.delay.lock().unwrap() = Duration::from_millis(15);
    w.crash_after(20, OnExisting::Skip);

    let at_crash = files(&w.dest);
    assert!(at_crash.len() >= 20 && at_crash.len() < 60, "{}", at_crash.len());
    let gets_at_crash = w.store.gets.lock().unwrap().len();
    *w.store.delay.lock().unwrap() = Duration::ZERO;
    process(async {
        let app = w.app().await;
        let job = app.db.bd_get_job(JOB).await.unwrap();
        assert_eq!((job.state.as_str(), job.files, job.name.as_str()), (RUNNING, 60, "d"));
        let left = app.items().await.len();
        assert!(left < 62 && left >= 60 - at_crash.len(), "finished items go away: {left}");
        let rows = app.transfers.list(Some(TransferStatus::Failed)).await.unwrap();
        assert!(!rows.is_empty(), "the kill left interrupted rows");

        let out = app.resume().await.unwrap();
        assert_eq!((out.progress.done, out.progress.failed, out.progress.skipped), (60, 0, 0), "{out:?}");
        assert_eq!(out.progress.bytes_done, out.progress.bytes);
        assert!(app.db.bd_list_jobs().await.unwrap().is_empty());
        assert!(app.items().await.is_empty());
        let failed = app.transfers.list(Some(TransferStatus::Failed)).await.unwrap();
        assert!(failed.is_empty(), "nothing left to retry by hand: {failed:?}");
    });
    assert_eq!(files(&w.dest), expected(&objs));
    assert!(w.dest.join("d/empty").is_dir());
    assert_eq!(all_names(&w.dest), 60, "no temp files left");
    for k in at_crash.keys() {
        assert!(!w.store.gets.lock().unwrap()[gets_at_crash..].contains(k), "{k} was fetched again");
    }
}

#[test]
fn files_finished_but_not_yet_recorded_are_recognized() {
    let objs = objects(40);
    let w = world(&objs);
    for (k, _) in &objs[..20] {
        let p = w.dest.join(k);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "old").unwrap();
    }
    *w.store.delay.lock().unwrap() = Duration::from_millis(10);
    // Well before the first time that finished files are written to the database.
    w.crash_after(12, OnExisting::Overwrite);
    let finished: Vec<String> = files(&w.dest).into_iter().filter(|(_, v)| v != "old").map(|(k, _)| k).collect();
    let gets_at_crash = w.store.gets.lock().unwrap().len();
    process(async {
        let app = w.app().await;
        let items = app.items().await;
        let unrecorded = finished.iter().filter(|k| items.iter().any(|i| i.key == **k)).count();
        assert!(unrecorded > 0, "the case under test");
        let out = app.resume().await.unwrap();
        assert_eq!((out.progress.done, out.progress.skipped), (40, 0), "{out:?}");
    });
    assert_eq!(files(&w.dest), expected(&objs));
    for k in &finished {
        assert!(!w.store.gets.lock().unwrap()[gets_at_crash..].contains(k), "{k} was fetched again");
    }
}

#[test]
fn overwrite_replaces_only_the_files_seen_when_accepting() {
    let objs = objects(30);
    let w = world(&objs);
    let old = |k: &str| {
        let p = w.dest.join(k);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "old").unwrap();
    };
    // Every second file exists and may be replaced.
    objs.iter().step_by(2).for_each(|(k, _)| old(k));
    *w.store.delay.lock().unwrap() = Duration::from_millis(20);
    w.crash_after(8, OnExisting::Overwrite);

    let now = files(&w.dest);
    let edit = |k: &str| std::fs::write(w.dest.join(k), "mine").unwrap();
    let finished = now.iter().find(|(_, v)| v.starts_with("remote")).unwrap().0.clone();
    let olds: Vec<_> = now.iter().filter(|(_, v)| *v == "old").map(|(k, _)| k.clone()).collect();
    let absent = objs.iter().map(|(k, _)| k.clone()).rfind(|k| !now.contains_key(k)).unwrap();
    // Changed since: one this job wrote, one it was allowed to replace, one that was not there.
    let mine = [finished, olds[olds.len() - 1].clone(), absent];
    mine.iter().for_each(|k| edit(k));
    *w.store.delay.lock().unwrap() = Duration::ZERO;
    process(async {
        let out = w.app().await.resume().await.unwrap();
        assert_eq!(out.progress.failed, 0, "{out:?}");
        assert_eq!(out.progress.done + out.progress.skipped, 30);
    });
    let mut want = expected(&objs);
    for k in &mine {
        want.insert(k.clone(), "mine".into());
    }
    assert_eq!(files(&w.dest), want);
}

#[test]
fn skipped_files_stay_through_a_crash_even_one_that_appears_during_its_download() {
    let objs = objects(12);
    let w = world(&objs);
    std::fs::create_dir_all(w.dest.join("d/2")).unwrap();
    std::fs::write(w.dest.join("d/2/011"), "mine").unwrap();
    *w.store.delay.lock().unwrap() = Duration::from_millis(30);
    w.crash_after(4, OnExisting::Skip);
    let open = objs.iter().map(|(k, _)| k).find(|k| !w.dest.join(k).exists()).unwrap().clone();
    *w.store.delay.lock().unwrap() = Duration::from_millis(400);
    process(async {
        let app = w.app().await;
        let (out, ()) = tokio::join!(app.resume(), async {
            // Its download is on the way by now.
            while !w.dest.join(format!("{open}.cosmog-part")).exists() && w.store.gets_open.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            std::fs::write(w.dest.join(&open), "just now").unwrap();
        });
        let out = out.unwrap();
        assert_eq!((out.progress.done, out.progress.skipped, out.progress.failed), (10, 2, 0), "{out:?}");
        let open_rows = app.transfers.list(None).await.unwrap().into_iter().filter(|t| t.status != TransferStatus::Done).count();
        assert_eq!(open_rows, 0, "no row offers to replace a kept file");
    });
    let mut want = expected(&objs);
    want.insert("d/2/011".into(), "mine".into());
    want.insert(open, "just now".into());
    assert_eq!(files(&w.dest), want);
    assert_eq!(all_names(&w.dest), 12);
}

#[test]
fn changed_and_vanished_objects_are_named_and_the_job_stays() {
    let objs = objects(6);
    let w = world(&objs);
    process(async {
        let app = w.paused(OnExisting::Skip).await;
        assert!(app.transfers.list(None).await.unwrap().is_empty(), "nothing in Transfers competes with the paused job");
        w.store.put_object_bytes_sync("d/0/000", b"newer");
        w.store.objects.lock().unwrap().remove("d/1/001");

        let out = app.resume().await.unwrap();
        assert_eq!((out.progress.done, out.progress.failed), (4, 2), "{out:?}");
        assert!(!w.dest.join("d/0/000").exists(), "the user did not accept this version");
        let job = app.db.bd_get_job(JOB).await.unwrap();
        assert_eq!((job.state.as_str(), job.done, job.failed), (PAUSED, 4, 2));
        assert!(job.error.unwrap().contains("changed in the bucket"));

        // Told once, resuming takes the new version; the vanished one still fails.
        let out = app.resume().await.unwrap();
        assert_eq!((out.progress.done, out.progress.failed), (5, 1), "{out:?}");
        assert_eq!(files(&w.dest)["d/0/000"], "newer");
        assert!(app.db.bd_get_job(JOB).await.unwrap().error.unwrap().contains("object_not_found"));
        assert_eq!(app.transfers.list(Some(TransferStatus::Failed)).await.unwrap().len(), 1, "older rows of the same file are gone");

        app.db.bd_delete_job(JOB).await.unwrap();
        assert!(app.items().await.is_empty() && app.db.bd_list_jobs().await.unwrap().is_empty());
        assert_eq!(files(&w.dest).len(), 5, "discarding keeps the files");
    });
}

#[test]
fn a_missing_destination_or_bucket_refuses_and_keeps_the_job() {
    let objs = objects(6);
    let w = world(&objs);
    process(async {
        let app = w.paused(OnExisting::Skip).await;
        let away = w.dir.path().join("unplugged");
        std::fs::rename(&w.dest, &away).unwrap();
        let e = app.resume().await.unwrap_err();
        assert_eq!(e.code(), "folder_source_unavailable");
        assert!(!w.dest.exists(), "not created again");
        let job = app.db.bd_get_job(JOB).await.unwrap();
        assert_eq!((job.state.as_str(), job.error), (PAUSED, Some(e.to_wire_string())));

        // A link in its place leads somewhere the user did not choose.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&away, &w.dest).unwrap();
            assert_eq!(app.resume().await.unwrap_err().code(), "folder_source_unavailable");
            std::fs::remove_file(&w.dest).unwrap();
        }
        std::fs::rename(&away, &w.dest).unwrap();

        // The empty folder an unmounted drive leaves behind.
        #[cfg(unix)]
        {
            let set = |mount: Option<String>| {
                let conn = app.db.conn.clone();
                async move { conn.call(move |c| Ok::<_, tokio_rusqlite::Error>(c.execute("UPDATE bulk_download_jobs SET mount = ?1", [mount])?)).await.unwrap() }
            };
            let real = app.db.bd_get_job(JOB).await.unwrap().mount;
            set(Some(w.dest.to_string_lossy().into_owned())).await;
            assert_eq!(app.resume().await.unwrap_err().code(), "folder_source_unavailable");
            set(real).await;
        }

        *w.store.fail.lock().unwrap() = Some("network_unreachable");
        assert_eq!(app.resume().await.unwrap_err().code(), "network_unreachable");
        assert!(app.transfers.list(None).await.unwrap().is_empty(), "one error, not one per file");
        *w.store.fail.lock().unwrap() = None;

        // Deleting the account must not take the job along: the user still has to be told.
        app.db.delete_account(&w.acct).await.unwrap();
        assert_eq!(app.db.bd_list_jobs().await.unwrap().len(), 1);
        assert_eq!(app.items().await.len(), 6);
    });
}

#[test]
fn a_job_that_gives_up_can_go_on_later() {
    let objs = objects(60);
    let w = world(&objs);
    process(async {
        let app = w.paused(OnExisting::Skip).await;
        // Archived does not count towards giving up, anything else does.
        *w.store.fail_gets.lock().unwrap() = Some("access_denied");
        let out = app.resume().await.unwrap();
        assert!(out.stopped.is_some() && out.progress.done == 0, "{out:?}");
        assert_eq!(app.items().await.len(), 60);
        *w.store.fail_gets.lock().unwrap() = None;
        let out = app.resume().await.unwrap();
        assert_eq!((out.progress.done, out.progress.failed), (60, 0));
        assert!(app.transfers.list(Some(TransferStatus::Failed)).await.unwrap().is_empty());
    });
    assert_eq!(files(&w.dest), expected(&objs));
}

#[test]
fn a_file_retried_by_hand_is_not_fetched_by_the_job_too() {
    let objs = objects(20);
    let w = world(&objs);
    *w.store.delay.lock().unwrap() = Duration::from_millis(30);
    w.crash(4, OnExisting::Skip, true);
    *w.store.delay.lock().unwrap() = Duration::from_millis(500);
    process(async {
        let app = w.app().await;
        let rows = app.transfers.list(Some(TransferStatus::Failed)).await.unwrap();
        let row = rows.iter().find(|r| !w.dest.join(&r.key).exists()).expect("an interrupted file").clone();
        let before = w.gets_of(&row.key);
        app.transfers.retry(app.store.clone(), &row.id, ProgressSink::noop()).await.unwrap();
        let out = app.resume().await.unwrap();
        assert_eq!((out.progress.files, out.progress.done, out.progress.failed), (19, 19, 0), "{out:?}");
        for _ in 0..100 {
            if w.dest.join(&row.key).exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(w.gets_of(&row.key) - before, 1, "{}", row.key);
    });
    assert_eq!(files(&w.dest), expected(&objs));
}

fn job_row(id: &str, root: &str) -> BulkJobRow {
    BulkJobRow {
        id: id.into(),
        account_id: "a".into(),
        bucket: "b".into(),
        name: "d".into(),
        root: root.into(),
        mount: None,
        on_existing: "skip".into(),
        state: String::new(),
        files: 1,
        bytes: 1,
        done: 0,
        skipped: 0,
        failed: 0,
        bytes_done: 0,
        error: None,
        created_at: 1,
    }
}

#[tokio::test]
async fn a_saved_job_holds_its_android_folder_until_discarded() {
    let (db, _dir) = common::tmp_db().await;
    let tree = "content://com.android.externalstorage.documents/tree/primary%3APics";
    db.bd_insert_job(job_row("j", tree)).await.unwrap();
    assert!(tree_in_use(&db, tree).await.unwrap(), "also while it is being saved");
    for state in [RUNNING, PAUSED] {
        db.bd_set_state("j", state, None).await.unwrap();
        assert!(tree_in_use(&db, tree).await.unwrap(), "{state}");
    }
    assert!(!tree_in_use(&db, "content://com.android.externalstorage.documents/tree/primary%3AOther").await.unwrap());
    db.bd_delete_job("j").await.unwrap();
    assert!(!tree_in_use(&db, tree).await.unwrap());
}

#[tokio::test]
async fn a_job_cut_off_while_being_saved_is_dropped_at_startup() {
    let (db, _dir) = common::tmp_db().await;
    let items = |n: usize| (0..n).map(|i| BulkItem { key: format!("k{i}"), rel: format!("k{i}"), ..Default::default() }).collect::<Vec<_>>();
    db.bd_insert_job(job_row("half", "/x")).await.unwrap();
    db.bd_insert_items("half", items(12_000)).await.unwrap();
    db.bd_insert_job(job_row("whole", "/y")).await.unwrap();
    db.bd_insert_items("whole", items(3)).await.unwrap();
    db.bd_set_state("whole", RUNNING, None).await.unwrap();
    assert_eq!(db.bd_list_jobs().await.unwrap().len(), 1, "a half-saved job is not offered");

    db.bd_drop_unsaved().await.unwrap();
    db.bd_purge_discarded().await.unwrap();
    assert!(db.bd_items("half", None, 10).await.unwrap().is_empty());
    assert_eq!(db.bd_roots().await.unwrap(), ["/y"]);
    assert_eq!(db.bd_items("whole", None, 10).await.unwrap().len(), 3);
}

#[test]
fn canceling_forgets_the_job() {
    let w = world(&objects(6));
    process(async {
        let app = w.app().await;
        *w.store.delay.lock().unwrap() = Duration::from_millis(300);
        let cancel = CancellationToken::new();
        let (out, ()) = tokio::join!(app.start(&w.acct, "b", &w.dest, OnExisting::Skip, |_| {}, cancel.clone()), async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            cancel.cancel();
        });
        assert!(out.canceled && !out.paused);
        assert!(app.db.bd_list_jobs().await.unwrap().is_empty() && app.items().await.is_empty());
    });
}

/// Real listing ETags and GETs, with one object large enough to be cut off midway.
#[test]
#[serial_test::serial]
fn minio_crash_and_resume() {
    let up = process(common::minio_available());
    if !up {
        assert!(std::env::var("REQUIRE_MINIO").is_err(), "MinIO required but not reachable");
        eprintln!("skipping: MinIO not reachable");
        return;
    }
    let body = |i: usize| vec![i as u8; if i == 7 { 24 * 1024 * 1024 } else { 2000 + i }];
    let key = |i: usize| format!("d/{}/{i:03} +é.bin", i % 5);
    let (dir, acct, bucket) = process(async {
        let (_, dir, acct) = common::tmp_db_with_account().await;
        let store = common::make_store().await;
        let bucket = common::create_test_bucket(&store, "cosmog-bdresume").await;
        for i in 0..400 {
            store.put_object_bytes(&bucket, &key(i), "text/plain", body(i), Default::default()).await.unwrap();
        }
        (dir, acct, bucket)
    });
    let dest = dir.path().canonicalize().unwrap().join("dest");
    std::fs::create_dir(&dest).unwrap();
    process(async {
        let app = App::open(dir.path(), common::make_store().await).await;
        let (d, b) = (dest.clone(), bucket.clone());
        tokio::spawn(async move { app.start(&acct, &b, &d, OnExisting::Skip, |_| {}, CancellationToken::new()).await });
        while all_names(&dest) < 60 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    });
    let done_before = (0..400).filter(|i| dest.join(key(*i)).exists()).count();
    assert!(done_before < 400, "too fast to be cut off");
    let written: Vec<_> = (0..400).map(|i| std::fs::metadata(dest.join(key(i))).and_then(|m| m.modified()).ok()).collect();
    process(async {
        let app = App::open(dir.path(), common::make_store().await).await;
        let out = app.resume().await.unwrap();
        assert_eq!((out.progress.done, out.progress.failed, out.progress.skipped), (400, 0, 0), "{out:?}");
        assert!(app.db.bd_list_jobs().await.unwrap().is_empty());
        common::cleanup_bucket(&app.store, &bucket).await;
    });
    for i in 0..400 {
        let p = dest.join(key(i));
        assert!(std::fs::read(&p).unwrap() == body(i), "{} differs", key(i));
        if let Some(t) = written[i] {
            assert_eq!(std::fs::metadata(&p).unwrap().modified().unwrap(), t, "{} was written again", key(i));
        }
    }
    assert_eq!(all_names(&dest), 400);
}
