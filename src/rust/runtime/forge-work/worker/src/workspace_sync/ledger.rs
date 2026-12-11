//! Workspace ownership and repair transitions persisted by the workspace store.

use super::coordinator::{repository_path, revision};
use super::{Acquire, Conflict, Settlement, SyncAttempt, SyncResult, SyncScope};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const MAX_FAILURES: u8 = 3;

/// A workspace has one stable assignment and one writer regardless of work kind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assignment {
    pub scope: SyncScope,
    pub namespace: String,
    pub claim: String,
    pub branch: String,
}

impl Assignment {
    /// Stable control identity across proxy Pod replacement. Only durable Jobs
    /// can write to the checkout; this observer's UUID is never a writer lease.
    pub fn coordinator_id(&self) -> Result<Uuid, &'static str> {
        self.validate()?;
        let name = serde_json::to_vec(&("forge.workspace.observer.v1", self))
            .map_err(|_| "invalid assignment")?;
        Ok(Uuid::new_v5(&Uuid::NAMESPACE_URL, &name))
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.scope.owner.trim().is_empty()
            || !label(&self.scope.project)
            || !label(&self.scope.agent)
            || !label(&self.namespace)
            || !label(&self.claim)
            || self.branch != format!("feature/{}", self.scope.agent)
        {
            return Err("invalid assigned workspace identity");
        }
        Ok(())
    }
}

fn label(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 63
        && !value.starts_with('-')
        && !value.ends_with('-')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    /// Monotonic order from the confirmed merge ledger.
    pub sequence: u64,
    pub revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repair {
    pub task_id: Uuid,
    pub conflict: Conflict,
    #[serde(default, skip_serializing_if = "RepairStage::initial")]
    pub stage: RepairStage,
}

/// Persisted with the original repair identity. Each stopped writer transitions
/// the phase in the same transaction as relinquishing its own lease.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepairStage {
    #[default]
    First,
    Retry {
        first_error: String,
    },
    Aborting {
        first_error: String,
        retry_error: String,
    },
    Failed {
        first_error: String,
        retry_error: String,
        restored: String,
    },
}

