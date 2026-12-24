//! Download a remote folder or a set of files as separate local files. Two steps: `plan` lists
//! what would be saved, and after the user accepts, `run` feeds it to the transfer queue.

pub mod dest;
pub mod local;
pub mod names;
pub mod plan;
pub mod run;
pub mod tree;

/// What to do with a local file that is already at the destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnExisting {
    Skip,
    Overwrite,
}
