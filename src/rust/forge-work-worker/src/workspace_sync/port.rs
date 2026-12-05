//! Typed requests and results at the workspace sync I/O boundaries.

use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

/// Trusted proxy identity. The durable store resolves the branch and volume.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncScope {
    pub owner: String,
    pub project: String,
    pub agent: String,
}

/// The current target and write authority obtained together from the store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncAttempt {
    pub scope: SyncScope,
    pub lease: Uuid,
    pub main_revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Acquire {
    AwaitingConfirmedMain,
    UpToDate,
    Busy,
    RetryExhausted,
    Granted(SyncAttempt),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    pub feature_revision: String,
    pub main_revision: String,
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobOutcome {
    /// The writer may still be active. Observe the same lease-bound Job next turn.
    Pending,
    /// The Job proved ancestry and confirmed termination.
    Synced { main_revision: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobError {
    /// Git observed a newer main before it changed the workspace.
    MainChanged(String),
    /// The bound Job and Pod terminated from OOM. Inspect their unfinished checkout first.
    WriterOom,
    /// The merge preview reported conflicts and the Job can no longer write.
    Conflict(Conflict),
    /// The operation failed and the Job is confirmed unable to write.
    Retryable(String),
    /// Launch or termination is uncertain. The workspace lease must stay held.
    Uncertain(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncResult {
    WriterOom,
    MainChanged { observed: String },
    Synced,
    Conflict(Conflict),
    Retry { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncStoreRequest {
    /// Resolve the current desired target and acquire or recover this proxy's writer.
    Acquire(SyncScope),
    /// Fence by lease and target. Atomically record the result, queue any repair,
    /// and release the writer. Replay returns the previously committed disposition.
    Settle {
        attempt: SyncAttempt,
        result: SyncResult,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Settlement {
    AwaitingConfirmedMain,
    Complete,
    RepairQueued {
        task_id: Uuid,
    },
    RetryScheduled,
    RetryExhausted,
    /// A newer target or writer superseded the attempt.
    Superseded,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncStoreResponse {
    Acquired(Acquire),
    Settled(Settlement),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncOutcome {
    AwaitingConfirmedMain,
    UpToDate,
    Busy,
    Pending,
    RetryExhausted,
    Settled(Settlement),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncError {
    Store(String),
    JobUncertain(String),
    Contract(&'static str),
}

impl fmt::Display for SyncError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(reason) => write!(output, "workspace sync store: {reason}"),
            Self::JobUncertain(reason) => {
                write!(output, "workspace writer state is uncertain: {reason}")
            }
            Self::Contract(reason) => output.write_str(reason),
        }
    }
}

impl std::error::Error for SyncError {}

/// Business result supplied separately from Kubernetes termination evidence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkspaceJobResult {
    /// The controller proved the bound writer was killed before it could attest its work.
    OomKilled,
    RemoteChanged {
        observed: String,
    },
    Aborted {
        checkpoint: String,
    },
    Published {
        main_revision: String,
        feature_revision: String,
    },
    Conflict {
        conflict: Conflict,
    },
    Retry {
        reason: String,
    },
}
