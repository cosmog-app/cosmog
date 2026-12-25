//! Move and copy against MinIO: what the plan offers, what ends up where, and that a source is
//! never lost when a file fails, changes, is skipped or is canceled.

mod common;
#[path = "common/hook_store.rs"]
mod hook_store;
#[path = "common/mem_store.rs"]
mod mem_store;
#[path = "common/tag_proxy.rs"]
mod tag_proxy;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cosmog_lib::bulk_download::run::Outcome;
use cosmog_lib::bulk_download::OnExisting;
use cosmog_lib::crypto;
use cosmog_lib::db::Db;
use cosmog_lib::error::{AppError, AppResult};
use cosmog_lib::move_copy::item::Env;
use cosmog_lib::move_copy::plan::{self, Encryption, Plan, Request, Side};
use cosmog_lib::move_copy::{run, BucketRef, Op, Source};
use cosmog_lib::store::lost_tags;
use cosmog_lib::store::s3::{S3Config, S3Store};
use cosmog_lib::store::{ObjectStore, ObjectTag, PutOptions};
use cosmog_lib::transfer::TransferCtx;
use cosmog_lib::unfinished_uploads::{self, UploadRef};
use futures::FutureExt;
use hook_store::{Hook, HookStore};
use tokio_util::sync::CancellationToken;

const MIB: usize = 1024 * 1024;

/// Two buckets of one account, plus a second account that logs in to the same server.
struct T {
    store: Arc<dyn ObjectStore>,
    db: Db,
    dir: tempfile::TempDir,
    acct: String,
    acct2: String,
    a: String,
    b: String,
    cancel: CancellationToken,
}

struct Go<'a> {
    op: Op,
    keys: &'a [&'a str],
    prefixes: &'a [&'a str],
    src: (&'a str, &'a str),
    dst: (&'a str, &'a str, &'a str),
    on_existing: OnExisting,
    identity: Option<&'a str>,
    hook: Option<Hook>,
}

impl T {
    async fn new() -> T {
        let store = common::make_store().await;
        let (db, dir, acct) = common::tmp_db_with_account().await;
        let acct2 = db
            .insert_account(cosmog_lib::db::accounts::NewAccount {
                name: "second".into(),
                protocol: "s3".into(),
                endpoint: Some(common::minio_endpoint()),
                region: common::MINIO_REGION.into(),
                access_key_id: common::MINIO_ACCESS_KEY.into(),
                addressing_style: Some("path".into()),
            })
            .await
            .unwrap()
            .id;
        let a = common::create_test_bucket(&store, "cosmog-move-a").await;
        let b = common::create_test_bucket(&store, "cosmog-move-b").await;
        T { store, db, dir, acct, acct2, a, b, cancel: CancellationToken::new() }
    }

    async fn done(self) {
        for b in [&self.a, &self.b] {
            common::cleanup_bucket(&self.store, b).await;
        }
    }

    async fn put(&self, bucket: &str, key: &str, body: &[u8]) {
        self.store.put_object_bytes(bucket, key, "text/x-test", body.to_vec(), HashMap::new()).await.unwrap();
    }

    async fn get(&self, bucket: &str, key: &str) -> Option<Vec<u8>> {
        match self.store.read_object_full(bucket, key, u64::MAX).await {
            Ok(v) => Some(v),
            Err(e) if e.is_not_found() => None,
            Err(e) => panic!("{key}: {e}"),
        }
    }

    async fn keys(&self, bucket: &str) -> Vec<String> {
        self.store.list_objects(bucket, Default::default()).await.unwrap().objects.into_iter().map(|o| o.key).collect()
    }

    async fn encrypt(&self, acct: &str, bucket: &str) -> (String, String) {
        let (secret, public) = crypto::new_identity();
        self.db.set_encryption_config(acct, bucket, &public).await.unwrap();
        (secret, public)
    }

    async fn put_encrypted(&self, bucket: &str, key: &str, public: &str, body: &[u8]) {
        let data = crypto::encrypt_bytes(&crypto::parse_recipient(public).unwrap(), body).unwrap();
        let mut md: HashMap<String, String> = [("owner".to_string(), "me".to_string())].into();
        cosmog_lib::transfer::encrypt::mark(&mut md, public);
        self.store.put_object_bytes(bucket, key, "text/x-test", data, md).await.unwrap();
    }

    async fn side(&self, acct: &str, bucket: &str, hook: &Option<Arc<HookStore>>) -> Side {
        Side {
            at: BucketRef { account_id: acct.into(), bucket: bucket.into() },
            store: hook.clone().map_or(self.store.clone(), |h| h),
            recipient: self.db.get_encryption_config(acct, bucket).await.unwrap().map(|c| c.recipient),
        }
    }

