//! Android side of a crash, on an in-memory tree: what a restart makes of the files it finds.

use std::path::Path;
use std::sync::Mutex;

use super::super::tree::TreeDirs;
use super::*;
use crate::saf::docs::fake::FakeTree;
use crate::saf::docs::save_file_if;

const TREE: &str = "content://com.android.externalstorage.documents/tree/primary%3AT";

struct World {
    db: Db,
    transfers: TransferManager,
    tree: Arc<FakeTree>,
    _dir: tempfile::TempDir,
}

fn dest(tree: &Arc<FakeTree>) -> Dest {
    Dest::Tree { uri: TREE.into(), dirs: Arc::new(Mutex::new(TreeDirs::new(tree.clone()))) }
}

async fn world(tree: FakeTree) -> World {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("t.sqlite")).await.unwrap();
    World { transfers: TransferManager::new(db.clone(), 1), db, tree: Arc::new(tree), _dir: dir }
}

impl World {
    async fn accept(&self, rels: &[&str], policy: OnExisting) -> (Arc<Plan>, Saved) {
        let files = rels.iter().map(|r| PlanFile { key: r.to_string(), rel: r.to_string(), size: 3, etag: None }).collect();
        let plan = Arc::new(Plan { account_id: "a".into(), bucket: "b".into(), files, dirs: vec![], summary: Default::default() });
        let row = BulkJobRow {
            id: "j".into(),
            account_id: "a".into(),
            bucket: "b".into(),
            name: String::new(),
            root: TREE.into(),
            mount: None,
            on_existing: policy.as_str().into(),
            state: String::new(),
            files: rels.len() as i64,
            bytes: 0,
            done: 0,
            skipped: 0,
            failed: 0,
            bytes_done: 0,
            error: None,
            created_at: 0,
        };
        let saved = Saved::create(&self.db, row, &plan, &dest(&self.tree), &CancellationToken::new()).await.unwrap();
        self.db.bd_set_state("j", crate::db::bulk_download::RUNNING, None).await.unwrap();
        (plan, saved)
    }

    /// The worker's last step; the app dies right after it, before the job hears of it.
    async fn save(&self, saved: &Saved, plan: &Plan, i: usize, policy: OnExisting, body: &str) -> (std::io::Result<()>, bool) {
        let (file, kept) = saved.file(i, &plan.files[i], policy);
        let (tree, name, body) = (self.tree.clone(), plan.files[i].rel.clone(), body.to_string());
        let rt = tokio::runtime::Handle::current();
        let r = tokio::task::spawn_blocking(move || {
            let src = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(src.path(), body).unwrap();
            save_file_if(&*tree, "primary:T", &name, src.path(), &|now, new| {
                rt.block_on(file.before_place(now, new)).map_err(std::io::Error::other)
            })
        })
        .await
        .unwrap();
        (r, kept.load(Ordering::SeqCst))
    }

    /// Verdict per file after a restart; None where nothing is there.
    async fn after_restart(&self, policy: OnExisting) -> Vec<(String, Option<Verdict>)> {
        let (plan, saved) = Saved::load(&self.db, &self.transfers, "j").await.unwrap();
        let mut d = dest(&self.tree);
        let mut out = Vec::new();
        for (i, f) in plan.files.iter().enumerate() {
            let (_, state) = d.place(&f.rel).await.unwrap();
            let v = if let local::State::File(now) = state { Some(saved.verdict(i, policy, &now)) } else { None };
            out.push((f.rel.clone(), v));
        }
        out
    }

    fn user_writes(&self, name: &str, body: &str) {
        use crate::saf::docs::DocTree;
        let src = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(src.path(), body).unwrap();
        self.tree.write(&format!("primary:T/{name}"), Path::new(src.path())).unwrap();
    }
}

#[tokio::test]
async fn after_a_kill_each_file_is_told_apart() {
    use OnExisting::Overwrite;
    let w = world(FakeTree::with(&[("b", "old"), ("c", "old"), ("d", "old")], &[])).await;
    let (plan, saved) = w.accept(&["a", "b", "c", "d", "e"], Overwrite).await;
    for i in [0, 1, 3] {
        assert!(w.save(&saved, &plan, i, Overwrite, "new").await.0.is_ok());
    }
    // Same size on purpose: only the time tells.
    w.user_writes("d", "own");
    let got = w.after_restart(Overwrite).await;
    let want = [("a", Some(Verdict::Ours)), ("b", Some(Verdict::Ours)), ("c", Some(Verdict::Replace)), ("d", Some(Verdict::Keep)), ("e", None)];
    assert_eq!(got, want.map(|(k, v)| (k.to_string(), v)));
    assert_eq!(w.tree.files(), ["a=new", "b=new", "c=old", "d=own"]);
}

#[tokio::test]
async fn a_file_edited_while_its_download_runs_is_left_alone() {
    let w = world(FakeTree::with(&[("a", "old")], &[])).await;
    let (plan, saved) = w.accept(&["a", "b"], OnExisting::Overwrite).await;
    w.user_writes("a", "own");
    w.user_writes("b", "own");
    for i in [0, 1] {
        let (r, kept) = w.save(&saved, &plan, i, OnExisting::Overwrite, "new").await;
        assert!(r.is_err() && kept);
    }
    assert_eq!(w.tree.files(), ["a=own", "b=own"], "and no temp file");
}

#[tokio::test]
async fn a_copy_cut_off_under_its_real_name_is_not_taken_for_a_whole_one() {
    let w = world(FakeTree { no_rename: true, ..Default::default() }).await;
    let (plan, saved) = w.accept(&["a", "b"], OnExisting::Skip).await;
    for i in [0, 1] {
        assert!(w.save(&saved, &plan, i, OnExisting::Skip, "new").await.0.is_ok());
    }
    w.user_writes("b", "n");
    let got = w.after_restart(OnExisting::Skip).await;
    assert_eq!(got, [("a".to_string(), Some(Verdict::Ours)), ("b".to_string(), Some(Verdict::Unfinished))]);
}

#[test]
fn without_mtimes_a_restart_replaces_nothing() {
    assert!(may_replace(OnExisting::Overwrite, Some("3:0"), "3:0", false));
    assert!(!may_replace(OnExisting::Overwrite, Some("3:0"), "3:0", true));
    assert!(may_replace(OnExisting::Overwrite, Some("3:9"), "3:9", true));
    assert!(!may_replace(OnExisting::Skip, Some("3:9"), "3:9", false));
}
