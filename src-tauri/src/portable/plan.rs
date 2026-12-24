//! Compares a file with this computer. The result is what the user sees and what gets applied.

use std::collections::{HashMap, HashSet};

use chrono::Utc;
use serde::Serialize;
use serde_json::{json, Map, Value};

use super::format::{plain_endpoint, settings_map, ConfigFile, FileAccount, Reject, PORTABLE};
use crate::db::accounts::Account;
use crate::db::portable::AccountEdit;
use crate::db::settings::AppSettings;
use crate::error::AppResult;

const MIB: u64 = 1024 * 1024;
/// S3's limit for one part and for a single PUT.
const MAX_PART: u64 = 5 * 1024 * MIB;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Add,
    Change,
    Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Skip {
    /// Already here with the same values.
    Same,
    /// Same id, other endpoint or access key: the stored secret must not go to the new one.
    ConnectionDiffers,
    /// Same endpoint and access key under another id, e.g. added by hand on this computer.
    AlreadyHere,
    LocalOnly,
    MissingFolder,
    Unknown,
    Invalid,
}

#[derive(Debug, Serialize)]
pub struct Change {
    pub field: &'static str,
    pub from: Value,
    pub to: Value,
}

#[derive(Debug, Serialize)]
pub struct AccountRow {
    pub id: String,
    pub name: String,
    pub endpoint: Option<String>,
    pub access_key_id: String,
    pub action: Action,
    pub reason: Option<Skip>,
    pub changes: Vec<Change>,
}

#[derive(Debug, Serialize)]
pub struct SettingRow {
    pub key: String,
    pub from: Value,
    pub to: Value,
    pub action: Action,
    pub reason: Option<Skip>,
}

#[derive(Debug, Serialize)]
pub struct Summary {
    pub accounts: Vec<AccountRow>,
    pub settings: Vec<SettingRow>,
}

#[derive(Debug)]
pub struct Planned {
    pub summary: Summary,
    pub adds: Vec<Account>,
    pub updates: Vec<AccountEdit>,
    /// Setting key and its JSON value, as stored in the settings table.
    pub settings: Vec<(String, String)>,
}

impl Planned {
    /// Ties the user's ok to this file and this local state.
    pub fn fingerprint(&self, file: &[u8]) -> AppResult<String> {
        let summary = serde_json::to_vec(&self.summary)
            .map_err(|e| crate::error::AppError::Internal(format!("summary JSON: {e}")))?;
        let mut h = blake3::Hasher::new();
        h.update(blake3::hash(file).as_bytes());
        h.update(&summary);
        Ok(h.finalize().to_hex().to_string())
    }
}

pub async fn plan(file: ConfigFile, local: &[Account], settings: &AppSettings) -> AppResult<Result<Planned, Reject>> {
    let mut out = Planned {
        summary: Summary { accounts: Vec::new(), settings: Vec::new() },
        adds: Vec::new(),
        updates: Vec::new(),
        settings: Vec::new(),
    };
    let by_id: HashMap<&str, &Account> = local.iter().map(|a| (a.id.as_str(), a)).collect();
    let mut seen = HashSet::new();
    for raw in file.accounts {
        let shown = AccountRow {
            id: clip(&raw.id),
            name: clip(&raw.name),
            endpoint: raw.endpoint.as_deref().and_then(plain_endpoint).map(|e| clip(&e)),
            access_key_id: clip(&raw.access_key_id),
            action: Action::Skip,
            reason: Some(Skip::Invalid),
            changes: Vec::new(),
        };
        let Some(acct) = checked(raw) else {
            out.summary.accounts.push(shown);
            continue;
        };
        // Which of the two would win is a guess, and the export never writes one.
        if !seen.insert(acct.id.clone()) {
            return Ok(Err(Reject::Invalid));
        }
        let here = by_id.get(acct.id.as_str()).copied();
        plan_account(&mut out, acct, here, local);
    }
    plan_settings(&mut out, file.settings, &settings_map(settings)?).await;
    Ok(Ok(out))
}

/// The account with legal values, or None.
fn checked(raw: FileAccount) -> Option<Account> {
    let now = Utc::now().timestamp();
    let acct = crate::commands::accounts::sanitize_imported(Account {
        id: raw.id,
        name: raw.name,
        protocol: raw.protocol,
        endpoint: raw.endpoint,
        region: raw.region,
        access_key_id: raw.access_key_id,
        addressing_style: raw.addressing_style,
        created_at: raw.created_at.clamp(0, now),
        updated_at: now,
    })
    .ok()?;
    // A login inside the URL is a secret; the export never writes one.
    if acct.endpoint.is_some() && acct.endpoint != acct.endpoint.as_deref().and_then(plain_endpoint) {
        return None;
    }
    // On AWS the region becomes part of the host name.
    let region_ok = acct.endpoint.is_some() || acct.region.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    region_ok.then_some(acct)
}