    async fn plan(&self, go: &Go<'_>) -> AppResult<Plan> {
        let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect();
        plan::build(
            Request {
                op: go.op,
                src: self.side(go.src.0, go.src.1, &None).await,
                source: Source { keys: own(go.keys), prefixes: own(go.prefixes) },
                dst: self.side(go.dst.0, go.dst.1, &None).await,
                dst_prefix: go.dst.2.into(),
                drafts: HashSet::from(["draft.txt".to_string()]),
            },
            |_| {},
            &CancellationToken::new(),
        )
        .await
    }

    async fn run(&self, go: Go<'_>) -> (Outcome, Arc<HookStore>) {
        let plan = self.plan(&go).await.unwrap();
        self.run_plan(&plan, go).await
    }

    async fn run_plan(&self, plan: &Plan, go: Go<'_>) -> (Outcome, Arc<HookStore>) {
        let hook = go.hook.clone().unwrap_or_else(|| Arc::new(|_, _| async { Ok(()) }.boxed()));
        let store = HookStore::new(self.store.clone(), hook);
        let spool = self.dir.path().join("spool");
        let env = Env {
            db: &self.db,
            plan,
            src: self.side(go.src.0, go.src.1, &Some(store.clone())).await,
            dst: self.side(go.dst.0, go.dst.1, &Some(store.clone())).await,
            identity: go.identity.map(|s| crypto::parse_identity(s).unwrap()),
            on_existing: go.on_existing,
            part_size: 5 * MIB as u64,
            spool: spool.clone(),
            cancel: self.cancel.clone(),
        };
        let out = run::run(&env, 4, |_| {}).await;
        let left = std::fs::read_dir(&spool).map(|d| d.count()).unwrap_or(0);
        assert_eq!(left, 0, "parts left on disk");
        (out, store)
    }

    async fn cached(&self, acct: &str, bucket: &str, key: &str) -> bool {
        self.db.cache_get_object(acct, bucket, key).await.unwrap().is_some()
    }
}

fn go<'a>(op: Op, src: (&'a str, &'a str), dst: (&'a str, &'a str, &'a str)) -> Go<'a> {
    Go { op, keys: &[], prefixes: &[], src, dst, on_existing: OnExisting::Skip, identity: None, hook: None }
}

fn counts(o: &Outcome) -> (usize, usize, usize) {
    (o.progress.done, o.progress.failed, o.progress.skipped)
}

fn code(o: &Outcome) -> String {
    let e = &o.first_error.as_ref().expect("an error").error;
    serde_json::from_str::<serde_json::Value>(e).unwrap()["code"].as_str().unwrap().to_string()
}

fn noise(n: usize) -> Vec<u8> {
    let mut x = 7u32;
    (0..n).map(|_| { x = x.wrapping_mul(1664525).wrapping_add(1013904223); (x >> 24) as u8 }).collect()
}

#[tokio::test]
async fn moves_files_and_a_folder_together_and_keeps_the_cache_in_step() {
    require_minio!();
    let t = T::new().await;
    for (k, v) in [("in/one.txt", "1"), ("in/set/a", "aa"), ("in/set/deep/é +%.txt", "bbb"), ("in/set/empty/", ""), ("in/settle", "no")] {
        t.put(&t.a, k, v.as_bytes()).await;
        let m = t.store.head_object(&t.a, k).await.unwrap();
        t.db.cache_upsert_object(&t.acct, &t.a, &m).await.unwrap();
    }
    // The file inside the folder is also listed on its own; it must count once.
    let g = Go { keys: &["in/one.txt", "in/set/a"], prefixes: &["in/set/", "in/set/deep/"], ..go(Op::Move, (&t.acct, &t.a), (&t.acct, &t.b, "to/")) };
    let plan = t.plan(&g).await.unwrap();
    let s = &plan.summary;
    assert_eq!((s.files, s.folders, s.bytes, s.clashes, s.skipped, s.via_computer), (3, 1, 6, 0, 0, false));
    let (out, store) = t.run_plan(&plan, g).await;
    assert_eq!(counts(&out), (3, 0, 0), "{out:?}");
    assert_eq!((out.progress.bytes_done, out.canceled), (6, false));
    assert_eq!(store.count("read"), 0, "one account: the provider copies");
    assert_eq!(t.keys(&t.a).await, ["in/settle"]);
    assert_eq!(t.keys(&t.b).await, ["to/one.txt", "to/set/a", "to/set/deep/é +%.txt", "to/set/empty/"]);
    assert_eq!(t.get(&t.b, "to/set/deep/é +%.txt").await.unwrap(), b"bbb");
    assert!(t.cached(&t.acct, &t.b, "to/set/a").await && !t.cached(&t.acct, &t.a, "in/set/a").await);
    assert!(t.cached(&t.acct, &t.a, "in/settle").await);
    t.done().await;
}

