use chrono::Utc;
use rusqlite::params;

use super::accounts::Account;
use super::Db;
use crate::error::{AppError, AppResult};

/// Import never moves an existing account to another endpoint or access key, so the update only
/// applies while both are still what the user saw.
#[derive(Debug, Clone)]
pub struct AccountEdit {
    pub id: String,
    pub name: String,
    pub region: String,
    pub addressing_style: String,
    pub if_endpoint: Option<String>,
    pub if_access_key_id: String,
}

impl Db {
    /// One transaction: everything lands or nothing does. `settings` holds JSON values by key.
    pub async fn import_config(
        &self,
        adds: Vec<Account>,
        updates: Vec<AccountEdit>,
        settings: Vec<(String, String)>,
    ) -> AppResult<()> {
        let now = Utc::now().timestamp();
        let applied = self
            .conn
            .call(move |conn| {
                let tx = conn.transaction()?;
                for a in &adds {
                    tx.execute(
                        "INSERT INTO accounts (id, name, protocol, endpoint, region, access_key_id, addressing_style, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                        params![a.id, a.name, a.protocol, a.endpoint, a.region, a.access_key_id, a.addressing_style, a.created_at, now],
                    )?;
                }
                for u in &updates {
                    let n = tx.execute(
                        "UPDATE accounts SET name=?1, region=?2, addressing_style=?3, updated_at=?4
                         WHERE id=?5 AND endpoint IS ?6 AND access_key_id=?7",
                        params![u.name, u.region, u.addressing_style, now, u.id, u.if_endpoint, u.if_access_key_id],
                    )?;
                    if n != 1 {
                        return Ok::<_, tokio_rusqlite::Error>(false);
                    }
                }
                for (k, v) in &settings {
                    tx.execute(
                        "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3)
                         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                        params![k, v, now],
                    )?;
                }
                tx.commit()?;
                Ok(true)
            })
            .await?;
        if applied { Ok(()) } else { Err(AppError::Conflict("an account changed during the import".into())) }
    }
}
