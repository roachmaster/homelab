use crate::{Owner, Status, Work};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub(super) const STORE_VERSION: u8 = 1;
pub(super) const SNAPSHOT_LIMIT: u64 = 4 * 1024 * 1024;
pub(super) const REQUEST_LOCK_WAIT: Duration = Duration::from_secs(1);
pub(super) const SNAPSHOT: &str = "jobs.json";
pub(super) const PENDING: &str = "jobs.pending";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Data {
    pub(super) version: u8,
    pub(super) jobs: Vec<Record>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub(super) owner: Owner,
    pub(super) key: String,
    pub(super) work: Work,
    pub(super) status: Status,
    pub(super) lease_until: Option<u64>,
}