#[tokio::test]
async fn copy_leaves_the_source_and_works_inside_one_bucket() {
    require_minio!();
    let t = T::new().await;
    t.put(&t.a, "x/f", b"body").await;
    let (out, _) = t.run(Go { prefixes: &["x/"], ..go(Op::Copy, (&t.acct, &t.a), (&t.acct, &t.a, "y/")) }).await;
    assert_eq!(counts(&out), (1, 0, 0));
    assert_eq!(t.keys(&t.a).await, ["x/f", "y/x/f"]);
    t.done().await;
}

#[tokio::test]
async fn clashes_are_counted_and_skip_keeps_both_sides() {
    require_minio!();
    let t = T::new().await;
    for k in ["d/a", "d/b", "loose"] {
        t.put(&t.a, k, b"new").await;
    }
    for k in ["to/d/a", "to/loose"] {
        t.put(&t.b, k, b"old").await;
    }
    let g = |on_existing| Go { keys: &["loose"], prefixes: &["d/"], on_existing, ..go(Op::Move, (&t.acct, &t.a), (&t.acct, &t.b, "to/")) };
    let plan = t.plan(&g(OnExisting::Skip)).await.unwrap();
    assert_eq!((plan.summary.clashes, plan.summary.clash_keys.clone()), (2, vec!["to/d/a".into(), "to/loose".into()]));
    let (out, _) = t.run_plan(&plan, g(OnExisting::Skip)).await;
    assert_eq!(counts(&out), (1, 0, 2));
    assert_eq!(t.keys(&t.a).await, ["d/a", "loose"], "a skipped file stays at the source");
    assert_eq!(t.get(&t.b, "to/loose").await.unwrap(), b"old");

    let (out, _) = t.run(g(OnExisting::Overwrite)).await;
    assert_eq!(counts(&out), (2, 0, 0));
    assert!(t.keys(&t.a).await.is_empty());
    assert_eq!(t.get(&t.b, "to/d/a").await.unwrap(), b"new");
    t.done().await;
}

#[tokio::test]
async fn a_file_that_appears_after_the_check_is_not_replaced() {
    require_minio!();
    let t = T::new().await;
    t.put(&t.a, "f", b"mine").await;
    // Lands between the check and the upload, which must be conditional.
    let (store, b) = (t.store.clone(), t.b.clone());
    let hook: Hook = Arc::new(move |step, _| {
        let (store, b) = (store.clone(), b.clone());
        async move {
            if step == "put" {
                store.put_object_bytes(&b, "f", "x/y", b"theirs".to_vec(), HashMap::new()).await?;
            }
            Ok(())
        }
        .boxed()
    });
    let (out, _) = t.run(Go { keys: &["f"], hook: Some(hook), ..go(Op::Move, (&t.acct, &t.a), (&t.acct2, &t.b, "")) }).await;
    assert_eq!(counts(&out), (0, 0, 1), "{out:?}");
    assert_eq!((t.get(&t.a, "f").await.unwrap(), t.get(&t.b, "f").await.unwrap()), (b"mine".to_vec(), b"theirs".to_vec()));
    t.done().await;
}

#[tokio::test]
async fn refuses_a_folder_into_itself_and_the_same_place() {
    require_minio!();
    let t = T::new().await;
    t.put(&t.a, "p/q/f", b"1").await;
    t.put(&t.a, "p/g", b"2").await;
    // Also through a second login to the same bucket, where a move would delete the only copy.
    for acct in [&t.acct, &t.acct2] {
        for (keys, prefixes, to) in [(&[][..], &["p/q/"][..], "p/q/"), (&[], &["p/q/"], "p/q/r/"), (&[], &["p/q/"], "p/"), (&["p/g"], &[], "p/"), (&["p/g"], &["p/q/"], "p/")] {
            let e = t.plan(&Go { keys, prefixes, ..go(Op::Move, (&t.acct, &t.a), (acct, &t.a, to)) }).await.unwrap_err();
            assert_eq!(e.code(), "invalid_input", "{keys:?} {prefixes:?} -> {to}");
        }
        assert!(t.plan(&Go { prefixes: &["p/q/"], ..go(Op::Move, (&t.acct, &t.a), (acct, &t.a, "p/q2/")) }).await.is_ok());
    }
    t.done().await;
}