impl RepairStage {
    fn initial(&self) -> bool {
        self == &Self::First
    }
    pub fn job_action(&self) -> Option<&'static str> {
        match self {
            Self::First | Self::Retry { .. } => Some("continue"),
            Self::Aborting { .. } => Some("abort"),
            Self::Failed { .. } => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepairLease {
    pub assignment: Assignment,
    pub lease: Uuid,
    pub repair: Repair,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishLease {
    pub assignment: Assignment,
    pub lease: Uuid,
    pub main_revision: String,
    pub verification_receipt_id: Uuid,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Writer {
    Feature {
        lease: Uuid,
    },
    Sync {
        lease: Uuid,
        holder: Uuid,
        target: Target,
    },
    Repair {
        lease: Uuid,
        holder: Uuid,
        target: Target,
    },
    Publish {
        lease: Uuid,
        holder: Uuid,
        target: Target,
        verification_receipt_id: Uuid,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SyncReceipt {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    writer_oom: bool,
    holder: Uuid,
    attempt: SyncAttempt,
    result: SyncResult,
    settlement: Settlement,
}

/// No wall-clock expiry grants a second writer. A verified stop can be
/// reconciled by the owning host before releasing the recorded lease.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceLedger {
    assignment: Assignment,
    desired: Option<Target>,
    synced: Option<Target>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    awaiting_confirmation: Option<Target>,
    writer: Option<Writer>,
    repair: Option<Repair>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repair_target: Option<Target>,
    /// Keep inspecting the stopped checkout at its original target even if
    /// subsequent main events advance the durable desired revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recovery_target: Option<Target>,
    last_sync: Option<SyncReceipt>,
    failures: u8,
    /// Consecutive supervisor-confirmed OOMs while restoring the original checkpoint.
    #[serde(default, skip_serializing_if = "is_zero")]
    abort_ooms: u8,
}

fn is_zero(value: &u8) -> bool {
    *value == 0
}

impl WorkspaceLedger {
    pub fn new(assignment: Assignment) -> Result<Self, &'static str> {
        assignment.validate()?;
        Ok(Self {
            assignment,
            desired: None,
            synced: None,
            awaiting_confirmation: None,
            writer: None,
            repair: None,
            repair_target: None,
            recovery_target: None,
            last_sync: None,
            failures: 0,
            abort_ooms: 0,
        })
    }

    pub fn assignment(&self) -> &Assignment {
        &self.assignment
    }

    pub fn desire(&mut self, target: Target) -> Result<bool, &'static str> {
        if target.sequence == 0 || !revision(&target.revision) {
            return Err("invalid desired workspace revision");
        }
        if let Some(current) = &self.desired {
            if current.sequence == target.sequence && current != &target {
                return Err("merge order already identifies another revision");
            }
            if target.sequence <= current.sequence {
                return Ok(false);
            }
        }
        // Older serialized ledgers recorded the conflict and the then-current
        // desired target separately. Preserve that target before advancing it.
        if let Some(repair) = &self.repair {
            if self.repair_target.is_none() {
                self.repair_target = self
                    .desired
                    .clone()
                    .filter(|old| old.revision == repair.conflict.main_revision);
            }
        }
        self.awaiting_confirmation = None;
        self.desired = Some(target);
        if self.recovery_target.is_none() {
            self.failures = 0;
        }
        Ok(true)
    }

    pub fn acquire_feature(&mut self, lease: Uuid) -> bool {
        if lease.is_nil()
            || self.writer.is_some()
            || self.repair.is_some()
            || self.desired != self.synced
        {
            return false;
        }
        self.writer = Some(Writer::Feature { lease });
        true
    }

    /// Called after the feature worker durably checkpoints and can no longer write.
    pub fn release_feature(&mut self, lease: Uuid) -> bool {
        if self.writer != Some(Writer::Feature { lease }) {
            return false;
        }
        self.writer = None;
        true
    }

    pub fn acquire_sync(&mut self, holder: Uuid, lease: Uuid) -> Acquire {
        if holder.is_nil() || lease.is_nil() {
            return Acquire::Busy;
        }
        if let Some(Writer::Sync {
            lease,
            holder: current,
            target,
        }) = &self.writer
        {
            if current == &holder {
                return Acquire::Granted(self.attempt(*lease, target));
            }
        }
        if self.repair.as_ref().is_some_and(|r| {
            matches!(r.stage, RepairStage::Failed { .. }) || self.abort_ooms >= MAX_FAILURES
        }) {
            return Acquire::RetryExhausted;
        }
        if self.writer.is_some() || self.repair.is_some() {
            return Acquire::Busy;
        }
        if self.failures >= MAX_FAILURES {
            return Acquire::RetryExhausted;
        }
        match self.recovery_target.as_ref().or(self.desired.as_ref()) {
            Some(target) if self.awaiting_confirmation.as_ref() == Some(target) => {
                Acquire::AwaitingConfirmedMain
            }
            Some(target) if self.synced.as_ref() != Some(target) => {
                let attempt = self.attempt(lease, target);
                self.writer = Some(Writer::Sync {
                    lease,
                    holder,
                    target: target.clone(),
                });
                Acquire::Granted(attempt)
            }
            _ => Acquire::UpToDate,
        }
    }

    fn attempt(&self, lease: Uuid, target: &Target) -> SyncAttempt {
        SyncAttempt {
            scope: self.assignment.scope.clone(),
            lease,
            main_revision: target.revision.clone(),
        }
    }

    pub fn settle_sync(
        &mut self,
        holder: Uuid,
        attempt: SyncAttempt,
        result: SyncResult,
    ) -> Result<Settlement, &'static str> {
        if attempt.scope != self.assignment.scope {
            return Err("settlement has a foreign workspace");
        }
        // Older ledgers understand Retry. Preserve its wire shape with the
        // authenticated stop fact separately available to upgraded readers.
        let writer_oom = matches!(result, SyncResult::WriterOom);
        let retained = if writer_oom {
            SyncResult::Retry {
                reason: "bound workspace writer was OOMKilled".into(),
            }
        } else {
            result.clone()
        };
        if let Some(receipt) = &self.last_sync {
            if receipt.holder == holder && receipt.attempt == attempt {
                return if receipt.result == retained && receipt.writer_oom == writer_oom {
                    Ok(receipt.settlement.clone())
                } else {
                    Err("conflicting sync settlement replay")
                };
            }
        }
        let Some(Writer::Sync {
            lease,
            holder: current,
            target,
        }) = &self.writer
        else {
            return Ok(Settlement::Superseded);
        };
        if *current != holder || *lease != attempt.lease || target.revision != attempt.main_revision
        {
            return Ok(Settlement::Superseded);
        }
        // A stopped Git writer can leave a conflicted rebase even after a newer
        // target arrived. That checkout must be repaired before the next sync.
        let settlement = if self.desired.as_ref() != Some(target)
            && !matches!(&result, SyncResult::Conflict(_) | SyncResult::WriterOom)
            && !(self.recovery_target.as_ref() == Some(target)
                && matches!(&result, SyncResult::Retry { .. }))
        {
            Settlement::Superseded
        } else {
            match &result {
                SyncResult::MainChanged { observed } => {
                    if !revision(observed) || observed == &target.revision {
                        return Err("invalid observed main ref");
                    }
                    self.awaiting_confirmation = Some(target.clone());
                    Settlement::AwaitingConfirmedMain
                }
                SyncResult::Synced => {
                    self.synced = Some(target.clone());
                    Settlement::Complete
                }
                SyncResult::Conflict(conflict) => {
                    if conflict.main_revision != target.revision
                        || !revision(&conflict.feature_revision)
                        || conflict.paths.is_empty()
                        || conflict.paths.iter().any(|path| !repository_path(path))
                    {
                        return Err("invalid conflict evidence");
                    }
                    // The completed sync lease is a durable idempotency key.
                    self.repair_target = Some(target.clone());
                    self.repair = Some(Repair {
                        task_id: *lease,
                        conflict: conflict.clone(),
                        stage: RepairStage::First,
                    });
                    Settlement::RepairQueued { task_id: *lease }
                }
                SyncResult::Retry { .. } | SyncResult::WriterOom => {
                    if matches!(result, SyncResult::WriterOom) {
                        self.recovery_target = Some(target.clone());
                    }

                    self.failures += 1;
                    if self.failures >= MAX_FAILURES {
                        Settlement::RetryExhausted
                    } else {
                        Settlement::RetryScheduled
                    }
                }
            }
        };
        if !matches!(result, SyncResult::Retry { .. } | SyncResult::WriterOom) {
            self.recovery_target = None;
        }
        self.writer = None;
        self.last_sync = Some(SyncReceipt {
            writer_oom,
            holder,
            attempt,
            result: retained,
            settlement: settlement.clone(),
        });
        Ok(settlement)
    }

    pub fn acquire_repair(&mut self, holder: Uuid, lease: Uuid) -> Option<RepairLease> {
        let repair = self.repair.as_ref()?;
        repair.stage.job_action()?;
        let target = self.repair_target.as_ref().or(self.desired.as_ref())?;
        if holder.is_nil() || lease.is_nil() || self.abort_ooms >= MAX_FAILURES {
            return None;
        }
        let lease = match &self.writer {
            Some(Writer::Repair {
                lease,
                holder: current,
                target: active,
            }) if current == &holder && active.revision == repair.conflict.main_revision => *lease,
            None if repair.conflict.main_revision == target.revision => {
                self.writer = Some(Writer::Repair {
                    lease,
                    holder,
                    target: target.clone(),
                });
                lease
            }
            _ => return None,
        };
        Some(RepairLease {
            assignment: self.assignment.clone(),
            lease,
            repair: repair.clone(),
        })
    }

    fn held_repair(&self, holder: Uuid, repair: &RepairLease) -> Option<&Target> {
        match &self.writer {
            Some(Writer::Repair {
                holder: current,
                lease,
                target,
            }) if *current == holder
                && *lease == repair.lease
                && repair.assignment == self.assignment
                && self.repair.as_ref() == Some(&repair.repair)
                && target.revision == repair.repair.conflict.main_revision =>
            {
                Some(target)
            }
            _ => None,
        }
    }

    /// Consume a stopped Job result only for the exact outstanding lease. The
    /// abort is a separate writer and cannot finish until it proves restoration.
    pub fn stop_repair(
        &mut self,
        holder: Uuid,
        repair: &RepairLease,
        stop: super::RepairStop,
    ) -> Result<super::RepairDisposition, &'static str> {
        use super::{RepairDisposition, RepairStop};
        if self.held_repair(holder, repair).is_none() {
            return Ok(RepairDisposition::Superseded);
        }
        if stop == RepairStop::AbortOom && repair.repair.stage.job_action() == Some("abort") {
            self.abort_ooms = self.abort_ooms.saturating_add(1);
            self.writer = None;
            return Ok(if self.abort_ooms >= MAX_FAILURES {
                RepairDisposition::RestorationExhausted
            } else {
                RepairDisposition::AbortScheduled
            });
        }
        let next = match (&repair.repair.stage, stop) {
            (stage, RepairStop::Failure(reason))
                if !reason.trim().is_empty() && reason.len() <= 2048 =>
            {
                match stage {
                    RepairStage::First => (
                        RepairStage::Retry {
                            first_error: reason,
                        },
                        RepairDisposition::RetryScheduled,
                    ),
                    RepairStage::Retry { first_error } => (
                        RepairStage::Aborting {
                            first_error: first_error.clone(),
                            retry_error: reason,
                        },
                        RepairDisposition::AbortScheduled,
                    ),
                    _ => return Err("repair needs proof of checkpoint restoration"),
                }
            }
            (
                RepairStage::Aborting {
                    first_error,
                    retry_error,
                },
                RepairStop::Restored(checkpoint),
            ) if checkpoint == repair.repair.conflict.feature_revision => (
                RepairStage::Failed {
                    first_error: first_error.clone(),
                    retry_error: retry_error.clone(),
                    restored: checkpoint,
                },
                RepairDisposition::TerminalFailure,
            ),
            _ => return Err("invalid stopped repair evidence"),
        };
        self.repair.as_mut().ok_or("repair disappeared")?.stage = next.0;
        self.writer = None;
        Ok(next.1)
    }

    /// Finish only after the holder proves the repair writer stopped and the
    /// checkout includes the repaired revision.
    pub fn finish_repair(&mut self, holder: Uuid, repair: &RepairLease, main: &str) -> bool {
        let Some(target) = self.held_repair(holder, repair) else {
            return false;
        };
        if target.revision != main || repair.repair.stage.job_action() != Some("continue") {
            return false;
        }
        let current_target = self.desired.as_ref() == Some(target);
        if current_target {
            self.synced = Some(target.clone());
        }
        self.repair = None;
        self.repair_target = None;
        self.writer = None;
        current_target
    }

    /// Acquire an exclusive `Publish` writer lease pinned to an independently
    /// verified publication receipt identity in `forge_kernel.workspace_publish_receipts`.
    pub fn acquire_publish(
        &mut self,
        holder: Uuid,
        lease: Uuid,
        target: Target,
        verification_receipt_id: Uuid,
    ) -> Option<PublishLease> {
        if holder.is_nil()
            || lease.is_nil()
            || verification_receipt_id.is_nil()
            || target.sequence == 0
            || !revision(&target.revision)
            || self.repair.is_some()
        {
            return None;
        }
        let active_lease = match &self.writer {
            Some(Writer::Publish {
                lease: current_lease,
                holder: current_holder,
                target: current_target,
                verification_receipt_id: current_receipt,
            }) if *current_holder == holder
                && *current_target == target
                && *current_receipt == verification_receipt_id =>
            {
                *current_lease
            }
            None => {
                self.writer = Some(Writer::Publish {
                    lease,
                    holder,
                    target: target.clone(),
                    verification_receipt_id,
                });
                lease
            }
            _ => return None,
        };
        Some(PublishLease {
            assignment: self.assignment.clone(),
            lease: active_lease,
            main_revision: target.revision,
            verification_receipt_id,
        })
    }

    /// Release the active `Publish` writer lease after verified settlement.
    pub fn settle_publish(&mut self, holder: Uuid, lease: Uuid) -> bool {
        match &self.writer {
            Some(Writer::Publish {
                lease: current_lease,
                holder: current_holder,
                ..
            }) if *current_holder == holder && *current_lease == lease => {
                self.writer = None;
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;
