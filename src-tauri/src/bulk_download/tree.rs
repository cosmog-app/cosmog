//! Android side of a destination: folders of a SAF tree, found by listing and created on demand.

use std::collections::HashMap;
use std::io::{Error, ErrorKind, Result};
use std::sync::Arc;

use super::local::{LocalCheck, State};
use super::plan::Plan;
use crate::saf::docs::{create_dir, DocTree};

enum Entry {
    Dir(String),
    /// With its stamp.
    File(String),
}

/// By name in lowercase: local storage ignores case.
type Listing = HashMap<String, Entry>;

enum Dir {
    Found(String),
    Missing,
    /// A file has the name of this folder or one above it.
    Blocked,
}

/// Every folder is listed at most once, so a check or run costs a query per folder, not per file.
pub struct TreeDirs {
    tree: Arc<dyn DocTree>,
    listed: HashMap<String, Listing>,
}

impl TreeDirs {
    pub fn new(tree: Arc<dyn DocTree>) -> Self {
        Self { tree, listed: HashMap::new() }
    }

    fn listing(&mut self, id: &str) -> Result<&mut Listing> {
        if !self.listed.contains_key(id) {
            let rows = self.tree.list(id)?;
            let l = rows
                .into_iter()
                .map(|r| (r.name.to_lowercase(), if r.is_dir() { Entry::Dir(r.doc_id) } else { Entry::File(r.stamp()) }))
                .collect();
            self.listed.insert(id.to_string(), l);
        }
        Ok(self.listed.get_mut(id).expect("just listed"))
    }

    fn dir(&mut self, rel_dir: &str, create: bool) -> Result<Dir> {
        let mut id = self.tree.root_id();
        for seg in rel_dir.split('/').filter(|s| !s.is_empty()) {
            let name = seg.to_lowercase();
            id = match self.listing(&id)?.get(&name) {
                Some(Entry::Dir(sub)) => sub.clone(),
                Some(Entry::File(_)) => return Ok(Dir::Blocked),
                None if !create => return Ok(Dir::Missing),
                None => {
                    let made = create_dir(&*self.tree, &id, seg)?.doc_id;
                    self.listing(&id)?.insert(name, Entry::Dir(made.clone()));
                    self.listed.insert(made.clone(), Listing::new());
                    made
                }
            };
        }
        Ok(Dir::Found(id))
    }

    /// Id of the folder, created when missing.
    pub fn ensure(&mut self, rel_dir: &str) -> Result<String> {
        match self.dir(rel_dir, true)? {
            Dir::Found(id) => Ok(id),
            _ => Err(Error::new(ErrorKind::AlreadyExists, format!("a file is in the way: {rel_dir}"))),
        }
    }

    pub fn state_in(&mut self, dir_id: &str, name: &str) -> Result<State> {
        Ok(match self.listing(dir_id)?.get(&name.to_lowercase()) {
            None => State::Free,
            Some(Entry::File(stamp)) => State::File(stamp.clone()),
            Some(Entry::Dir(_)) => State::Blocked,
        })
    }

    /// Creates nothing.
    pub fn state_of(&mut self, rel: &str) -> Result<State> {
        let (dir, name) = split(rel);
        Ok(match self.dir(dir, false)? {
            Dir::Found(id) => self.state_in(&id, name)?,
            Dir::Missing => State::Free,
            Dir::Blocked => State::Blocked,
        })
    }

    pub fn check(&mut self, plan: &Plan) -> Result<LocalCheck> {
        let mut out = LocalCheck::default();
        for f in &plan.files {
            out.count(self.state_of(&f.rel)?);
        }
        Ok(out)
    }
}

/// (folder, name) of a relative path.
pub fn split(rel: &str) -> (&str, &str) {
    rel.rsplit_once('/').unwrap_or(("", rel))
}

#[cfg(test)]
mod tests {
    use super::super::plan::{PlanFile, PlanSummary};
    use super::*;
    use crate::saf::docs::fake::FakeTree;

    fn plan(rels: &[&str]) -> Plan {
        let files = rels.iter().map(|r| PlanFile { key: r.to_string(), rel: r.to_string(), size: 1, etag: None }).collect();
        Plan { account_id: "a".into(), bucket: "b".into(), files, dirs: vec![], summary: PlanSummary::default() }
    }

    #[test]
    fn check_counts_what_is_there_without_creating_anything() {
        let t = Arc::new(FakeTree::with(&[("P/A.jpg", "1"), ("note", "2")], &["P", "P/sub"]));
        let mut d = TreeDirs::new(t.clone());
        let c = d.check(&plan(&["P/a.JPG", "P/new.jpg", "P/sub", "note/x", "far/away/x"])).unwrap();
        assert_eq!(c, LocalCheck { existing: 1, blocked: 2 });
        assert_eq!(t.docs.lock().unwrap().len(), 4);
    }

    #[test]
    fn folders_are_reused_or_created_and_listed_once() {
        let t = Arc::new(FakeTree::with(&[], &["Photos"]));
        let mut d = TreeDirs::new(t.clone());
        let id = d.ensure("photos/2024/may").unwrap();
        assert_eq!(id, "primary:T/Photos/2024/may");
        for i in 0..50 {
            assert_eq!(d.ensure("photos/2024/may").unwrap(), id);
            assert_eq!(d.state_in(&id, &format!("{i}.jpg")).unwrap(), State::Free);
        }
        assert_eq!(*t.lists.lock().unwrap(), 2, "root and Photos; new folders are known to be empty");
    }

    #[test]
    fn a_file_in_place_of_a_folder_is_an_error() {
        let mut d = TreeDirs::new(Arc::new(FakeTree::with(&[("a", "1")], &[])));
        assert!(d.ensure("a/b").is_err());
    }
}