#[tokio::test]
async fn files_that_would_overwrite_each_other_or_hold_a_draft_are_left_out() {
    require_minio!();
    let t = T::new().await;
    for k in ["a/same", "b/same", "draft.txt", "a/x/a/x/a/f", "a/x/a/f"] {
        t.put(&t.a, k, k.as_bytes()).await;
    }
    let long = format!("{}/", "n".repeat(1020));
    let s = t.plan(&Go { keys: &["a/same", "b/same", "draft.txt", "gone"], ..go(Op::Move, (&t.acct, &t.a), (&t.acct, &t.b, "to/")) }).await.unwrap().summary;
    assert_eq!((s.files, s.skipped), (0, 4));
    assert_eq!(s.skipped_by, [("missing".into(), 1), ("name_clash".into(), 2), ("unsaved_draft".into(), 1)].into());
    let s = t.plan(&Go { keys: &["draft.txt"], ..go(Op::Copy, (&t.acct, &t.a), (&t.acct, &t.b, "to/")) }).await.unwrap().summary;
    assert_eq!(s.files, 1, "a copy leaves the draft where it is");
    let s = t.plan(&Go { keys: &["a/same"], ..go(Op::Copy, (&t.acct, &t.a), (&t.acct, &t.b, &long)) }).await.unwrap().summary;
    assert_eq!(s.skipped_by.get("key_too_long"), Some(&1));

    // a/x/a/x/a/f would land on a/x/a/f, which is itself waiting to be moved.
    let g = Go { prefixes: &["a/x/a/"], on_existing: OnExisting::Overwrite, ..go(Op::Move, (&t.acct, &t.a), (&t.acct, &t.a, "")) };
    let plan = t.plan(&g).await.unwrap();
    assert_eq!((plan.summary.files, plan.summary.skipped_by.get("name_clash")), (1, Some(&1)));
    let (out, _) = t.run_plan(&plan, g).await;
    assert_eq!(counts(&out), (1, 0, 0), "{out:?}");
    assert_eq!(t.get(&t.a, "a/f").await.unwrap(), b"a/x/a/f");
    assert_eq!(t.get(&t.a, "a/x/a/x/a/f").await.unwrap(), b"a/x/a/x/a/f");
    t.done().await;
}

#[tokio::test]
async fn a_folder_marker_picked_as_a_file_is_one_object() {
    require_minio!();
    let t = T::new().await;
    for (k, v) in [("x/d/", ""), ("x/d/inside", "1")] {
        t.put(&t.a, k, v.as_bytes()).await;
    }
    let g = Go { keys: &["x/d/"], ..go(Op::Move, (&t.acct, &t.a), (&t.acct, &t.b, "to/")) };
    let plan = t.plan(&g).await.unwrap();
    assert_eq!((plan.summary.files, plan.summary.folders, plan.summary.skipped), (0, 1, 0));
    let (out, _) = t.run_plan(&plan, g).await;
    assert_eq!(counts(&out), (0, 0, 0), "{out:?}");
    assert_eq!((t.keys(&t.a).await, t.keys(&t.b).await), (vec!["x/d/inside".into()], vec!["to/d/".into()]));
    t.done().await;
}

// In memory: MinIO does not list `photos/1` while an object `photos` exists.
#[tokio::test]
async fn a_file_and_folders_with_look_alike_names_stay_apart() {
    let store = mem_store::MemStore::new();
    for k in ["photos", "photos/1", "photos-old/2"] {
        store.put_object_bytes_sync(k, k.as_bytes());
    }
    let side = |bucket: &str| Side { at: BucketRef { account_id: "a".into(), bucket: bucket.into() }, store: store.clone(), recipient: None };
    let plan = |keys: &[&str], prefixes: &[&str]| {
        let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect();
        let source = Source { keys: own(keys), prefixes: own(prefixes) };
        let req = Request { op: Op::Move, src: side("a"), source, dst: side("b"), dst_prefix: "to/".into(), drafts: HashSet::new() };
        async move { plan::build(req, |_| {}, &CancellationToken::new()).await }
    };
    let targets = |p: Plan| p.items.into_iter().map(|i| i.dst_key).collect::<Vec<_>>();
    assert_eq!(targets(plan(&["photos"], &["photos/"]).await.unwrap()), ["to/photos", "to/photos/1"]);
    assert_eq!(targets(plan(&[], &["photos/"]).await.unwrap()), ["to/photos/1"]);
    assert_eq!(plan(&[], &["photos"]).await.unwrap_err().code(), "invalid_input");
}

