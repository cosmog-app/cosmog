//! Where a download goes: a local folder, or an Android SAF tree (`content://`).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use super::local::{self, DirMaker, LocalCheck, State};
use super::plan::Plan;
use super::tree::{split, TreeDirs};
use crate::error::{AppError, AppResult};
use crate::saf::docs::SafTreeDocs;
use crate::transfer::saf_dest::{tree_err, SafDest};
use crate::transfer::source_guard::display_root;

pub enum Dest {
    Local { root: PathBuf, dirs: DirMaker },
    Tree { uri: String, dirs: Arc<Mutex<TreeDirs>> },
}

impl Dest {
    /// The destination must exist and be usable now.
    pub async fn open(root: &str) -> AppResult<Self> {
        if !crate::saf::is_content_uri(root) {
            return Ok(Self::local(local::resolve_root(root).await?));
        }
        let uri = crate::saf::uri::normalize_tree_uri(root).ok_or_else(|| AppError::InvalidInput("not a folder tree".into()))?;
        if !crate::saf::walk::tree_readable(uri.clone()).await {
            return Err(AppError::FolderSourceUnavailable(crate::saf::uri::tree_display_name(&uri)));
        }
        let dirs = TreeDirs::new(Arc::new(SafTreeDocs { tree_uri: uri.clone() }));
        Ok(Self::Tree { uri, dirs: Arc::new(Mutex::new(dirs)) })
    }

    /// Of a saved job: it must still be the same folder, not one a link was pointed to since.
    pub async fn reopen(root: &str, mount: Option<&str>) -> AppResult<Self> {
        let dest = Self::open(root).await;
        if crate::saf::is_content_uri(root) {
            return dest;
        }
        dest.ok().filter(|d| d.root() == root && d.mount().as_deref() == mount).ok_or_else(|| AppError::FolderSourceUnavailable(root.into()))
    }

    pub fn mount(&self) -> Option<String> {
        match self {
            Self::Local { root, .. } => local::mount_point(root),
            Self::Tree { .. } => None,
        }
    }

    /// Every target path in it starts with this.
    pub fn root(&self) -> String {
        match self {
            Self::Local { root, .. } => display_root(root).to_string_lossy().into_owned(),
            Self::Tree { uri, .. } => uri.clone(),
        }
    }

    /// Stamps of the files that are there now, in the order of `files`.
    pub async fn stamps(&self, plan: Arc<Plan>, files: std::ops::Range<usize>) -> AppResult<Vec<Option<String>>> {
        let stamp = |s: State| if let State::File(s) = s { Some(s) } else { None };
        match self {
            Self::Local { root, .. } => {
                let root = root.clone();
                tokio::task::spawn_blocking(move || {
                    plan.files[files].iter().map(|f| stamp(local::state_of(&local::join(&root, &f.rel)))).collect()
                })
                .await
                .map_err(|e| AppError::Internal(e.to_string()))
            }
            Self::Tree { .. } => {
                self.in_tree(move |d| plan.files[files].iter().map(|f| d.state_of(&f.rel).map(stamp)).collect()).await
            }
        }
    }

    /// `root` from `local::resolve_root`.
    pub fn local(root: PathBuf) -> Self {
        Self::Local { dirs: DirMaker::new(root.clone()), root }
    }

    pub async fn check(&self, plan: Arc<Plan>) -> AppResult<LocalCheck> {
        match self {
            Self::Local { root, .. } => {
                let root = root.clone();
                tokio::task::spawn_blocking(move || local::check(&plan, &root)).await.map_err(|e| AppError::Internal(e.to_string()))
            }
            Self::Tree { .. } => self.in_tree(move |d| d.check(&plan)).await,
        }
    }

    pub async fn make_dir(&mut self, rel_dir: &str) -> AppResult<()> {
        match self {
            Self::Local { dirs, .. } => dirs.ensure(rel_dir).await,
            Self::Tree { .. } => {
                let rel = rel_dir.to_string();
                self.in_tree(move |d| d.ensure(&rel)).await.map(|_| ())
            }
        }
    }

    /// Creates the file's folder; returns what the transfer writes to and what is there now.
    pub async fn place(&mut self, rel: &str) -> AppResult<(PathBuf, State)> {
        match self {
            Self::Local { root, dirs } => {
                dirs.ensure(split(rel).0).await?;
                let path = local::join(&display_root(root), rel);
                let state = local::state_of(&path);
                Ok((path, state))
            }
            Self::Tree { uri, .. } => {
                let (tree_uri, rel) = (uri.clone(), rel.to_string());
                self.in_tree(move |d| {
                    let (dir, name) = split(&rel);
                    let parent_id = d.ensure(dir)?;
                    let state = d.state_in(&parent_id, name)?;
                    Ok((SafDest { tree_uri, parent_id, name: name.to_string() }.to_path(), state))
                })
                .await
            }
        }
    }

    /// Provider calls block, so they run off the async workers.
    async fn in_tree<T: Send + 'static>(&self, f: impl FnOnce(&mut TreeDirs) -> std::io::Result<T> + Send + 'static) -> AppResult<T> {
        let Self::Tree { uri, dirs } = self else { return Err(AppError::Internal("not a tree destination".into())) };
        let dirs = dirs.clone();
        tokio::task::spawn_blocking(move || f(&mut dirs.lock().unwrap_or_else(|p| p.into_inner())))
            .await
            .map_err(|e| AppError::Internal(e.to_string()))?
            .map_err(|e| tree_err(uri, e))
    }
}
