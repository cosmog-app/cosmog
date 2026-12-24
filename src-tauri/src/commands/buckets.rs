use tauri::State;

use crate::error::AppResult;
use crate::state::AppState;
use crate::store::{Bucket, CannedAcl, CorsConfig};

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn list_buckets(state: State<'_, AppState>, account_id: String) -> AppResult<Vec<Bucket>> {
    state.store_for(&account_id).await?.list_buckets().await
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn create_bucket(
    state: State<'_, AppState>,
    account_id: String,
    name: String,
    region: Option<String>,
) -> AppResult<()> {
    state
        .store_for(&account_id)
        .await?
        .create_bucket(&name, region.as_deref())
        .await
}

#[tracing::instrument(skip_all)]
#[tauri::command]
pub async fn delete_bucket(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    name: String,
) -> AppResult<()> {
    // Stop scans/transfers targeting the bucket before remote delete: scans
    // would 404-loop and transfers would write to soon-purged cache rows.
    state.cancel_scan(&account_id, &name);
    crate::folder_upload::cancel_jobs_for(&*state, &account_id, Some(&name)).await;
    super::bulk_download_jobs::pause_jobs_for(&state, &account_id, Some(&name)).await;
    if let Err(e) = state.transfers.cancel_for_bucket(&account_id, &name).await {
        tracing::warn!(account_id = %account_id, bucket = %name, "cancel_for_bucket failed: {e}");
    }
    let store = state.store_for(&account_id).await?;
    if let Err(e) = store.delete_bucket(&name).await {
        // BucketNotEmpty is a routine FE signal ("Empty +
        // delete"), kept at debug so normal usage stays quiet.
        if matches!(e.code(), "bucket_not_empty" | "conflict") {
            tracing::debug!(account_id = %account_id, bucket = %name, "delete_bucket: not empty");
        } else {
            tracing::error!(account_id = %account_id, bucket = %name, "delete_bucket failed: {e}");
        }
        return Err(e);
    }
    // Purge the SQL cache only after remote success, so failed deletes stay retryable.
    if let Err(e) = state.db.bucket_purge_all(&account_id, &name).await {
        tracing::warn!(account_id = %account_id, bucket = %name, "bucket_purge_all failed: {e}");
    }
    crate::commands::plugin_docs::purge_drafts(&app, &account_id, Some(&name)).await;
    Ok(())
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn head_bucket(
    state: State<'_, AppState>,
    account_id: String,
    name: String,
) -> AppResult<()> {
    state.store_for(&account_id).await?.head_bucket(&name).await
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn get_bucket_location(
    state: State<'_, AppState>,
    account_id: String,
    name: String,
) -> AppResult<Option<String>> {
    state
        .store_for(&account_id)
        .await?
        .get_bucket_location(&name)
        .await
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn put_bucket_acl(
    state: State<'_, AppState>,
    account_id: String,
    name: String,
    acl: CannedAcl,
) -> AppResult<()> {
    state
        .store_for(&account_id)
        .await?
        .put_bucket_acl(&name, acl)
        .await
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn get_bucket_versioning(
    state: State<'_, AppState>,
    account_id: String,
    name: String,
) -> AppResult<bool> {
    state
        .store_for(&account_id)
        .await?
        .get_bucket_versioning(&name)
        .await
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn put_bucket_versioning(
    state: State<'_, AppState>,
    account_id: String,
    name: String,
    enabled: bool,
) -> AppResult<()> {
    state
        .store_for(&account_id)
        .await?
        .put_bucket_versioning(&name, enabled)
        .await
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn get_bucket_policy(
    state: State<'_, AppState>,
    account_id: String,
    name: String,
) -> AppResult<Option<String>> {
    state
        .store_for(&account_id)
        .await?
        .get_bucket_policy(&name)
        .await
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn put_bucket_policy(
    state: State<'_, AppState>,
    account_id: String,
    name: String,
    policy: String,
) -> AppResult<()> {
    state
        .store_for(&account_id)
        .await?
        .put_bucket_policy(&name, policy)
        .await
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn delete_bucket_policy(
    state: State<'_, AppState>,
    account_id: String,
    name: String,
) -> AppResult<()> {
    state
        .store_for(&account_id)
        .await?
        .delete_bucket_policy(&name)
        .await
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn get_bucket_cors(
    state: State<'_, AppState>,
    account_id: String,
    name: String,
) -> AppResult<Option<CorsConfig>> {
    state
        .store_for(&account_id)
        .await?
        .get_bucket_cors(&name)
        .await
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn put_bucket_cors(
    state: State<'_, AppState>,
    account_id: String,
    name: String,
    cors: CorsConfig,
) -> AppResult<()> {
    state
        .store_for(&account_id)
        .await?
        .put_bucket_cors(&name, cors)
        .await
}

#[tracing::instrument(skip_all, err)]
#[tauri::command]
pub async fn delete_bucket_cors(
    state: State<'_, AppState>,
    account_id: String,
    name: String,
) -> AppResult<()> {
    state
        .store_for(&account_id)
        .await?
        .delete_bucket_cors(&name)
        .await
}
