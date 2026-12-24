//! Document-editor plugin commands (Phase 2): document read/write, templates, drafts.
//! Called by the host shell only; plugins never reach IPC. Bodies travel as raw bytes, with
//! write parameters in a base64 JSON `x-cosmog-meta` header.

use base64::Engine;
use serde::Deserialize;
use tauri::ipc::{InvokeBody, Request, Response};
use tauri::State;

use crate::error::{AppError, AppResult};
use crate::plugins::docs::{self, DocMeta, DraftMeta};
use crate::plugins::{InstalledPlugin, PluginRegistry};
use crate::state::AppState;
use crate::store::PutCond;
use crate::validate;

fn plugin(registry: &PluginRegistry, id: &str) -> AppResult<InstalledPlugin> {
    registry.get(id).ok_or_else(|| AppError::NotFound(format!("plugin {id}")))
}

fn raw_body(req: &Request<'_>) -> AppResult<Vec<u8>> {
    match req.body() {
        InvokeBody::Raw(b) => Ok(b.clone()),
        // Tauri's postMessage fallback (custom-protocol IPC blocked, or Android) sends bytes as JSON.
        InvokeBody::Json(v @ serde_json::Value::Array(_)) => {
            serde_json::from_value(v.clone()).map_err(|_| AppError::InvalidInput("expected a byte array body".into()))
        }
        _ => Err(AppError::InvalidInput("expected a raw byte body".into())),
    }
}

fn header_meta<T: for<'de> Deserialize<'de>>(req: &Request<'_>) -> AppResult<T> {
    let v = req
        .headers()
        .get("x-cosmog-meta")
        .ok_or_else(|| AppError::InvalidInput("missing x-cosmog-meta header".into()))?;
    let json = base64::engine::general_purpose::STANDARD
        .decode(v.as_bytes())
        .map_err(|e| AppError::InvalidInput(format!("x-cosmog-meta: {e}")))?;
    serde_json::from_slice(&json).map_err(|e| AppError::InvalidInput(format!("x-cosmog-meta: {e}")))
}

// ── documents ───────────────────────────────────────────────────────────────

/// Plaintext body framed with `DocMeta` (see `docs::frame`).
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn plugin_doc_read(
    state: State<'_, AppState>,
    account_id: String,
    bucket: String,
    key: String,
) -> AppResult<Response> {
    let (bytes, head) = docs::read(&state, &account_id, &bucket, &key).await?;
    let meta = DocMeta { etag: head.etag, content_type: head.content_type, last_modified: head.last_modified };
    Ok(Response::new(docs::frame(&meta, &bytes)?))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WriteMeta {
    account_id: String,
    bucket: String,
    key: String,
    mime: String,
    /// Etag the editor loaded; the write fails with `conflict` if the object changed since.
    #[serde(default)]
    if_match: Option<String>,
    /// New file: fail with `conflict` if the key already exists.
    #[serde(default)]
    create: bool,
    /// The user chose to replace what is there, and the provider gave no etag to match.
    #[serde(default)]
    overwrite: bool,
}

/// Returns the new etag.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn plugin_doc_write(state: State<'_, AppState>, request: Request<'_>) -> AppResult<Option<String>> {
    let m: WriteMeta = header_meta(&request)?;
    let body = raw_body(&request)?;
    // Exactly one condition: a frontend bug must never turn a save into a blind overwrite.
    if [m.if_match.is_some(), m.create, m.overwrite].iter().filter(|b| **b).count() != 1 {
        return Err(AppError::InvalidInput("write needs exactly one of ifMatch, create, overwrite".into()));
    }
    // Validated, never trimmed: the save must hit the exact key that was opened.
    validate::require_non_empty("key", &m.key)?;
    let key = m.key;
    if key.ends_with('/') {
        return Err(AppError::InvalidInput("key must name a file".into()));
    }
    let cond = PutCond { if_match: m.if_match, if_none_match: m.create, keep_props: !m.create };
    docs::write(&state, &m.account_id, &m.bucket, &key, &m.mime, body, cond).await
}

