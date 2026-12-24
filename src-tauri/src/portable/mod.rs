//! Accounts and settings as one file, to move them to another computer. Secret keys and bucket
//! encryption keys never go in. The file is untrusted on the way back: see `format` and `plan`.

pub mod format;
pub mod io;
pub mod plan;

use crate::db::Db;
use crate::error::{AppError, AppResult};
use plan::Planned;

/// Applies exactly `planned`, all or nothing. `clear_secrets` gets the ids of the new accounts: a
/// secret left in the keychain under such an id must not end up being used for the file's endpoint.
pub async fn apply<F>(db: &Db, planned: Planned, clear_secrets: F) -> AppResult<()>
where
    F: FnOnce(Vec<String>) -> AppResult<()> + Send + 'static,
{
    let ids: Vec<String> = planned.adds.iter().map(|a| a.id.clone()).collect();
    if !ids.is_empty() {
        tokio::task::spawn_blocking(move || clear_secrets(ids))
            .await
            .map_err(|e| AppError::Internal(format!("keyring task failed: {e}")))??;
    }
    db.import_config(planned.adds, planned.updates, planned.settings).await
}
