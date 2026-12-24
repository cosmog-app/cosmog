//! Local side of a download: what is already there, and creating folders inside the destination.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::plan::Plan;
use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct LocalCheck {
    /// Files already at the destination.
    pub existing: usize,
    /// Files that cannot be written: a folder has their name, or a file is where a folder must be.
    pub blocked: usize,
}

impl LocalCheck {
    pub fn count(&mut self, state: State) {
        match state {
            State::Free => {}
            State::File => self.existing += 1,
            State::Blocked => self.blocked += 1,
        }
    }
}

/// The destination must be an existing folder; returned with links resolved.
pub async fn resolve_root(local_root: &str) -> AppResult<PathBuf> {
    let path = PathBuf::from(crate::validate::expand_home(local_root));
    if !path.is_absolute() {
        return Err(AppError::InvalidInput("local_root must be absolute".into()));
    }
    let root = tokio::fs::canonicalize(&path)
        .await
        .map_err(|e| AppError::InvalidInput(format!("{}: {e}", path.display())))?;
    if !tokio::fs::metadata(&root).await?.is_dir() {
        return Err(AppError::InvalidInput(format!("not a folder: {}", path.display())));
    }
    Ok(root)
}

pub fn check(plan: &Plan, root: &Path) -> LocalCheck {
    let mut out = LocalCheck::default();
    for f in &plan.files {
        out.count(state_of(&join(root, &f.rel)));
    }
    out
}

#[derive(Debug, PartialEq)]
pub enum State {
    Free,
    File,
    Blocked,
}

pub fn state_of(dest: &Path) -> State {
    match std::fs::symlink_metadata(dest) {
        // A link counts as a file even when it dangles: replacing it is the user's call.
        Ok(m) if m.is_dir() => State::Blocked,
        Ok(_) => State::File,
        Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => State::Blocked,
        Err(_) => State::Free,
    }
}

pub fn join(root: &Path, rel: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    p.extend(rel.split('/'));
    p
}

/// Creates folders under `root`, refusing any that a link takes outside it.
pub struct DirMaker {
    root: PathBuf,
    ready: HashSet<PathBuf>,
}

impl DirMaker {
    pub fn new(root: PathBuf) -> Self {
        Self { root, ready: HashSet::new() }
    }

    /// Checked level by level, so nothing is created past a link that leaves `root`.
    pub async fn ensure(&mut self, rel_dir: &str) -> AppResult<()> {
        let mut cur = self.root.clone();
        for seg in rel_dir.split('/').filter(|s| !s.is_empty()) {
            cur.push(seg);
            if self.ready.contains(&cur) {
                continue;
            }
            match tokio::fs::create_dir(&cur).await {
                Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
                _ => {}
            }
            let real = tokio::fs::canonicalize(&cur).await?;
            if !real.starts_with(&self.root) {
                return Err(AppError::InvalidInput(format!("{} links outside the destination", cur.display())));
            }
            self.ready.insert(cur.clone());
        }
        Ok(())
    }
}