#[tokio::test]
async fn another_account_gets_the_same_bytes_type_metadata_and_tags() {
    require_minio!();
    let t = T::new().await;
    let big = noise(12 * MIB + 5);
    let file = t.dir.path().join("big");
    std::fs::write(&file, &big).unwrap();
    let opts = PutOptions {
        content_type: Some("image/x-big".into()),
        cache_control: Some("max-age=5".into()),
        content_encoding: Some("x-enc".into()),
        content_language: Some("de".into()),
        content_disposition: Some("inline".into()),
        user_metadata: [("owner".to_string(), "me".to_string())].into(),
        ..Default::default()
    };
    t.store.put_object(&t.a, "big", file, opts, TransferCtx::new("t")).await.unwrap();
    t.store.put_object_tagging(&t.a, "big", &[ObjectTag { key: "k".into(), value: "v 1".into() }]).await.unwrap();
    t.put(&t.a, "empty", b"").await;

    let g = Go { keys: &["big", "empty"], ..go(Op::Move, (&t.acct, &t.a), (&t.acct2, &t.b, "in/")) };
    let plan = t.plan(&g).await.unwrap();
    assert!(plan.summary.via_computer);
    assert_eq!(plan.summary.encryption, Encryption::None);
    let (out, store) = t.run_plan(&plan, g).await;
    assert_eq!(counts(&out), (2, 0, 0), "{out:?}");
    assert_eq!(store.count("part"), 3, "sent in parts, not as one file");
    assert!(t.keys(&t.a).await.is_empty());
    assert_eq!(t.get(&t.b, "in/big").await.unwrap(), big);
    assert_eq!(t.get(&t.b, "in/empty").await.unwrap(), b"");
    let (_, p) = t.store.head_for_copy(&t.b, "in/big").await.unwrap();
    assert_eq!(p.content_type.as_deref(), Some("image/x-big"));
    assert_eq!(p.cache_control.as_deref(), Some("max-age=5"));
    assert_eq!(p.content_encoding.as_deref(), Some("x-enc"));
    assert_eq!(p.content_language.as_deref(), Some("de"));
    assert_eq!(p.content_disposition.as_deref(), Some("inline"));
    assert_eq!(p.user_metadata, [("owner".to_string(), "me".to_string())].into());
    let tags = t.store.get_object_tagging(&t.b, "in/big").await.unwrap();
    assert_eq!((tags[0].key.as_str(), tags[0].value.as_str()), ("k", "v 1"));
    assert!(t.cached(&t.acct2, &t.b, "in/big").await);
    t.done().await;
}

#[tokio::test]
async fn two_encrypted_buckets_reencrypt_for_the_destination_key() {
    require_minio!();
    let t = T::new().await;
    let (sa, pa) = t.encrypt(&t.acct, &t.a).await;
    let (sb, pb) = t.encrypt(&t.acct, &t.b).await;
    let big = noise(11 * MIB);
    t.put_encrypted(&t.a, "big", &pa, &big).await;
    t.put_encrypted(&t.a, "small", &pa, b"secret").await;
    // From before encryption was turned on: it must not arrive as plaintext either.
    t.put(&t.a, "plain", b"old plain").await;
    t.store.create_folder(&t.a, "dir").await.unwrap();

    let g = Go { keys: &["big", "plain", "small"], prefixes: &["dir/"], identity: Some(&sa), ..go(Op::Move, (&t.acct, &t.a), (&t.acct, &t.b, "")) };
    // "" is the source folder's name in another bucket, so that is fine.
    let plan = t.plan(&g).await.unwrap();
    assert_eq!((plan.summary.encryption, plan.summary.via_computer), (Encryption::Reencrypt, true));
    let (out, _) = t.run_plan(&plan, g).await;
    assert_eq!(counts(&out), (3, 0, 0), "{out:?}");
    assert!(t.keys(&t.a).await.is_empty());
    let id = crypto::parse_identity(&sb).unwrap();
    for (k, want) in [("big", &big[..]), ("small", b"secret"), ("plain", b"old plain")] {
        let raw = t.get(&t.b, k).await.unwrap();
        assert!(crypto::is_age_ciphertext(&raw), "{k}");
        assert_eq!(crypto::decrypt_bytes(&id, &raw).unwrap(), want, "{k}");
        let md = t.store.head_object(&t.b, k).await.unwrap().user_metadata;
        assert_eq!((md["cosmog-encrypted"].as_str(), md["cosmog-recipient"].as_str()), ("1", pb.as_str()));
        assert_eq!(md.get("owner").is_some(), k != "plain");
    }
    assert_eq!(t.get(&t.b, "dir/").await.unwrap(), b"", "a folder marker stays empty");
    t.done().await;
}

