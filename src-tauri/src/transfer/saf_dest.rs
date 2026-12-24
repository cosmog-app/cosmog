//! Android download target inside a picked tree: `<folder document uri>#<file name>`. The file
//! has no document yet, so the row names its folder and the name it will get.

use std::path::{Path, PathBuf};

use crate::error::{AppError, AppResult};
use super::saved_file::SavedFile;
use crate::saf::docs::{save_file_if, SafTreeDocs};
use crate::saf::uri;

#[derive(Debug, Clone, PartialEq)]
pub struct SafDest {
    pub tree_uri: String,
    pub parent_id: String,
    pub name: String,
}

impl SafDest {
    pub fn to_path(&self) -> PathBuf {
        PathBuf::from(format!("{}#{}", uri::document_uri(&self.tree_uri, &self.parent_id), uri::encode(&self.name)))
    }

    /// None for a plain path or anything malformed (the row may have been tampered with).
    pub fn parse(path: &Path) -> Option<Self> {
        let (doc, name) = path.to_str()?.split_once('#')?;
        let (tree, parent) = doc.split_once("/document/")?;
        let name = uri::decode(name)?;
        if name.is_empty() || name == "." || name == ".." || name.contains('/') {
            return None;
        }
        Some(Self { tree_uri: uri::normalize_tree_uri(tree)?, parent_id: uri::decode(parent)?, name })
    }

    /// Copies a finished download out of the app's cache.
    pub async fn save(self, src: PathBuf, saved: Option<SavedFile>) -> AppResult<()> {
        let rt = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || {
            let ok = |now: Option<String>, new: String| match &saved {
                Some(s) => rt.block_on(s.before_place(now, new)).map_err(std::io::Error::other),
                None => Ok(()),
            };
            save_file_if(&SafTreeDocs { tree_uri: self.tree_uri.clone() }, &self.parent_id, &self.name, &src, &ok)
                .map_err(|e| tree_err(&self.tree_uri, e))
        })
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?
    }
}

pub fn tree_err(tree_uri: &str, e: std::io::Error) -> AppError {
    super::local_source::app_err(Path::new(tree_uri), e)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TREE: &str = "content://com.android.externalstorage.documents/tree/primary%3ADownload%2Fx";

    #[test]
    fn a_dest_survives_the_transfer_row() {
        let d = SafDest { tree_uri: TREE.into(), parent_id: "primary:Download/x/a b".into(), name: "50% #1 é.txt".into() };
        assert_eq!(SafDest::parse(&d.to_path()), Some(d.clone()));
        assert!(uri::same_tree(&d.to_path().to_string_lossy(), TREE), "the grant check finds its tree");
    }

    #[test]
    fn other_paths_and_names_that_leave_the_folder_are_refused() {
        for name in ["", "..", ".", "..%2Fx", "a%2Fb", "%zz"] {
            assert_eq!(SafDest::parse(Path::new(&format!("{TREE}/document/primary%3ADownload%2Fx#{name}"))), None, "{name}");
        }
        assert_eq!(SafDest::parse(Path::new("/home/me/a#b")), None);
        assert_eq!(SafDest::parse(Path::new(&format!("{TREE}/document/primary%3ADownload%2Fx"))), None);
    }
}
