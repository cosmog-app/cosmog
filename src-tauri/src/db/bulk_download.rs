//! Saved folder and multi-file downloads: one job row plus one item row per file still to do.

use std::collections::HashMap;

use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use serde::Serialize;

use super::transfers::TransferStatus;
use super::Db;
use crate::error::{AppError, AppResult};

/// Still being written; meaningless after a restart.
const SAVING: &str = "saving";
pub const RUNNING: &str = "running";
pub const PAUSED: &str = "paused";
/// Being deleted, which takes several steps for a big job.
const DISCARDED: &str = "discarded";
const DELETE_BATCH: i64 = 5000;

#[derive(Debug, Clone, Serialize)]
pub struct BulkJobRow {
    pub id: String,
    pub account_id: String,
    pub bucket: String,
    /// Folder name; empty for selected files.
    pub name: String,
    /// Canonical local folder or SAF tree URI.
    pub root: String,
    /// Mount point of a local root, to notice an unplugged drive.
    #[serde(skip)]
    pub mount: Option<String>,
    pub on_existing: String,
    /// `running` (also after a crash) or `paused`.
    pub state: String,
    pub files: i64,
    pub bytes: i64,
    pub done: i64,
    pub skipped: i64,
    pub failed: i64,
    pub bytes_done: i64,
    /// Wire error it stopped with.
    pub error: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BulkItem {
    pub key: String,
    pub rel: String,
    /// A folder to create, not an object to fetch.
    pub dir: bool,
    pub size: i64,
    pub etag: Option<String>,
    /// Stamp of the file the user agreed to replace.
    pub old: Option<String>,
    /// Stamp of the file this job put there, recorded just before.
    pub wrote: Option<String>,
}

/// Counters are totals, not increments, so writing them twice does no harm.
#[derive(Debug, Clone, Copy, Default)]
pub struct BulkCounts {
    pub done: i64,
    pub skipped: i64,
    pub failed: i64,
    pub bytes_done: i64,
}

/// A transfer row that may be about the same file as an item.
#[derive(Debug, Clone)]
pub struct BulkRow {
    pub id: String,
    pub key: String,
    pub local_path: String,
    pub status: TransferStatus,
}

const JOB_COLS: &str = "id, account_id, bucket, name, root, on_existing, state, files, bytes, done, skipped, failed, bytes_done, error, created_at, mount";
const ITEM_COLS: &str = "key, rel, dir, size, etag, old, wrote";

fn map_job(r: &rusqlite::Row) -> rusqlite::Result<BulkJobRow> {
    Ok(BulkJobRow {
        id: r.get(0)?,
        account_id: r.get(1)?,
        bucket: r.get(2)?,
        name: r.get(3)?,
        root: r.get(4)?,
        on_existing: r.get(5)?,
        state: r.get(6)?,
        files: r.get(7)?,
        bytes: r.get(8)?,
        done: r.get(9)?,
        skipped: r.get(10)?,
        failed: r.get(11)?,
        bytes_done: r.get(12)?,
        error: r.get(13)?,
        created_at: r.get(14)?,
        mount: r.get(15)?,
    })
}

fn map_item(r: &rusqlite::Row) -> rusqlite::Result<BulkItem> {
    Ok(BulkItem { key: r.get(0)?, rel: r.get(1)?, dir: r.get(2)?, size: r.get(3)?, etag: r.get(4)?, old: r.get(5)?, wrote: r.get(6)? })
}

fn not_found() -> AppError {
    AppError::NotFound("download job".into())
}

impl Db {
    /// Not listed until `bd_set_state` says that all its items are in. `state` is ignored.
    pub async fn bd_insert_job(&self, j: BulkJobRow) -> AppResult<()> {
        self.conn
            .call(move |conn| {
                conn.execute(
                    "INSERT INTO bulk_download_jobs (id, account_id, bucket, name, root, on_existing, state, files, bytes, created_at, updated_at, mount)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?11)",
                    params![j.id, j.account_id, j.bucket, j.name, j.root, j.on_existing, SAVING, j.files, j.bytes, j.created_at, j.mount],
                )?;
                Ok::<_, tokio_rusqlite::Error>(())
            })
            .await?;
        Ok(())
    }

    /// One transaction: callers pass batches, so other queries get their turn in between.
    pub async fn bd_insert_items(&self, job_id: &str, items: Vec<BulkItem>) -> AppResult<()> {
        let job_id = job_id.to_string();
        self.conn
            .call(move |conn| {
                let tx = conn.transaction()?;
                {
                    let mut st = tx.prepare_cached(&format!(
                        "INSERT OR IGNORE INTO bulk_download_items (job_id, {ITEM_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"
                    ))?;
                    for i in &items {
                        st.execute(params![job_id, i.key, i.rel, i.dir, i.size, i.etag, i.old, i.wrote])?;
                    }
                }
                tx.commit()?;
                Ok::<_, tokio_rusqlite::Error>(())
            })
            .await?;
        Ok(())
    }

