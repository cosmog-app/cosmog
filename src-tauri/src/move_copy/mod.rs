//! Move or copy files and folders to another folder, bucket or account. Two steps: `plan` lists
//! what would happen, and after the user accepts, `run` does it file by file.

pub mod item;
pub mod pipe;
pub mod plan;
pub mod run;

use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    Move,
    Copy,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BucketRef {
    pub account_id: String,
    pub bucket: String,
}

/// Files and whole folders, in any mix. Prefixes end with `/`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Source {
    pub keys: Vec<String>,
    pub prefixes: Vec<String>,
}

/// The plan waiting for the user's ok, by op id. One dialog, so one plan.
#[derive(Clone, Default)]
pub struct PlanSlot(Arc<Mutex<Option<(String, Arc<plan::Plan>)>>>);

impl PlanSlot {
    pub fn set(&self, op_id: String, plan: Arc<plan::Plan>) {
        *self.0.lock().unwrap() = Some((op_id, plan));
    }

    pub fn get(&self, op_id: &str) -> Option<Arc<plan::Plan>> {
        self.0.lock().unwrap().as_ref().filter(|(id, _)| id == op_id).map(|(_, p)| p.clone())
    }

    pub fn clear(&self, op_id: &str) {
        self.0.lock().unwrap().take_if(|(id, _)| id == op_id);
    }
}
