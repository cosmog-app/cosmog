//! Document plumbing for document-editor plugins: whole-object reads and conditional writes
//! (decrypting and encrypting for encrypted buckets), plus the local draft store.
//! Drafts live in `<app_data>/plugin_drafts/<plugin>/<hash>.{bin,json}`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::state::AppState;
use crate::store::{ObjectMeta, PutCond};

/// Same as the in-memory editor cap: a document goes through IPC whole.
pub const MAX_DOC_BYTES: usize = 64 * 1024 * 1024;

/// Binary IPC reply: `[u32 LE meta length][meta JSON][bytes]`. Avoids JSON number arrays.
pub fn frame<M: Serialize>(meta: &M, bytes: &[u8]) -> AppResult<Vec<u8>> {
    let m = serde_json::to_vec(meta).map_err(|e| AppError::Internal(e.to_string()))?;
    let mut out = Vec::with_capacity(4 + m.len() + bytes.len());
    out.extend_from_slice(&(m.len() as u32).to_le_bytes());
    out.extend_from_slice(&m);
    out.extend_from_slice(bytes);
    Ok(out)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocMeta {
    pub etag: Option<String>,
    pub content_type: Option<String>,
    pub last_modified: Option<i64>,
}

fn too_big(n: usize) -> AppError {
    AppError::EntityTooLarge(format!("document is {n} bytes, limit is {MAX_DOC_BYTES} bytes"))
}

async fn identity_for(account_id: &str, bucket: &str) -> AppResult<age::x25519::Identity> {
    let (aid, bkt) = (account_id.to_owned(), bucket.to_owned());
    let secret = tokio::task::spawn_blocking(move || crate::secrets::get_enc_identity(&aid, &bkt))
        .await
        .map_err(|e| AppError::Internal(e.to_string()))??
        .ok_or_else(|| AppError::EncryptionIdentityMissing(format!("no identity for bucket '{bucket}'")))?;
    crate::crypto::parse_identity(&secret)
}

async fn decrypt(account_id: &str, bucket: &str, data: Vec<u8>) -> AppResult<Vec<u8>> {
    let identity = identity_for(account_id, bucket).await?;
    tokio::task::spawn_blocking(move || crate::crypto::decrypt_bytes(&identity, &data))
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?
}

/// Whole object as plaintext. The etag is read before the body, so a concurrent change can only
/// cause a false conflict on save, never a lost update.
pub async fn read(state: &AppState, account_id: &str, bucket: &str, key: &str) -> AppResult<(Vec<u8>, ObjectMeta)> {
    let store = state.store_for(account_id).await?;
    let head = store.head_object(bucket, key).await?;
    if head.size.max(0) as usize > MAX_DOC_BYTES {
        return Err(too_big(head.size as usize));
    }
    let data = store.read_object_full(bucket, key, MAX_DOC_BYTES as u64).await?;
    let marked = head.user_metadata.get("cosmog-encrypted").map(String::as_str) == Some("1");
    let age = crate::crypto::is_age_ciphertext(&data);
    // Trust the bytes over metadata: a stripped or forged marker must never hand ciphertext to a plugin.
    if marked && !age {
        return Err(AppError::DecryptionFailed("payload is not in the expected age format".into()));
    }
    let encrypted_bucket = state.db.get_encryption_config(account_id, bucket).await?.is_some();
    let plain = if age && (marked || encrypted_bucket) { decrypt(account_id, bucket, data).await? } else { data };
    Ok((plain, head))
}

/// Writes plaintext (encrypting for encrypted buckets) only if `cond` holds; returns the new etag.
pub async fn write(
    state: &AppState,
    account_id: &str,
    bucket: &str,
    key: &str,
    mime: &str,
    data: Vec<u8>,
    cond: PutCond,
) -> AppResult<Option<String>> {
    if data.len() > MAX_DOC_BYTES {
        return Err(too_big(data.len()));
    }
    let store = state.store_for(account_id).await?;
    let (data, md) = crate::commands::objects::encrypt_for_bucket(state, account_id, bucket, data).await?;
    // Reads cap the stored size, so age's overhead must fit too or the save could never reopen.
    if data.len() > MAX_DOC_BYTES {
        return Err(too_big(data.len()));
    }
    let etag = store.put_object_bytes_if(bucket, key, mime, data, md, cond).await?;
    // Keep the browser listing fresh; a failed refresh only means a stale row until next sync.
    match store.head_object(bucket, key).await {
        Ok(meta) => {
            let _ = state.db.cache_upsert_object(account_id, bucket, &meta).await;
            Ok(etag.or(meta.etag))
        }
        Err(_) => Ok(etag),
    }
}

// ── drafts ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DraftMeta {
    /// Etag of the object the draft was edited from; `None` for a never-saved file.
    pub base_etag: Option<String>,
    pub saved_at: i64,
    /// Body is age ciphertext for the bucket's recipient.
    pub encrypted: bool,
    /// Where the draft belongs, so the browser can mark the file. `None` in drafts from older builds.
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub bucket: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    /// Body file name in the same dir. Each write gets a new one, so the previous draft stays
    /// whole until the new meta lands. `None` means the older fixed `<hash>.bin`.
    #[serde(default)]
    pub body: Option<String>,
}