    pub async fn bd_get_job(&self, id: &str) -> AppResult<BulkJobRow> {
        let id = id.to_string();
        self.conn
            .call(move |conn| {
                let sql = format!("SELECT {JOB_COLS} FROM bulk_download_jobs WHERE id = ?1 AND state IN ('running','paused')");
                Ok::<_, tokio_rusqlite::Error>(conn.query_row(&sql, params![id], map_job).optional()?)
            })
            .await?
            .ok_or_else(not_found)
    }

    /// Newest first.
    pub async fn bd_list_jobs(&self) -> AppResult<Vec<BulkJobRow>> {
        let rows = self
            .conn
            .call(|conn| {
                let sql = format!("SELECT {JOB_COLS} FROM bulk_download_jobs WHERE state IN ('running','paused') ORDER BY created_at DESC, rowid DESC");
                let out = conn.prepare(&sql)?.query_map([], map_job)?.collect::<Result<Vec<_>, _>>()?;
                Ok::<_, tokio_rusqlite::Error>(out)
            })
            .await?;
        Ok(rows)
    }

    /// Destinations a saved job still writes to.
    pub async fn bd_roots(&self) -> AppResult<Vec<String>> {
        let rows = self
            .conn
            .call(|conn| {
                let mut st = conn.prepare("SELECT DISTINCT root FROM bulk_download_jobs WHERE state != ?1")?;
                let out = st.query_map(params![DISCARDED], |r| r.get(0))?.collect::<Result<Vec<_>, _>>()?;
                Ok::<_, tokio_rusqlite::Error>(out)
            })
            .await?;
        Ok(rows)
    }

    pub async fn bd_set_state(&self, id: &str, state: &'static str, error: Option<String>) -> AppResult<()> {
        let id = id.to_string();
        let now = Utc::now().timestamp();
        self.conn
            .call(move |conn| {
                conn.execute(
                    "UPDATE bulk_download_jobs SET state = ?2, error = ?3, updated_at = ?4 WHERE id = ?1 AND state != ?5",
                    params![id, state, error, now, DISCARDED],
                )?;
                Ok::<_, tokio_rusqlite::Error>(())
            })
            .await?;
        Ok(())
    }

    /// False when the job is not running.
    pub async fn bd_pause(&self, id: &str) -> AppResult<bool> {
        let id = id.to_string();
        let now = Utc::now().timestamp();
        let n = self
            .conn
            .call(move |conn| {
                let n = conn.execute(
                    "UPDATE bulk_download_jobs SET state = ?2, error = NULL, updated_at = ?3 WHERE id = ?1 AND state = ?4",
                    params![id, PAUSED, now, RUNNING],
                )?;
                Ok::<_, tokio_rusqlite::Error>(n)
            })
            .await?;
        Ok(n > 0)
    }

    /// Drops the finished items, forgets the version of `changed` ones, and stores the counters.
    pub async fn bd_settle(&self, id: &str, finished: Vec<String>, changed: Vec<String>, c: BulkCounts) -> AppResult<()> {
        let id = id.to_string();
        self.conn
            .call(move |conn| {
                let tx = conn.transaction()?;
                {
                    let mut del = tx.prepare_cached("DELETE FROM bulk_download_items WHERE job_id = ?1 AND key = ?2")?;
                    for k in &finished {
                        del.execute(params![id, k])?;
                    }
                    let mut upd = tx.prepare_cached("UPDATE bulk_download_items SET etag = NULL WHERE job_id = ?1 AND key = ?2")?;
                    for k in &changed {
                        upd.execute(params![id, k])?;
                    }
                    tx.execute(
                        "UPDATE bulk_download_jobs SET done = ?2, skipped = ?3, failed = ?4, bytes_done = ?5 WHERE id = ?1",
                        params![id, c.done, c.skipped, c.failed, c.bytes_done],
                    )?;
                }
                tx.commit()?;
                Ok::<_, tokio_rusqlite::Error>(())
            })
            .await?;
        Ok(())
    }

    /// Another transfer has the file now: the job no longer counts it.
    pub async fn bd_hand_over(&self, id: &str, item: &BulkItem) -> AppResult<()> {
        let (id, key, size) = (id.to_string(), item.key.clone(), item.size);
        self.conn
            .call(move |conn| {
                let tx = conn.transaction()?;
                if tx.execute("DELETE FROM bulk_download_items WHERE job_id = ?1 AND key = ?2", params![id, key])? > 0 {
                    tx.execute("UPDATE bulk_download_jobs SET files = files - 1, bytes = bytes - ?2 WHERE id = ?1", params![id, size])?;
                }
                tx.commit()?;
                Ok::<_, tokio_rusqlite::Error>(())
            })
            .await?;
        Ok(())
    }