#[tokio::test]
async fn leaving_an_encrypted_bucket_decrypts_and_the_summary_says_so() {
    require_minio!();
    let t = T::new().await;
    let (sa, pa) = t.encrypt(&t.acct, &t.a).await;
    t.put_encrypted(&t.a, "f", &pa, b"secret").await;
    t.put(&t.a, "plain", b"p").await;
    let g = |identity| Go { keys: &["f", "plain"], identity, ..go(Op::Move, (&t.acct, &t.a), (&t.acct, &t.b, "")) };
    assert_eq!(t.plan(&g(None)).await.unwrap().summary.encryption, Encryption::Decrypt);

    // Without the key the encrypted file stays; unreadable bytes are never passed on.
    let (out, _) = t.run(g(None)).await;
    assert_eq!((counts(&out), code(&out).as_str()), ((1, 1, 0), "encryption_identity_missing"));
    assert_eq!(t.keys(&t.a).await, ["f"]);
    // Nor with a wrong one.
    let wrong = crypto::new_identity().0;
    let (out, _) = t.run(Go { keys: &["f"], ..g(Some(&wrong)) }).await;
    assert_eq!((counts(&out), code(&out).as_str()), ((0, 1, 0), "decryption_failed"));
    assert_eq!(t.keys(&t.b).await, ["plain"]);

    let (out, _) = t.run(Go { keys: &["f"], ..g(Some(&sa)) }).await;
    assert_eq!(counts(&out), (1, 0, 0));
    assert_eq!(t.get(&t.b, "f").await.unwrap(), b"secret");
    let md = t.store.head_object(&t.b, "f").await.unwrap().user_metadata;
    assert_eq!(md, [("owner".to_string(), "me".to_string())].into(), "no longer marked encrypted");
    t.done().await;
}

#[tokio::test]
async fn inside_one_encrypted_bucket_the_bytes_stay_as_they_are() {
    require_minio!();
    let t = T::new().await;
    let (_, pa) = t.encrypt(&t.acct, &t.a).await;
    t.put_encrypted(&t.a, "f", &pa, b"secret").await;
    let before = t.get(&t.a, "f").await.unwrap();
    let g = Go { keys: &["f"], ..go(Op::Move, (&t.acct, &t.a), (&t.acct, &t.a, "to/")) };
    let plan = t.plan(&g).await.unwrap();
    assert_eq!((plan.summary.encryption, plan.summary.via_computer), (Encryption::None, false));
    assert_eq!(counts(&t.run_plan(&plan, g).await.0), (1, 0, 0));
    assert_eq!(t.get(&t.a, "to/f").await.unwrap(), before);
    assert_eq!(t.store.head_object(&t.a, "to/f").await.unwrap().user_metadata["cosmog-recipient"], pa);
    t.done().await;
}

#[tokio::test]
async fn an_encryption_change_after_the_summary_stops_the_job() {
    require_minio!();
    let t = T::new().await;
    t.put(&t.a, "f", b"1").await;
    t.put(&t.a, "g", b"2").await;
    let g = || Go { keys: &["f", "g"], ..go(Op::Move, (&t.acct, &t.a), (&t.acct, &t.b, "")) };
    let plan = t.plan(&g()).await.unwrap();
    t.encrypt(&t.acct, &t.b).await;
    let (out, _) = t.run_plan(&plan, g()).await;
    assert_eq!(out.progress.done, 0);
    assert!(out.stopped.unwrap().contains("folder_encryption_changed"));
    assert_eq!((t.keys(&t.a).await.len(), t.keys(&t.b).await.len()), (2, 0));
    t.done().await;
}

#[tokio::test]
async fn a_source_that_changes_or_a_copy_that_cannot_be_confirmed_is_kept() {
    require_minio!();
    let t = T::new().await;
    for k in ["edited", "lost", "short"] {
        t.put(&t.a, k, b"first").await;
    }
    let (store, a, b) = (t.store.clone(), t.a.clone(), t.b.clone());
    let hook: Hook = Arc::new(move |step, key| {
        let (store, a, b) = (store.clone(), a.clone(), b.clone());
        async move {
            match (step, key.as_str()) {
                ("copy:done", "edited") => store.put_object_bytes(&a, "edited", "x/y", b"second".to_vec(), HashMap::new()).await,
                ("copy:done", "lost") => store.delete_object(&b, "lost").await,
                ("copy:done", "short") => store.put_object_bytes(&b, "short", "x/y", b"1".to_vec(), HashMap::new()).await,
                _ => Ok(()),
            }
        }
        .boxed()
    });
    let (out, store) = t.run(Go { keys: &["edited", "lost", "short"], hook: Some(hook), ..go(Op::Move, (&t.acct, &t.a), (&t.acct, &t.b, "")) }).await;
    assert_eq!(counts(&out), (0, 3, 0), "{out:?}");
    assert_eq!(store.count("delete"), 0);
    assert_eq!(t.get(&t.a, "edited").await.unwrap(), b"second");
    assert_eq!(t.keys(&t.a).await, ["edited", "lost", "short"]);
    t.done().await;
}

