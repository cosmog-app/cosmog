//! Download a remote folder or a set of files as separate local files. Two steps: `plan` lists
//! what would be saved, and after the user accepts, `run` feeds it to the transfer queue.

pub mod dest;
pub mod jobs;
pub mod local;
pub mod names;
pub mod plan;
pub mod run;
pub mod saved;
pub mod tree;

/// What to do with a local file that is already at the destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnExisting {
    Skip,
    Overwrite,
}

impl OnExisting {
    pub fn as_str(&self) -> &'static str {
        match self {
            OnExisting::Skip => "skip",
            OnExisting::Overwrite => "overwrite",
        }
    }

    /// Anything unknown keeps the local files.
    pub fn parse(s: &str) -> Self {
        if s == "overwrite" { OnExisting::Overwrite } else { OnExisting::Skip }
    }
}
