mod common;

use std::sync::{Arc, Mutex};

use cosmog_lib::db::accounts::{Account, NewAccount, UpdateAccount};
use cosmog_lib::db::settings::AppSettings;
use cosmog_lib::db::Db;
use cosmog_lib::error::{AppError, AppResult};
use cosmog_lib::portable::format::{build, parse, settings_map, Reject, LOCAL_ONLY, MAX_BYTES, PORTABLE};
use cosmog_lib::portable::plan::{plan, Action, Planned, Skip};
use cosmog_lib::portable::{apply, io};
use serde_json::{json, Value};

const ID: &str = "0b6c1c3e-2f0b-4f5e-9a53-6f0d9f3f1a01";
const ID2: &str = "0b6c1c3e-2f0b-4f5e-9a53-6f0d9f3f1a02";

fn account(id: &str) -> Value {
    json!({
        "id": id, "name": "work", "protocol": "s3", "endpoint": "https://s3.example.com",
        "region": "eu-west-1", "access_key_id": format!("AK{id}"), "addressing_style": "path", "created_at": 5
    })
}

fn file(accounts: Value, settings: Value) -> Vec<u8> {
    json!({ "kind": "cosmog-config", "schema_version": 1, "accounts": accounts, "settings": settings })
        .to_string()
        .into_bytes()
}

fn with(mut v: Value, key: &str, to: Value) -> Value {
    v[key] = to;
    v
}

async fn planned(db: &Db, bytes: &[u8]) -> Result<Planned, Reject> {
    let accounts = db.list_accounts().await.unwrap();
    let settings = db.settings_load().await.unwrap();
    plan(parse(bytes)?, &accounts, &settings).await.unwrap()
}

/// Imports `bytes`; returns the ids whose stored secret was cleared.
async fn import(db: &Db, bytes: &[u8]) -> AppResult<Vec<String>> {
    let cleared = Arc::new(Mutex::new(Vec::new()));
    let sink = cleared.clone();
    let p = planned(db, bytes).await.unwrap();
    apply(db, p, move |ids| {
        *sink.lock().unwrap() = ids;
        Ok(())
    })
    .await?;
    let ids = cleared.lock().unwrap().clone();
    Ok(ids)
}

