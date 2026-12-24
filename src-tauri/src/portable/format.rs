//! The file itself: what is written, and the first checks on what is read.

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::db::accounts::Account;
use crate::db::settings::AppSettings;
use crate::error::{AppError, AppResult};

const KIND: &str = "cosmog-config";
const SCHEMA: u64 = 1;
pub const MAX_BYTES: usize = 1024 * 1024;
const MAX_ACCOUNTS: usize = 1000;

/// Settings that travel. Every other key stays local, see [`LOCAL_ONLY`].
pub const PORTABLE: &[&str] = &[
    "theme",
    "default_download_dir",
    "transfer_concurrency",
    "multipart_parallelism",
    "multipart_threshold_bytes",
    "part_size_bytes",
    "presign_default_expires_secs",
    "prefix_sync_ttl_secs",
    "request_log_ttl_days",
    "show_hidden",
    "confirm_destructive",
    "auto_preview",
];

/// A file must not grant MCP access or reroute traffic, and a proxy URL can hold a password.
pub const LOCAL_ONLY: &[&str] = &[
    "http_proxy",
    "custom_ca_path",
    "mcp_enabled",
    "mcp_port",
    "mcp_allow_write",
    "mcp_allow_delete",
    "mcp_bind_all_accounts",
    "mcp_acknowledged",
    "mcp_disabled_tools",
    "mcp_disabled_accounts",
    "mcp_fs_root",
];

/// Own struct, so a field added to [`Account`] later is not exported by accident.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileAccount {
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub endpoint: Option<String>,
    pub region: String,
    pub access_key_id: String,
    pub addressing_style: String,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ConfigFile {
    kind: String,
    schema_version: u64,
    #[serde(default)]
    app_version: String,
    #[serde(default)]
    exported_at: i64,
    pub accounts: Vec<FileAccount>,
    /// Loose on purpose: each key is checked on its own, and a missing one keeps the local value.
    pub settings: Map<String, Value>,
}

/// Why a whole file is refused; the FE has a text per reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reject {
    TooLarge,
    NotBackup,
    NewerVersion,
    Invalid,
}

pub fn settings_map(s: &AppSettings) -> AppResult<Map<String, Value>> {
    match serde_json::to_value(s) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(AppError::Internal("settings are not a JSON object".into())),
    }
}

pub fn build(accounts: Vec<Account>, settings: &AppSettings) -> AppResult<Vec<u8>> {
    let mut settings = settings_map(settings)?;
    settings.retain(|k, _| PORTABLE.contains(&k.as_str()));
    let file = ConfigFile {
        kind: KIND.into(),
        schema_version: SCHEMA,
        app_version: env!("CARGO_PKG_VERSION").into(),
        exported_at: Utc::now().timestamp(),
        accounts: accounts
            .into_iter()
            .map(|a| FileAccount {
                id: a.id,
                name: a.name,
                protocol: a.protocol,
                endpoint: a.endpoint.as_deref().and_then(plain_endpoint),
                region: a.region,
                access_key_id: a.access_key_id,
                addressing_style: a.addressing_style,
                created_at: a.created_at,
            })
            .collect(),
        settings,
    };
    let bytes = serde_json::to_vec_pretty(&file).map_err(|e| AppError::Internal(format!("write JSON: {e}")))?;
    if bytes.len() > MAX_BYTES {
        return Err(AppError::Internal("export is larger than the import limit".into()));
    }
    Ok(bytes)
}

/// Endpoint with a scheme (old versions stored bare hosts) and without a `user:password@` part.
/// None for an empty one, which means AWS.
pub fn plain_endpoint(endpoint: &str) -> Option<String> {
    let t = endpoint.trim();
    if t.is_empty() {
        return None;
    }
    let full = if t.contains("://") { t.to_string() } else { format!("https://{t}") };
    let Ok(mut url) = tauri::Url::parse(&full) else {
        return Some(full.rsplit('@').next().unwrap_or_default().to_string());
    };
    if url.username().is_empty() && url.password().is_none() {
        return Some(full);
    }
    let _ = url.set_username("");
    let _ = url.set_password(None);
    Some(url.to_string())
}

/// No parser message is passed on: serde quotes values, and the user may have picked a file of keys.
pub fn parse(bytes: &[u8]) -> Result<ConfigFile, Reject> {
    if bytes.len() > MAX_BYTES {
        return Err(Reject::TooLarge);
    }
    let root: Value = serde_json::from_slice(bytes).map_err(|_| Reject::NotBackup)?;
    if root.get("kind").and_then(Value::as_str) != Some(KIND) {
        return Err(Reject::NotBackup);
    }
    // Before the rest is read: a newer file may have another shape.
    match root.get("schema_version").and_then(Value::as_u64) {
        Some(v) if v > SCHEMA => return Err(Reject::NewerVersion),
        Some(SCHEMA) => {}
        _ => return Err(Reject::Invalid),
    }
    let file: ConfigFile = serde_json::from_value(root).map_err(|_| Reject::Invalid)?;
    if file.accounts.len() > MAX_ACCOUNTS {
        return Err(Reject::Invalid);
    }
    Ok(file)
}
