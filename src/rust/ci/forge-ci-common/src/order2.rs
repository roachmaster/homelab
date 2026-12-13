//! Candidate-bound request and verdict for the guardian's embedded CI suite.

use serde::{Deserialize, Serialize};

pub const DESTINATION: &str = "guardian.order2.verify";
pub const KIND: &str = "order2_verify";

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub oid: String,
    pub tree: String,
}

impl Candidate {
    pub fn valid(&self) -> bool {
        [&self.oid, &self.tree].into_iter().all(|value| {
            value.len() == 40
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum Outcome {
    Pass,
    Fail {
        repro_target: String,
        summary: String,
        artifact_sha256: String,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub candidate: Candidate,
    pub outcome: Outcome,
}