/// The manifest template for `ext`, or empty bytes when the plugin has none.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn plugin_template(registry: State<'_, PluginRegistry>, plugin_id: String, ext: String) -> AppResult<Response> {
    let p = plugin(&registry, &plugin_id)?;
    let ft = p
        .manifest
        .file_types
        .iter()
        .find(|f| f.ext.eq_ignore_ascii_case(&ext))
        .ok_or_else(|| AppError::NotFound(format!("{plugin_id} has no file type {ext}")))?;
    let Some(rel) = ft.template.as_deref() else {
        return Ok(Response::new(Vec::new()));
    };
    // resolve() URL-decodes, and manifest paths may contain '%': encode each segment first.
    let enc: Vec<_> = rel.split('/').map(urlencoding::encode).collect();
    let path = crate::plugins::scheme::resolve(registry.root(), &registry, &format!("/{}/{}/{}", p.id, p.version, enc.join("/")))
        .map_err(|s| AppError::NotFound(format!("template {rel}: {s}")))?;
    Ok(Response::new(tokio::fs::read(path).await?))
}

// ── drafts ──────────────────────────────────────────────────────────────────

fn draft_paths(registry: &PluginRegistry, plugin_id: &str, account_id: &str, bucket: &str, key: &str, slot: u8) -> AppResult<(std::path::PathBuf, std::path::PathBuf)> {
    // Only installed ids, which the manifest validator keeps path-safe.
    plugin(registry, plugin_id)?;
    if slot > docs::MAX_DRAFT_SLOT {
        return Err(AppError::InvalidInput(format!("draft slot {slot}")));
    }
    Ok(docs::draft_paths(&registry.drafts_root(), plugin_id, account_id, bucket, key, slot))
}

/// Framed `DraftMeta` + plaintext, or an empty body when there is no draft.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn plugin_draft_get(
    registry: State<'_, PluginRegistry>,
    plugin_id: String,
    account_id: String,
    bucket: String,
    key: String,
    slot: Option<u8>,
) -> AppResult<Response> {
    let (bin, json) = draft_paths(&registry, &plugin_id, &account_id, &bucket, &key, slot.unwrap_or(0))?;
    let Some((body, meta)) = tokio::task::spawn_blocking(move || docs::draft_load(&bin, &json))
        .await
        .map_err(|e| AppError::Internal(e.to_string()))??
    else {
        return Ok(Response::new(Vec::new()));
    };
    let plain = docs::open_draft(&account_id, &bucket, body, &meta).await?;
    Ok(Response::new(docs::frame(&meta, &plain)?))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DraftPutMeta {
    plugin_id: String,
    account_id: String,
    bucket: String,
    key: String,
    #[serde(default)]
    base_etag: Option<String>,
    #[serde(default)]
    slot: u8,
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn plugin_draft_put(
    state: State<'_, AppState>,
    registry: State<'_, PluginRegistry>,
    request: Request<'_>,
) -> AppResult<()> {
    let m: DraftPutMeta = header_meta(&request)?;
    let body = raw_body(&request)?;
    if body.len() > docs::MAX_DOC_BYTES {
        return Err(AppError::EntityTooLarge(format!("draft is {} bytes", body.len())));
    }
    let (bin, json) = draft_paths(&registry, &m.plugin_id, &m.account_id, &m.bucket, &m.key, m.slot)?;
    let (sealed, encrypted) = docs::seal_draft(&state, &m.account_id, &m.bucket, body).await?;
    let meta = DraftMeta {
        base_etag: m.base_etag,
        saved_at: chrono::Utc::now().timestamp(),
        encrypted,
        account_id: Some(m.account_id),
        bucket: Some(m.bucket),
        key: Some(m.key),
        body: None,
    };
    tokio::task::spawn_blocking(move || docs::draft_store(&bin, &json, &sealed, &meta))
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn plugin_draft_clear(
    registry: State<'_, PluginRegistry>,
    plugin_id: String,
    account_id: String,
    bucket: String,
    key: String,
    slot: Option<u8>,
) -> AppResult<()> {
    let (bin, json) = draft_paths(&registry, &plugin_id, &account_id, &bucket, &key, slot.unwrap_or(0))?;
    tokio::task::spawn_blocking(move || docs::draft_remove(&bin, &json))
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?
}


#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftEntry {
    plugin_id: String,
    key: String,
    saved_at: i64,
}

/// Unsaved drafts in one bucket, so the browser can mark their files.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn plugin_draft_list(
    registry: State<'_, PluginRegistry>,
    account_id: String,
    bucket: String,
) -> AppResult<Vec<DraftEntry>> {
    let root = registry.drafts_root();
    let all = tokio::task::spawn_blocking(move || docs::draft_list(&root))
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?;
    Ok(all
        .into_iter()
        .filter(|(_, _, m)| m.account_id.as_deref() == Some(&account_id) && m.bucket.as_deref() == Some(&bucket))
        .filter_map(|(plugin_id, _, m)| Some(DraftEntry { plugin_id, key: m.key?, saved_at: m.saved_at }))
        .collect())
}

/// Number of unsaved drafts a plugin holds; uninstalling deletes them.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn plugin_draft_count(registry: State<'_, PluginRegistry>, plugin_id: String) -> AppResult<usize> {
    let root = registry.drafts_root();
    let all = tokio::task::spawn_blocking(move || docs::draft_list(&root))
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?;
    // Per document, not per file: one document can hold a draft in each slot.
    let docs: std::collections::HashSet<_> = all
        .iter()
        .filter(|(p, _, _)| *p == plugin_id)
        .map(|(_, path, m)| (m.account_id.clone(), m.bucket.clone(), m.key.clone().or_else(|| Some(path.display().to_string()))))
        .collect();
    Ok(docs.len())
}