pub const MAX_DRAFT_SLOT: u8 = 1;

/// Up to `MAX_DRAFT_SLOT + 1` drafts per (plugin, account, bucket, key): slot 1 holds newer edits
/// while the user hasn't decided on slot 0. The file name is a hash, so keys never reach a path.
pub fn draft_paths(root: &Path, plugin_id: &str, account_id: &str, bucket: &str, key: &str, slot: u8) -> (PathBuf, PathBuf) {
    let mut h = blake3::Hasher::new();
    for part in [account_id, bucket, key] {
        h.update(part.as_bytes());
        h.update(&[0]);
    }
    // Slot 0 hashes exactly as before slots existed, so older drafts still open.
    if slot > 0 {
        h.update(b"slot");
        h.update(&[slot]);
    }
    let name = h.finalize().to_hex();
    let dir = root.join(plugin_id);
    (dir.join(format!("{name}.bin")), dir.join(format!("{name}.json")))
}

fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    // Unique per write: two writers sharing one tmp file could swap body and meta.
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

/// `<hash>` of a draft's `<hash>.json`.
fn stem(json: &Path) -> String {
    json.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn read_meta(json: &Path) -> AppResult<Option<DraftMeta>> {
    match std::fs::read(json) {
        Ok(m) => serde_json::from_slice(&m).map(Some).map_err(|e| AppError::Internal(format!("draft meta: {e}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The body a meta points at; only a plain name of this draft, never a path.
fn body_path(bin: &Path, json: &Path, meta: &DraftMeta) -> AppResult<PathBuf> {
    let Some(name) = meta.body.as_deref() else { return Ok(bin.to_path_buf()) };
    let ok = name.starts_with(&format!("{}.", stem(json)))
        && name.ends_with(".bin")
        && !name.contains(['/', '\\'])
        && !name.contains("..");
    if !ok {
        return Err(AppError::Internal("draft meta names a bad body file".into()));
    }
    Ok(json.with_file_name(name))
}

/// New body under a fresh name, then the meta swap. A failure at any step leaves the previous
/// draft readable; the old body is removed only after the new meta is in place.
pub fn draft_store(bin: &Path, json: &Path, body: &[u8], meta: &DraftMeta) -> AppResult<()> {
    if let Some(dir) = bin.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let old = read_meta(json).ok().flatten().and_then(|m| body_path(bin, json, &m).ok());
    let name = format!("{}.{}.bin", stem(json), uuid::Uuid::new_v4().simple());
    let new_body = json.with_file_name(&name);
    write_atomic(&new_body, body)?;
    let meta = DraftMeta { body: Some(name), ..meta.clone() };
    let m = serde_json::to_vec(&meta).map_err(|e| AppError::Internal(e.to_string()))?;
    if let Err(e) = write_atomic(json, &m) {
        let _ = std::fs::remove_file(&new_body);
        return Err(e.into());
    }
    if let Some(old) = old.filter(|o| *o != new_body) {
        let _ = std::fs::remove_file(old);
    }
    Ok(())
}

pub fn draft_load(bin: &Path, json: &Path) -> AppResult<Option<(Vec<u8>, DraftMeta)>> {
    let Some(meta) = read_meta(json)? else { return Ok(None) };
    let body = std::fs::read(body_path(bin, json, &meta)?)?;
    Ok(Some((body, meta)))
}

/// Meta first (the draft stops counting), then every body and leftover tmp of this draft.
pub fn draft_remove(_bin: &Path, json: &Path) -> AppResult<()> {
    match std::fs::remove_file(json) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let Some(dir) = json.parent() else { return Ok(()) };
    let prefix = format!("{}.", stem(json));
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for entry in rd.flatten() {
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            match std::fs::remove_file(entry.path()) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
    }
    Ok(())
}

/// Every draft meta under `root`, as `(plugin_id, json path, meta)`. Unreadable metas are skipped.
pub fn draft_list(root: &Path) -> Vec<(String, PathBuf, DraftMeta)> {
    let mut out = Vec::new();
    let Ok(plugins) = std::fs::read_dir(root) else { return out };
    for p in plugins.flatten() {
        let plugin_id = p.file_name().to_string_lossy().into_owned();
        let Ok(files) = std::fs::read_dir(p.path()) else { continue };
        for f in files.flatten() {
            let path = f.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(Some(meta)) = read_meta(&path) {
                out.push((plugin_id.clone(), path, meta));
            }
        }
    }
    out
}

/// Removes the drafts of an account, or of one of its buckets. They can never be reopened once
/// the account or bucket is gone. Drafts from older builds carry no location and are kept.
pub fn draft_purge(root: &Path, account_id: &str, bucket: Option<&str>) -> usize {
    let mut n = 0;
    for (_, json, meta) in draft_list(root) {
        let hit = meta.account_id.as_deref() == Some(account_id)
            && bucket.is_none_or(|b| meta.bucket.as_deref() == Some(b));
        if hit && draft_remove(&json, &json).is_ok() {
            n += 1;
        }
    }
    n
}

/// Encrypts the draft body when the bucket is encrypted, so a draft is never a plaintext copy.
pub async fn seal_draft(state: &AppState, account_id: &str, bucket: &str, body: Vec<u8>) -> AppResult<(Vec<u8>, bool)> {
    let Some(cfg) = state.db.get_encryption_config(account_id, bucket).await? else {
        return Ok((body, false));
    };
    let recipient = crate::crypto::parse_recipient(&cfg.recipient)?;
    let sealed = tokio::task::spawn_blocking(move || crate::crypto::encrypt_bytes(&recipient, &body))
        .await
        .map_err(|e| AppError::Internal(e.to_string()))??;
    Ok((sealed, true))
}

pub async fn open_draft(account_id: &str, bucket: &str, body: Vec<u8>, meta: &DraftMeta) -> AppResult<Vec<u8>> {
    if meta.encrypted { decrypt(account_id, bucket, body).await } else { Ok(body) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_layout() {
        let out = frame(&serde_json::json!({ "etag": "x" }), b"abc").unwrap();
        let n = u32::from_le_bytes(out[..4].try_into().unwrap()) as usize;
        assert_eq!(&out[4..4 + n], br#"{"etag":"x"}"#);
        assert_eq!(&out[4 + n..], b"abc");
    }

    #[test]
    fn draft_paths_hash_keys_and_separate_parts() {
        let root = Path::new("/r");
        let (a, _) = draft_paths(root, "excalidraw", "acc", "b", "../../etc/passwd", 0);
        assert!(a.starts_with("/r/excalidraw"));
        assert!(!a.to_string_lossy().contains(".."));
        // "ab"+"c" must not collide with "a"+"bc".
        // Slots of one document are separate files, and slot 0 keeps the pre-slot name.
        let (s0, _) = draft_paths(root, "p", "acc", "a", "k", 0);
        let (s1, _) = draft_paths(root, "p", "acc", "a", "k", 1);
        assert_ne!(s0, s1);
        let legacy = blake3::hash(b"acc\0a\0k\0").to_hex();
        assert_eq!(s0.file_name().unwrap().to_str().unwrap(), format!("{legacy}.bin"));
        let (x, _) = draft_paths(root, "p", "acc", "ab", "c", 0);
        let (y, _) = draft_paths(root, "p", "acc", "a", "bc", 0);
        assert_ne!(x, y);
    }

    #[test]
    fn draft_roundtrip_and_remove() {
        let dir = tempfile::tempdir().unwrap();
        let (bin, json) = draft_paths(dir.path(), "p", "a", "b", "k.excalidraw", 0);
        assert!(draft_load(&bin, &json).unwrap().is_none());
        let meta = DraftMeta { base_etag: Some("\"e1\"".into()), saved_at: 5, ..Default::default() };
        draft_store(&bin, &json, b"v1", &meta).unwrap();
        draft_store(&bin, &json, b"v2", &meta).unwrap();
        let (body, got) = draft_load(&bin, &json).unwrap().unwrap();
        assert_eq!(body, b"v2");
        assert_eq!(got.base_etag, meta.base_etag);
        // The first body was dropped once the second meta landed.
        assert_eq!(std::fs::read_dir(bin.parent().unwrap()).unwrap().count(), 2);
        draft_remove(&bin, &json).unwrap();
        assert!(draft_load(&bin, &json).unwrap().is_none());
        assert_eq!(std::fs::read_dir(bin.parent().unwrap()).unwrap().count(), 0);
        draft_remove(&bin, &json).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn failed_write_keeps_previous_draft() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (bin, json) = draft_paths(dir.path(), "p", "a", "b", "k", 0);
        draft_store(&bin, &json, b"v1", &DraftMeta::default()).unwrap();
        let d = json.parent().unwrap();
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o500)).unwrap();
        let res = draft_store(&bin, &json, b"v2", &DraftMeta::default());
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (body, _) = draft_load(&bin, &json).unwrap().unwrap();
        // Root ignores the read-only dir and the write succeeds; otherwise v1 must survive.
        assert_eq!(body, if res.is_err() { &b"v1"[..] } else { &b"v2"[..] });
    }

    #[test]
    fn legacy_draft_still_loads_and_removes() {
        let dir = tempfile::tempdir().unwrap();
        let (bin, json) = draft_paths(dir.path(), "p", "a", "b", "k", 0);
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, b"old").unwrap();
        std::fs::write(&json, br#"{"baseEtag":null,"savedAt":1,"encrypted":false}"#).unwrap();
        let (body, meta) = draft_load(&bin, &json).unwrap().unwrap();
        assert_eq!(body, b"old");
        assert!(meta.key.is_none());
        draft_store(&bin, &json, b"new", &meta).unwrap();
        assert!(!bin.exists(), "legacy body replaced");
        assert_eq!(draft_load(&bin, &json).unwrap().unwrap().0, b"new");
    }

    #[test]
    fn meta_cannot_point_outside_its_draft() {
        let dir = tempfile::tempdir().unwrap();
        let (bin, json) = draft_paths(dir.path(), "p", "a", "b", "k", 0);
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&json, br#"{"baseEtag":null,"savedAt":1,"encrypted":false,"body":"../x.bin"}"#).unwrap();
        assert!(draft_load(&bin, &json).is_err());
    }

    #[test]
    fn list_and_purge_by_location() {
        let dir = tempfile::tempdir().unwrap();
        let put = |acc: &str, bkt: &str, key: &str| {
            let (bin, json) = draft_paths(dir.path(), "p", acc, bkt, key, 0);
            let meta = DraftMeta {
                account_id: Some(acc.into()), bucket: Some(bkt.into()), key: Some(key.into()), ..Default::default()
            };
            draft_store(&bin, &json, b"x", &meta).unwrap();
        };
        put("a1", "b1", "x.excalidraw");
        put("a1", "b2", "y.excalidraw");
        put("a2", "b1", "z.excalidraw");
        assert_eq!(draft_list(dir.path()).len(), 3);
        assert_eq!(draft_purge(dir.path(), "a1", Some("b2")), 1);
        assert_eq!(draft_purge(dir.path(), "a1", None), 1);
        let left = draft_list(dir.path());
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].2.key.as_deref(), Some("z.excalidraw"));
    }
}
