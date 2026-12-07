//! Run the installed supervisor and proxy over one database and a Kubernetes API wire double.

mod claim_scope;
mod conflicted_git;
mod fixture;
mod installed;
mod kube_wire;

pub(crate) use fixture::{done, grok_assignment, template, JOB, JOBS, MAP, OTHER, POD};
pub(crate) use installed::PendingJobs;
pub(crate) use kube_wire::Wire;

pub(super) use super::{
    api::{ApiReply, ApiRequest},
    cluster::Cluster,
    service::compose,
};
pub(super) use forge_core::{io_client::IoClient, task::Task};
pub(super) use forge_postgres::{
    boot::{installed_workspace_proxy_with, DatabaseSessionFactory},
    io_client::workspace_fixture::{SupervisorWire, WorkspaceDatabase},
    PgConfig,
};
pub(super) use forge_work::worker::workspace_sync::{
    Assignment, Settlement, SyncOutcome, Target, Turn,
};
pub(super) use serde_json::{json, Value};
pub(super) use std::sync::{Arc, Mutex};