/// Best effort: a leftover draft or thumbnail only costs disk space.
pub async fn purge_drafts(app: &tauri::AppHandle, account_id: &str, bucket: Option<&str>) {
    use tauri::Manager;
    let Some(registry) = app.try_state::<PluginRegistry>() else { return };
    let roots = [registry.drafts_root(), registry.thumbs_root()];
    let (aid, bkt) = (account_id.to_owned(), bucket.map(str::to_owned));
    let _ = tokio::task::spawn_blocking(move || {
        for root in roots {
            docs::draft_purge(&root, &aid, bkt.as_deref());
        }
    })
    .await;
}

// ── thumbnails ──────────────────────────────────────────────────────────────

/// A preview is a small PNG; anything bigger is a plugin bug, not a thumbnail.
const MAX_THUMB_BYTES: usize = 1024 * 1024;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThumbPutMeta {
    plugin_id: String,
    account_id: String,
    bucket: String,
    key: String,
    /// Etag of the version the preview shows; a get for another version finds nothing.
    etag: String,
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn plugin_thumb_put(
    state: State<'_, AppState>,
    registry: State<'_, PluginRegistry>,
    request: Request<'_>,
) -> AppResult<()> {
    let m: ThumbPutMeta = header_meta(&request)?;
    let body = raw_body(&request)?;
    if body.len() > MAX_THUMB_BYTES || !body.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(AppError::InvalidInput("thumbnail must be a PNG under 1 MB".into()));
    }
    plugin(&registry, &m.plugin_id)?;
    let (bin, json) = docs::draft_paths(&registry.thumbs_root(), &m.plugin_id, &m.account_id, &m.bucket, &m.key, 0);
    // An encrypted bucket's preview is sealed like its drafts: a picture of the content is content.
    let (sealed, encrypted) = docs::seal_draft(&state, &m.account_id, &m.bucket, body).await?;
    let meta = DraftMeta {
        base_etag: Some(m.etag),
        saved_at: chrono::Utc::now().timestamp(),
        encrypted,
        account_id: Some(m.account_id),
        bucket: Some(m.bucket),
        key: Some(m.key),
        body: None,
    };
    tokio::task::spawn_blocking(move || docs::draft_store(&bin, &json, &sealed, &meta))
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?
}

/// The PNG for exactly this version, or an empty body.
#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn plugin_thumb_get(
    registry: State<'_, PluginRegistry>,
    plugin_id: String,
    account_id: String,
    bucket: String,
    key: String,
    etag: String,
) -> AppResult<Response> {
    plugin(&registry, &plugin_id)?;
    let (bin, json) = docs::draft_paths(&registry.thumbs_root(), &plugin_id, &account_id, &bucket, &key, 0);
    let Some((body, meta)) = tokio::task::spawn_blocking(move || docs::draft_load(&bin, &json))
        .await
        .map_err(|e| AppError::Internal(e.to_string()))??
    else {
        return Ok(Response::new(Vec::new()));
    };
    let same = meta.base_etag.as_deref().is_some_and(|e| crate::store::etag_eq(e, &etag));
    if !same {
        return Ok(Response::new(Vec::new()));
    }
    Ok(Response::new(docs::open_draft(&account_id, &bucket, body, &meta).await?))
}
