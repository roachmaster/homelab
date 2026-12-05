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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepairLease {
    pub assignment: Assignment,
    pub lease: Uuid,
    pub repair: Repair,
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SyncReceipt {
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
    writer: Option<Writer>,
    repair: Option<Repair>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repair_target: Option<Target>,
    last_sync: Option<SyncReceipt>,
    failures: u8,
}

impl WorkspaceLedger {
    pub fn new(assignment: Assignment) -> Result<Self, &'static str> {
        assignment.validate()?;
        Ok(Self {
            assignment,
            desired: None,
            synced: None,
            writer: None,
            repair: None,
            repair_target: None,
            last_sync: None,
            failures: 0,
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
        self.desired = Some(target);
        self.failures = 0;
        Ok(true)
    }

    pub fn acquire_feature(&mut self, lease: Uuid) -> bool {
        if lease.is_nil() || self.writer.is_some() || self.desired != self.synced {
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
        if self.writer.is_some() || self.repair.is_some() {
            return Acquire::Busy;
        }
        if self.failures >= MAX_FAILURES {
            return Acquire::RetryExhausted;
        }
        match &self.desired {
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
        if let Some(receipt) = &self.last_sync {
            if receipt.holder == holder && receipt.attempt == attempt {
                return if receipt.result == result {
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
            && !matches!(&result, SyncResult::Conflict(_))
        {
            Settlement::Superseded
        } else {
            match &result {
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
                    });
                    Settlement::RepairQueued { task_id: *lease }
                }
                SyncResult::Retry { .. } => {
                    self.failures += 1;
                    if self.failures >= MAX_FAILURES {
                        Settlement::RetryExhausted
                    } else {
                        Settlement::RetryScheduled
                    }
                }
            }
        };
        self.writer = None;
        self.last_sync = Some(SyncReceipt {
            holder,
            attempt,
            result,
            settlement: settlement.clone(),
        });
        Ok(settlement)
    }

    pub fn acquire_repair(&mut self, holder: Uuid, lease: Uuid) -> Option<RepairLease> {
        let repair = self.repair.as_ref()?;
        let target = self.repair_target.as_ref().or(self.desired.as_ref())?;
        if holder.is_nil() || lease.is_nil() {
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

    /// Finish only after the holder proves the repair writer stopped and the
    /// checkout includes the repaired revision.
    pub fn finish_repair(&mut self, holder: Uuid, repair: &RepairLease, main: &str) -> bool {
        let Some(Writer::Repair {
            lease,
            holder: current,
            target,
        }) = &self.writer
        else {
            return false;
        };
        if *current != holder
            || *lease != repair.lease
            || target.revision != main
            || repair.assignment != self.assignment
            || self.repair.as_ref() != Some(&repair.repair)
        {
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
}

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;