#[tokio::test]
async fn a_source_replaced_while_it_is_read_never_arrives_mixed() {
    require_minio!();
    let t = T::new().await;
    t.put(&t.a, "f", &vec![b'a'; 17 * MIB]).await;
    let (store, a) = (t.store.clone(), t.a.clone());
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hook: Hook = Arc::new(move |step, _| {
        let (store, a, reads) = (store.clone(), a.clone(), reads.clone());
        async move {
            if step == "read" && reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1 {
                store.put_object_bytes(&a, "f", "x/y", vec![b'b'; 17 * MIB], HashMap::new()).await?;
            }
            Ok(())
        }
        .boxed()
    });
    let (out, _) = t.run(Go { keys: &["f"], hook: Some(hook), ..go(Op::Move, (&t.acct, &t.a), (&t.acct2, &t.b, "")) }).await;
    assert_eq!((counts(&out), code(&out).as_str()), ((0, 1, 0), "conflict"));
    assert_eq!((t.keys(&t.a).await.len(), t.keys(&t.b).await.len()), (1, 0));
    assert!(t.store.list_multipart_uploads(&t.b, Some("f"), None).await.unwrap().0.is_empty(), "upload left open");
    t.done().await;
}

#[tokio::test]
async fn a_failed_or_canceled_upload_leaves_the_source_and_no_open_upload() {
    require_minio!();
    let mut t = T::new().await;
    let big = noise(16 * MIB);
    t.put(&t.a, "f", &big).await;
    for cancel in [false, true] {
        t.cancel = CancellationToken::new();
        let (token, sent) = (t.cancel.clone(), Arc::new(std::sync::atomic::AtomicUsize::new(0)));
        let hook: Hook = Arc::new(move |step, _| {
            let hit = step == "part" && sent.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1;
            if hit && cancel {
                token.cancel();
            }
            async move { if hit && !cancel { Err(AppError::AccessDenied("injected".into())) } else { Ok(()) } }.boxed()
        });
        let (out, store) = t.run(Go { keys: &["f"], hook: Some(hook), ..go(Op::Move, (&t.acct, &t.a), (&t.acct2, &t.b, "")) }).await;
        assert_eq!((counts(&out), out.canceled), ((0, usize::from(!cancel), 0), cancel), "{out:?}");
        assert_eq!((store.count("abort"), store.count("complete"), store.count("delete")), (1, 0, 0));
        assert_eq!(out.progress.bytes_done, 0);
        assert_eq!(t.get(&t.a, "f").await.unwrap(), big);
        assert!(t.keys(&t.b).await.is_empty());
        assert!(t.store.list_multipart_uploads(&t.b, Some("f"), None).await.unwrap().0.is_empty());
    }
    t.done().await;
}

#[tokio::test]
async fn a_cancel_leaves_every_file_in_exactly_one_place() {
    require_minio!();
    let t = T::new().await;
    let keys: Vec<String> = (0..40).map(|i| format!("d/{i:02}")).collect();
    for k in &keys {
        t.put(&t.a, k, k.as_bytes()).await;
    }
    let (token, n) = (t.cancel.clone(), Arc::new(std::sync::atomic::AtomicUsize::new(0)));
    let hook: Hook = Arc::new(move |step, _| {
        // While files are being copied, right after one was.
        if step == "copy:done" && n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 9 {
            token.cancel();
        }
        async { Ok(()) }.boxed()
    });
    let (out, _) = t.run(Go { prefixes: &["d/"], hook: Some(hook), ..go(Op::Move, (&t.acct, &t.a), (&t.acct, &t.b, "")) }).await;
    assert!(out.canceled && out.progress.done >= 10 && out.progress.done < 20, "{out:?}");
    let (a, b) = (t.keys(&t.a).await, t.keys(&t.b).await);
    assert_eq!((a.len() + b.len(), b.len()), (40, out.progress.done));
    assert!(a.iter().all(|k| !b.contains(k)));
    t.done().await;
}

#[tokio::test]
async fn a_shared_cause_stops_early_and_a_refused_delete_is_reported() {
    require_minio!();
    let t = T::new().await;
    for i in 0..40 {
        t.put(&t.a, &format!("d/{i:02}"), b"x").await;
    }
    let hook: Hook = Arc::new(|step, _| async move { if step == "delete" { Err(AppError::AccessDenied("no delete".into())) } else { Ok(()) } }.boxed());
    let (out, _) = t.run(Go { prefixes: &["d/"], hook: Some(hook), ..go(Op::Move, (&t.acct, &t.a), (&t.acct, &t.b, "")) }).await;
    assert!(out.stopped.as_deref().unwrap().contains("access_denied"));
    assert!(out.progress.failed >= 20 && out.progress.failed < 30 && out.progress.done == 0, "{out:?}");
    assert_eq!(t.keys(&t.a).await.len(), 40);
    t.done().await;
}