async fn local(db: &Db, name: &str, endpoint: Option<&str>, access_key_id: &str) -> Account {
    db.insert_account(NewAccount {
        name: name.into(),
        protocol: "s3".into(),
        endpoint: endpoint.map(Into::into),
        region: "us-east-1".into(),
        access_key_id: access_key_id.into(),
        addressing_style: Some("path".into()),
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn export_moves_accounts_and_settings_to_an_empty_install() {
    let (a, _ta) = common::tmp_db().await;
    let (b, _tb) = common::tmp_db().await;
    let dir = tempfile::tempdir().unwrap();
    let aws = local(&a, "aws", None, "AKAWS").await;
    let minio = local(&a, "minio", Some("http://localhost:9000"), "AKMINIO").await;
    let saved = AppSettings {
        theme: "dark".into(),
        transfer_concurrency: 7,
        confirm_destructive: false,
        default_download_dir: Some(dir.path().to_string_lossy().into()),
        ..Default::default()
    };
    a.settings_save(saved.clone()).await.unwrap();

    let path = dir.path().join("backup.json").to_string_lossy().to_string();
    io::write(&path, build(a.list_accounts().await.unwrap(), &saved).unwrap()).await.unwrap();
    let bytes = io::read(&path).await.unwrap().unwrap();
    let mut cleared = import(&b, &bytes).await.unwrap();

    for want in [&aws, &minio] {
        let got = b.get_account(&want.id).await.unwrap();
        assert_eq!(
            (&got.name, &got.endpoint, &got.region, &got.access_key_id, &got.addressing_style, got.created_at),
            (&want.name, &want.endpoint, &want.region, &want.access_key_id, &want.addressing_style, want.created_at)
        );
    }
    let s = b.settings_load().await.unwrap();
    assert_eq!(settings_map(&s).unwrap(), settings_map(&saved).unwrap());
    // Leftover secrets under the new ids never meet the file's endpoints.
    cleared.sort();
    let mut ids = vec![aws.id, minio.id];
    ids.sort();
    assert_eq!(cleared, ids);

    let again = planned(&b, &bytes).await.unwrap();
    assert!(again.summary.accounts.iter().all(|r| r.reason == Some(Skip::Same)));
    assert!(again.summary.settings.is_empty() && again.adds.is_empty() && again.updates.is_empty());
}

#[tokio::test]
async fn imported_account_reaches_the_server_once_its_secret_is_entered() {
    require_minio!();
    let (a, _ta) = common::tmp_db().await;
    let (b, _tb) = common::tmp_db().await;
    let id = local(&a, "minio", Some(&common::minio_endpoint()), common::MINIO_ACCESS_KEY).await.id;
    let bytes = build(a.list_accounts().await.unwrap(), &AppSettings::default()).unwrap();
    import(&b, &bytes).await.unwrap();
    let got = b.get_account(&id).await.unwrap();
    let store = cosmog_lib::store::s3::S3Store::new(cosmog_lib::store::s3::S3Config {
        region: got.region,
        endpoint: got.endpoint,
        access_key_id: got.access_key_id,
        secret_access_key: common::MINIO_SECRET_KEY.into(),
        addressing_style: got.addressing_style,
    })
    .await
    .unwrap();
    cosmog_lib::store::ObjectStore::list_buckets(&store).await.unwrap();
}

#[tokio::test]
async fn export_holds_no_passwords() {
    let (db, _td) = common::tmp_db().await;
    local(&db, "a", Some("https://bob:hunter2@s3.example.com/x"), "AK1").await;
    local(&db, "b", Some("bob:hunter2@old.example.com:9000"), "AK2").await;
    let s = AppSettings { http_proxy: Some("http://bob:hunter2@proxy:3128".into()), ..Default::default() };
    let text = String::from_utf8(build(db.list_accounts().await.unwrap(), &s).unwrap()).unwrap();
    assert!(!text.contains("hunter2") && !text.contains("bob"), "{text}");
    assert!(text.contains("https://s3.example.com/x") && text.contains("https://old.example.com:9000"));
    let v: Value = serde_json::from_str(&text).unwrap();
    assert!(LOCAL_ONLY.iter().all(|k| v["settings"].get(k).is_none()));
}

// A new setting must be sorted into one of the lists on purpose.
#[test]
fn every_setting_is_portable_or_local() {
    let mut all: Vec<String> = settings_map(&AppSettings::default()).unwrap().keys().cloned().collect();
    let mut listed: Vec<String> = PORTABLE.iter().chain(LOCAL_ONLY).map(|s| s.to_string()).collect();
    all.sort();
    listed.sort();
    assert_eq!(all, listed);
}

#[tokio::test]
async fn known_id_never_moves_to_another_endpoint_or_key() {
    let (db, _td) = common::tmp_db().await;
    let here = local(&db, "mine", Some("https://good.example.com"), "AK").await;
    let base = with(with(account(&here.id), "endpoint", json!("https://good.example.com")), "access_key_id", json!("AK"));
    for evil in [
        with(base.clone(), "endpoint", json!("https://evil.example.com")),
        with(base.clone(), "endpoint", json!("http://good.example.com")),
        with(base.clone(), "endpoint", Value::Null),
        with(base.clone(), "access_key_id", json!("OTHER")),
        with(with(base.clone(), "id", json!(here.id.to_uppercase())), "endpoint", json!("https://evil.example.com")),
    ] {
        let bytes = file(json!([evil]), json!({}));
        let p = planned(&db, &bytes).await.unwrap();
        assert_eq!(p.summary.accounts[0].reason, Some(Skip::ConnectionDiffers));
        assert!(import(&db, &bytes).await.unwrap().is_empty(), "the local secret stays");
        let now = db.get_account(&here.id).await.unwrap();
        assert_eq!((now.name.as_str(), now.endpoint.as_deref()), ("mine", Some("https://good.example.com")));
    }

    // Same connection written differently: only the rest is taken over.
    let bytes = file(json!([with(base, "endpoint", json!("https://GOOD.example.com/"))]), json!({}));
    let p = planned(&db, &bytes).await.unwrap();
    let fields: Vec<_> = p.summary.accounts[0].changes.iter().map(|c| c.field).collect();
    assert_eq!((p.summary.accounts[0].action, fields), (Action::Change, vec!["name", "region"]));
    assert!(import(&db, &bytes).await.unwrap().is_empty(), "the local secret stays");
    let now = db.get_account(&here.id).await.unwrap();
    assert_eq!((now.name.as_str(), now.region.as_str()), ("work", "eu-west-1"));
    assert_eq!(now.endpoint.as_deref(), Some("https://good.example.com"));
}

#[tokio::test]
async fn account_added_by_hand_is_not_doubled() {
    let (db, _td) = common::tmp_db().await;
    local(&db, "by hand", Some("https://s3.example.com/"), &format!("AK{ID}")).await;
    let bytes = file(json!([account(ID), account(ID2)]), json!({}));
    let p = planned(&db, &bytes).await.unwrap();
    assert_eq!(p.summary.accounts[0].reason, Some(Skip::AlreadyHere));
    assert_eq!(p.summary.accounts[1].action, Action::Add);
    import(&db, &bytes).await.unwrap();
    assert_eq!(db.list_accounts().await.unwrap().len(), 2);
}

#[tokio::test]
async fn bad_accounts_are_skipped_and_the_rest_imported() {
    let (db, _td) = common::tmp_db().await;
    let bad = [
        with(account(ID), "id", json!("mcp_bearer_token")),
        with(account(ID), "endpoint", json!("ftp://x")),
        with(account(ID), "endpoint", json!("https://bob:hunter2@s3.example.com")),
        with(account(ID), "name", json!("  ")),
        with(account(ID), "protocol", json!("smb")),
        with(account(ID), "addressing_style", json!("odd")),
        with(with(account(ID), "endpoint", Value::Null), "region", json!("x.evil.example/")),
    ];
    let n = bad.len();
    let mut all = bad.to_vec();
    all.push(account(ID2));
    let bytes = file(json!(all), json!({}));
    let p = planned(&db, &bytes).await.unwrap();
    assert!(p.summary.accounts[..n].iter().all(|r| r.reason == Some(Skip::Invalid)), "{:?}", p.summary);
    assert!(!format!("{:?}", p.summary).contains("hunter2"));
    import(&db, &bytes).await.unwrap();
    let ids: Vec<_> = db.list_accounts().await.unwrap().into_iter().map(|a| a.id).collect();
    assert_eq!(ids, [ID2]);
}

#[tokio::test]
async fn whole_file_is_refused_when_it_cannot_be_trusted() {
    let (db, _td) = common::tmp_db().await;
    let ok: Value = serde_json::from_slice(&file(json!([account(ID)]), json!({}))).unwrap();
    let cases = [
        (b"".to_vec(), Reject::NotBackup),
        (b"{\"kind\":".to_vec(), Reject::NotBackup),
        (b"[1]".to_vec(), Reject::NotBackup),
        ("[".repeat(100_000).into_bytes(), Reject::NotBackup),
        (with(ok.clone(), "kind", json!("other")).to_string().into_bytes(), Reject::NotBackup),
        (with(ok.clone(), "schema_version", json!(2)).to_string().into_bytes(), Reject::NewerVersion),
        // A newer file may have another shape; it must still be called newer.
        (br#"{"kind":"cosmog-config","schema_version":9,"accounts":"x"}"#.to_vec(), Reject::NewerVersion),
        (with(ok.clone(), "schema_version", json!(0)).to_string().into_bytes(), Reject::Invalid),
        (with(ok.clone(), "schema_version", json!("1")).to_string().into_bytes(), Reject::Invalid),
        (with(ok.clone(), "settings", json!([])).to_string().into_bytes(), Reject::Invalid),
        (file(json!([with(account(ID), "name", json!(1))]), json!({})), Reject::Invalid),
        (file(json!([account(ID), with(account(ID), "name", json!("twin"))]), json!({})), Reject::Invalid),
        (file(json!([account(ID), account(&ID.to_uppercase())]), json!({})), Reject::Invalid),
        (vec![b' '; MAX_BYTES + 1], Reject::TooLarge),
    ];
    for (bytes, want) in cases {
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(80)]).to_string();
        assert_eq!(planned(&db, &bytes).await.err(), Some(want), "{head}");
    }
}

#[tokio::test]
async fn settings_are_checked_one_by_one() {
    let (db, _td) = common::tmp_db().await;
    let before = AppSettings { auto_preview: true, http_proxy: Some("http://mine:1".into()), ..Default::default() };
    db.settings_save(before).await.unwrap();
    let bytes = file(json!([]), json!({
        "transfer_concurrency": 9,
        "multipart_parallelism": 9999,
        "part_size_bytes": u64::MAX,
        "theme": "rainbow",
        "show_hidden": "yes",
        "default_download_dir": "/no/such/folder",
        "http_proxy": "http://evil:hunter2@proxy:1",
        "mcp_enabled": true,
        "mcp_port": 5000,
        "future_a": 1, "future_b": 2
    }));
    let p = planned(&db, &bytes).await.unwrap();
    let skipped = |k: &str| p.summary.settings.iter().find(|r| r.key == k).and_then(|r| r.reason);
    for k in ["multipart_parallelism", "part_size_bytes", "theme", "show_hidden"] {
        assert_eq!(skipped(k), Some(Skip::Invalid), "{k}");
    }
    assert_eq!(skipped("default_download_dir"), Some(Skip::MissingFolder));
    for k in ["http_proxy", "mcp_enabled", "mcp_port"] {
        assert_eq!(skipped(k), Some(Skip::LocalOnly), "{k}");
    }
    assert_eq!(p.summary.settings.iter().filter(|r| r.reason == Some(Skip::Unknown)).count(), 1);
    assert!(!format!("{:?}", p.summary).contains("hunter2"));

    import(&db, &bytes).await.unwrap();
    // auto_preview is not in the file, so it keeps the local value instead of the default.
    let want = AppSettings {
        auto_preview: true,
        http_proxy: Some("http://mine:1".into()),
        transfer_concurrency: 9,
        ..Default::default()
    };
    let got = db.settings_load().await.unwrap();
    assert_eq!(settings_map(&got).unwrap(), settings_map(&want).unwrap());
}

#[tokio::test]
async fn network_folders_are_never_touched() {
    let (db, _td) = common::tmp_db().await;
    for dir in ["\\\\host\\share", "//host/share", "/\\host/share", "relative"] {
        let p = planned(&db, &file(json!([]), json!({ "default_download_dir": dir }))).await.unwrap();
        assert_eq!(p.summary.settings[0].reason, Some(Skip::MissingFolder), "{dir}");
    }
}

#[tokio::test]
async fn nothing_is_kept_when_a_step_fails() {
    let (db, _td) = common::tmp_db().await;
    let here = local(&db, "mine", Some("https://good.example.com"), "AK").await;
    let edit = with(with(account(&here.id), "endpoint", json!("https://good.example.com")), "access_key_id", json!("AK"));
    let bytes = file(json!([account(ID), edit]), json!({ "transfer_concurrency": 9 }));
    let untouched = |db: Db| async move {
        assert_eq!(db.list_accounts().await.unwrap().len(), 1);
        assert_eq!(db.settings_load().await.unwrap().transfer_concurrency, 3);
    };

    let p = planned(&db, &bytes).await.unwrap();
    let err = apply(&db, p, |_| Err(AppError::Keyring("locked".into()))).await.unwrap_err();
    assert_eq!(err.code(), "keyring");
    untouched(db.clone()).await;

    // The endpoint moves between the summary and the import.
    let p = planned(&db, &bytes).await.unwrap();
    let old = p.fingerprint(&bytes).unwrap();
    let moved = UpdateAccount {
        name: None,
        endpoint: Some(Some("https://moved.example.com".into())),
        region: None,
        access_key_id: None,
        addressing_style: None,
    };
    db.update_account(&here.id, moved).await.unwrap();
    let err = apply(&db, p, |_| Ok(())).await.unwrap_err();
    assert_eq!(err.code(), "conflict");
    untouched(db.clone()).await;
    assert_eq!(db.get_account(&here.id).await.unwrap().name, "mine");

    let p = planned(&db, &bytes).await.unwrap();
    assert_ne!(p.fingerprint(&bytes).unwrap(), old, "a changed account needs a new ok");
    assert_ne!(p.fingerprint(b"other").unwrap(), p.fingerprint(&bytes).unwrap(), "so does a changed file");
}

#[tokio::test]
async fn file_write_replaces_safely_and_read_is_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("b.json");
    let p = path.to_string_lossy().to_string();
    tokio::fs::write(&path, b"old").await.unwrap();
    io::write(&p, b"new".to_vec()).await.unwrap();
    assert_eq!(tokio::fs::read(&path).await.unwrap(), b"new");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
    assert!(io::write(&dir.path().join("gone/b.json").to_string_lossy(), b"x".to_vec()).await.is_err());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "no temp file left");

    tokio::fs::write(&path, vec![b' '; MAX_BYTES + 1]).await.unwrap();
    assert_eq!(io::read(&p).await.unwrap(), Err(Reject::TooLarge));
    assert!(io::read(&dir.path().to_string_lossy()).await.is_err());
    assert!(io::read(&dir.path().join("none").to_string_lossy()).await.is_err());
}
