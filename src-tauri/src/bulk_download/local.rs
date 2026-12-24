//! Local side of a download: what is already there, and creating folders inside the destination.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::plan::Plan;
use crate::error::{AppError, AppResult};
use crate::transfer::saved_file::stamp_of;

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
            State::File(_) => self.existing += 1,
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

/// Where the file system holding `path` is mounted. An unplugged drive can leave its empty mount
/// folder behind, which only this tells from the drive.
#[cfg(unix)]
pub fn mount_point(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let dev = |p: &Path| std::fs::metadata(p).ok().map(|m| m.dev());
    let here = dev(path)?;
    let top = path.ancestors().take_while(|p| dev(p) == Some(here)).last()?;
    Some(top.to_string_lossy().into_owned())
}

/// A missing drive has no path here.
#[cfg(not(unix))]
pub fn mount_point(_: &Path) -> Option<String> {
    None
}

#[derive(Debug, PartialEq)]
pub enum State {
    Free,
    /// With its stamp, see `transfer::saved_file`.
    File(String),
    Blocked,
}

pub fn state_of(dest: &Path) -> State {
    match std::fs::symlink_metadata(dest) {
        // A link counts as a file even when it dangles: replacing it is the user's call.
        Ok(m) if m.is_dir() => State::Blocked,
        Ok(m) => State::File(stamp_of(&m)),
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

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn a_mount_is_told_from_the_folder_it_covers() {
        assert_eq!(mount_point(Path::new("/")).as_deref(), Some("/"));
        assert_eq!(mount_point(Path::new("/proc/self/fd")).as_deref(), Some("/proc"));
        assert_eq!(mount_point(Path::new("/no/such/folder")), None);
    }
}