fn same_connection(a: &Account, b: &Account) -> bool {
    let url = |x: &Account| {
        let e = x.endpoint.as_deref().and_then(plain_endpoint)?;
        // Parsed form, so case and a trailing slash do not count.
        Some(tauri::Url::parse(&e).map(|u| u.to_string()).unwrap_or(e))
    };
    a.access_key_id == b.access_key_id && url(a) == url(b)
}

fn plan_account(out: &mut Planned, acct: Account, here: Option<&Account>, local: &[Account]) {
    let mut row = AccountRow {
        id: acct.id.clone(),
        name: acct.name.clone(),
        endpoint: acct.endpoint.clone(),
        access_key_id: acct.access_key_id.clone(),
        action: Action::Skip,
        reason: None,
        changes: Vec::new(),
    };
    match here {
        Some(cur) if !same_connection(cur, &acct) => row.reason = Some(Skip::ConnectionDiffers),
        Some(cur) => {
            for (field, from, to) in [
                ("name", &cur.name, &acct.name),
                ("region", &cur.region, &acct.region),
                ("addressing_style", &cur.addressing_style, &acct.addressing_style),
            ] {
                if from != to {
                    row.changes.push(Change { field, from: json!(from), to: json!(to) });
                }
            }
            if row.changes.is_empty() {
                row.reason = Some(Skip::Same);
            } else {
                row.action = Action::Change;
                out.updates.push(AccountEdit {
                    id: acct.id,
                    name: acct.name,
                    region: acct.region,
                    addressing_style: acct.addressing_style,
                    if_endpoint: cur.endpoint.clone(),
                    if_access_key_id: cur.access_key_id.clone(),
                });
            }
        }
        None if local.iter().any(|a| same_connection(a, &acct)) => row.reason = Some(Skip::AlreadyHere),
        None => {
            row.action = Action::Add;
            out.adds.push(acct);
        }
    }
    out.summary.accounts.push(row);
}

async fn plan_settings(out: &mut Planned, mut incoming: Map<String, Value>, current: &Map<String, Value>) {
    let skipped = |key: &str, to: Value, reason: Skip| SettingRow {
        key: key.into(),
        from: Value::Null,
        to,
        action: Action::Skip,
        reason: Some(reason),
    };
    for key in PORTABLE {
        let Some(raw) = incoming.remove(*key) else { continue };
        let from = current.get(*key).cloned().unwrap_or(Value::Null);
        if raw == from {
            continue;
        }
        let row = match check_setting(key, raw).await {
            Ok(to) if to == from => continue,
            Ok(to) => {
                out.settings.push((key.to_string(), to.to_string()));
                SettingRow { key: key.to_string(), from, to, action: Action::Change, reason: None }
            }
            Err((reason, to)) => skipped(key, to, reason),
        };
        out.summary.settings.push(row);
    }
    // Values are left out: a proxy URL can hold a password.
    for key in super::format::LOCAL_ONLY {
        if incoming.remove(*key).is_some_and(|v| Some(&v) != current.get(*key)) {
            out.summary.settings.push(skipped(key, Value::Null, Skip::LocalOnly));
        }
    }
    // One row however many there are.
    if !incoming.is_empty() {
        out.summary.settings.push(skipped("unknown", Value::Null, Skip::Unknown));
    }
}

/// Out of range is refused, not clamped: the summary must show what will be stored.
async fn check_setting(key: &str, v: Value) -> Result<Value, (Skip, Value)> {
    let between = |min: u64, max: u64| v.as_u64().is_some_and(|n| (min..=max).contains(&n));
    let ok = match key {
        "theme" => matches!(v.as_str(), Some("light" | "dark" | "system")),
        "transfer_concurrency" | "multipart_parallelism" => between(1, 16),
        "multipart_threshold_bytes" | "part_size_bytes" => between(5 * MIB, MAX_PART),
        "presign_default_expires_secs" => between(60, 7 * 24 * 3600),
        "prefix_sync_ttl_secs" => between(10, 86400),
        "request_log_ttl_days" => between(1, 365),
        "show_hidden" | "confirm_destructive" | "auto_preview" => v.is_boolean(),
        "default_download_dir" => return check_folder(v).await,
        _ => false,
    };
    if ok { Ok(v) } else { Err((Skip::Invalid, Value::Null)) }
}

async fn check_folder(v: Value) -> Result<Value, (Skip, Value)> {
    let dir = match &v {
        Value::Null => return Ok(Value::Null),
        Value::String(s) if s.trim().is_empty() => return Ok(Value::Null),
        Value::String(s) => s.trim().to_string(),
        _ => return Err((Skip::Invalid, Value::Null)),
    };
    // A network path would make Windows log in to a server named by the file.
    let network = dir.bytes().take(2).filter(|b| matches!(b, b'/' | b'\\')).count() == 2;
    let path = std::path::PathBuf::from(crate::validate::expand_home(&dir));
    let exists = !network && path.is_absolute() && tokio::fs::metadata(&path).await.is_ok_and(|m| m.is_dir());
    if exists { Ok(json!(dir)) } else { Err((Skip::MissingFolder, json!(clip(&dir)))) }
}

fn clip(s: &str) -> String {
    s.chars().take(200).collect()
}
