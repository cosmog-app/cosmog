//! Which multipart uploads the transfer rows still need.

use crate::error::AppResult;

use super::transfers::TransferStatus;
use super::Db;

#[derive(Debug, Clone)]
pub struct UploadClaim {
    pub bucket: String,
    pub key: String,
    /// None: the row has not recorded an upload yet, but may be creating one.
    pub upload_id: Option<String>,
    pub status: TransferStatus,
}

impl Db {
    /// Every row that holds an upload_id, plus unfinished uploads without one yet. All accounts:
    /// two accounts can point at the same bucket. Folder job and Night Watcher rows included.
    pub async fn upload_claims(&self) -> AppResult<Vec<UploadClaim>> {
        let rows = self
            .conn
            .call(|conn| {
                let mut st = conn.prepare(
                    "SELECT bucket, key, upload_id, status FROM transfers
                     WHERE direction = 'upload'
                       AND (upload_id IS NOT NULL OR status IN ('pending', 'active', 'paused'))",
                )?;
                let rows = st
                    .query_map([], |r| {
                        let status: String = r.get(3)?;
                        Ok(UploadClaim {
                            bucket: r.get(0)?,
                            key: r.get(1)?,
                            upload_id: r.get(2)?,
                            status: TransferStatus::parse(&status).unwrap_or(TransferStatus::Active),
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok::<_, tokio_rusqlite::Error>(rows)
            })
            .await?;
        Ok(rows)
    }
}