#[tokio::test]
async fn a_versioned_source_keeps_its_history_behind_a_delete_marker() {
    require_minio!();
    let t = T::new().await;
    t.store.put_bucket_versioning(&t.a, true).await.unwrap();
    t.put(&t.a, "f", b"v1").await;
    let (out, _) = t.run(Go { keys: &["f"], ..go(Op::Move, (&t.acct, &t.a), (&t.acct, &t.b, "")) }).await;
    assert_eq!(counts(&out), (1, 0, 0));
    assert_eq!(t.get(&t.b, "f").await.unwrap(), b"v1");
    let (mut versions, _) = t.store.list_object_versions(&t.a, None, None).await.unwrap();
    versions.sort_by_key(|v| !v.is_latest);
    assert_eq!(versions.iter().map(|v| (v.is_latest, v.is_delete_marker)).collect::<Vec<_>>(), [(true, true), (false, false)]);
    for v in versions {
        t.store.delete_object_version(&t.a, "f", v.version_id.as_deref().unwrap()).await.unwrap();
    }
    t.done().await;
}

#[tokio::test]
async fn the_unfinished_uploads_cleanup_leaves_a_running_copy_alone() {
    require_minio!();
    let t = T::new().await;
    let body = vec![7u8; 11 * MIB];
    t.put(&t.a, "big", &body).await;
    let refused = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hook: Hook = {
        let (store, db, b, refused) = (t.store.clone(), t.db.clone(), t.b.clone(), refused.clone());
        Arc::new(move |step, key| {
            let (store, db, b, refused) = (store.clone(), db.clone(), b.clone(), refused.clone());
            async move {
                if step == "part" {
                    for u in store.list_multipart_uploads(&b, Some(&key), None).await?.0 {
                        let up = UploadRef { key: u.key, upload_id: u.upload_id };
                        let r = unfinished_uploads::remove(&db, &store, &b, &up).await;
                        assert!(matches!(r, Err(AppError::Conflict(_))), "{r:?}");
                        refused.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                }
                Ok(())
            }
            .boxed()
        })
    };
    let (out, _) = t
        .run(Go {
            op: Op::Move,
            keys: &["big"],
            prefixes: &[],
            src: (&t.acct, &t.a),
            dst: (&t.acct2, &t.b, ""),
            on_existing: OnExisting::Skip,
            identity: None,
            hook: Some(hook),
        })
        .await;
    assert_eq!((out.progress.done, out.progress.failed), (1, 0), "{out:?}");
    assert!(refused.load(std::sync::atomic::Ordering::SeqCst) > 0, "the upload was never seen");
    assert_eq!(t.get(&t.b, "big").await, Some(body));
    assert_eq!(t.get(&t.a, "big").await, None);
    t.done().await;
}

/// The copy is streamed here, so the app itself has to carry the tags.
#[tokio::test]
#[serial_test::serial]
async fn a_move_that_cannot_read_tags_still_finishes_and_reports_the_file() {
    require_minio!();
    let mut t = T::new().await;
    t.put(&t.a, "k", b"body").await;
    t.store.put_object_tagging(&t.a, "k", &[ObjectTag { key: "env".into(), value: "prod".into() }]).await.unwrap();
    let direct = t.store.clone();
    let store = S3Store::new(S3Config {
        region: common::MINIO_REGION.into(),
        endpoint: Some(tag_proxy::start(&common::minio_endpoint(), tag_proxy::DENIED).await),
        access_key_id: common::MINIO_ACCESS_KEY.into(),
        secret_access_key: common::MINIO_SECRET_KEY.into(),
        addressing_style: "path".into(),
    });
    t.store = Arc::new(store.await.unwrap());

    let mut told = lost_tags::subscribe();
    let (out, _) = t.run(Go { keys: &["k"], ..go(Op::Move, (&t.acct, &t.a), (&t.acct2, &t.b, "in/")) }).await;
    let seen: Vec<_> = std::iter::from_fn(|| told.try_recv().ok()).filter(|l| l.bucket == t.b).map(|l| l.key).collect();
    let moved = (t.get(&t.a, "k").await, t.get(&t.b, "in/k").await);
    t.store = direct;
    t.done().await;
    assert_eq!(counts(&out), (1, 0, 0), "{out:?}");
    assert_eq!(moved, (None, Some(b"body".to_vec())));
    assert_eq!(seen, ["in/k"]);
}