    pub async fn bd_set_wrote(&self, id: &str, key: &str, stamp: String) -> AppResult<()> {
        let (id, key) = (id.to_string(), key.to_string());
        self.conn
            .call(move |conn| {
                conn.prepare_cached("UPDATE bulk_download_items SET wrote = ?3 WHERE job_id = ?1 AND key = ?2")?
                    .execute(params![id, key, stamp])?;
                Ok::<_, tokio_rusqlite::Error>(())
            })
            .await?;
        Ok(())
    }

    /// Next items after `after`, in key order.
    pub async fn bd_items(&self, id: &str, after: Option<String>, limit: i64) -> AppResult<Vec<BulkItem>> {
        let id = id.to_string();
        let rows = self
            .conn
            .call(move |conn| {
                let sql = format!("SELECT {ITEM_COLS} FROM bulk_download_items WHERE job_id = ?1 AND key > ?2 ORDER BY key LIMIT ?3");
                let mut st = conn.prepare_cached(&sql)?;
                let out = st.query_map(params![id, after.unwrap_or_default(), limit], map_item)?.collect::<Result<Vec<_>, _>>()?;
                Ok::<_, tokio_rusqlite::Error>(out)
            })
            .await?;
        Ok(rows)
    }

    /// Unfinished bulk transfer rows of a bucket whose key is an item of the job, with that item.
    pub async fn bd_rows_of_items(&self, job: &BulkJobRow) -> AppResult<Vec<(BulkRow, BulkItem)>> {
        let (id, account, bucket) = (job.id.clone(), job.account_id.clone(), job.bucket.clone());
        let out = self
            .conn
            .call(move |conn| {
                let mut st = conn.prepare(
                    "SELECT id, key, local_path, status FROM transfers
                     WHERE origin = 'bulk' AND account_id = ?1 AND bucket = ?2 AND status != 'done'",
                )?;
                let rows = st
                    .query_map(params![account, bucket], |r| {
                        let status: String = r.get(3)?;
                        let status = TransferStatus::parse(&status).unwrap_or(TransferStatus::Failed);
                        Ok(BulkRow { id: r.get(0)?, key: r.get(1)?, local_path: r.get(2)?, status })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                let mut find = conn.prepare(&format!("SELECT {ITEM_COLS} FROM bulk_download_items WHERE job_id = ?1 AND key = ?2 AND dir = 0"))?;
                let mut items: HashMap<String, Option<BulkItem>> = HashMap::new();
                let mut out = Vec::new();
                for row in rows {
                    if !items.contains_key(&row.key) {
                        items.insert(row.key.clone(), find.query_row(params![id, row.key], map_item).optional()?);
                    }
                    if let Some(Some(item)) = items.get(&row.key) {
                        out.push((row, item.clone()));
                    }
                }
                Ok::<_, tokio_rusqlite::Error>(out)
            })
            .await?;
        Ok(out)
    }

    /// Deletes a job in steps, so half a million items do not hold up every other query. A crash
    /// midway is finished by `bd_purge_discarded`.
    pub async fn bd_delete_job(&self, id: &str) -> AppResult<()> {
        self.bd_set_state(id, DISCARDED, None).await?;
        loop {
            let id = id.to_string();
            let left = self
                .conn
                .call(move |conn| {
                    let n = conn.execute(
                        "DELETE FROM bulk_download_items WHERE job_id = ?1 AND key IN
                            (SELECT key FROM bulk_download_items WHERE job_id = ?1 LIMIT ?2)",
                        params![id, DELETE_BATCH],
                    )? as i64;
                    if n < DELETE_BATCH {
                        conn.execute("DELETE FROM bulk_download_jobs WHERE id = ?1", params![id])?;
                    }
                    Ok::<_, tokio_rusqlite::Error>(n == DELETE_BATCH)
                })
                .await?;
            if !left {
                return Ok(());
            }
        }
    }

    /// Startup, before any job can start: a job whose items were not all saved never ran.
    pub async fn bd_drop_unsaved(&self) -> AppResult<()> {
        self.conn
            .call(|conn| {
                conn.execute("UPDATE bulk_download_jobs SET state = ?1 WHERE state = ?2", params![DISCARDED, SAVING])?;
                Ok::<_, tokio_rusqlite::Error>(())
            })
            .await?;
        Ok(())
    }

    pub async fn bd_purge_discarded(&self) -> AppResult<()> {
        let ids: Vec<String> = self
            .conn
            .call(|conn| {
                let mut st = conn.prepare("SELECT id FROM bulk_download_jobs WHERE state = ?1")?;
                let out = st.query_map(params![DISCARDED], |r| r.get(0))?.collect::<Result<_, _>>()?;
                Ok::<_, tokio_rusqlite::Error>(out)
            })
            .await?;
        for id in ids {
            self.bd_delete_job(&id).await?;
        }
        Ok(())
    }
}
