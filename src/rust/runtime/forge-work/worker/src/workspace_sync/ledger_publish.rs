//! Exclusive `Publish` writer lease transitions on `WorkspaceLedger`.

use super::{PublishLease, SyncAttempt, Target, WorkspaceLedger, Writer, MAX_FAILURES};
use crate::worker::workspace_sync::coordinator::revision;
use crate::worker::workspace_sync::{PublishDisposition, PublishStop};
use uuid::Uuid;

impl WorkspaceLedger {
    /// Return the active `Sync` writer attempt owned by `holder`, if any.
    pub fn active_sync(&self, holder: Uuid) -> Option<SyncAttempt> {
        match &self.writer {
            Some(Writer::Sync {
                lease,
                holder: current_holder,
                target,
            }) if *current_holder == holder => Some(SyncAttempt {
                scope: self.assignment.scope.clone(),
                lease: *lease,
                main_revision: target.revision.clone(),
            }),
            _ => None,
        }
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

    /// Promote a fenced, bundle-ready `Sync` or `Repair` (`continue`) writer lease
    /// into an exclusive `Publish` lease pinned to an independently recorded
    /// verification receipt in `forge_kernel.workspace_publish_receipts`.
    pub fn promote_verified_publish(
        &mut self,
        holder: Uuid,
        source_lease: Uuid,
        publish_lease: Uuid,
        verification_receipt_id: Uuid,
    ) -> Result<PublishLease, &'static str> {
        if holder.is_nil()
            || source_lease.is_nil()
            || publish_lease.is_nil()
            || verification_receipt_id.is_nil()
            || publish_lease == source_lease
        {
            return Err("invalid publish promotion identity");
        }
        match &self.writer {
            Some(Writer::Publish {
                lease,
                holder: current_holder,
                target,
                verification_receipt_id: current_receipt,
            }) if *current_holder == holder && *current_receipt == verification_receipt_id => {
                Ok(PublishLease {
                    assignment: self.assignment.clone(),
                    lease: *lease,
                    main_revision: target.revision.clone(),
                    verification_receipt_id,
                })
            }
            Some(Writer::Sync {
                lease,
                holder: current_holder,
                target,
            }) if *current_holder == holder && *lease == source_lease => {
                let target = target.clone();
                self.writer = None;
                self.acquire_publish(holder, publish_lease, target, verification_receipt_id)
                    .ok_or("failed to promote sync writer to verified publish lease")
            }
            Some(Writer::Repair {
                lease,
                holder: current_holder,
                target,
            }) if *current_holder == holder
                && *lease == source_lease
                && self.repair.as_ref().is_some_and(|r| {
                    r.stage.job_action() == Some("continue")
                        && r.conflict.main_revision == target.revision
                }) =>
            {
                let target = target.clone();
                self.writer = Some(Writer::Publish {
                    lease: publish_lease,
                    holder,
                    target: target.clone(),
                    verification_receipt_id,
                });
                Ok(PublishLease {
                    assignment: self.assignment.clone(),
                    lease: publish_lease,
                    main_revision: target.revision,
                    verification_receipt_id,
                })
            }
            _ => Err("workspace writer no longer holds the verified source lease"),
        }
    }

    /// Return the active `Publish` writer lease owned by `holder`, if any.
    pub fn active_publish(&self, holder: Uuid) -> Option<PublishLease> {
        match &self.writer {
            Some(Writer::Publish {
                lease,
                holder: current_holder,
                target,
                verification_receipt_id,
            }) if *current_holder == holder => Some(PublishLease {
                assignment: self.assignment.clone(),
                lease: *lease,
                main_revision: target.revision.clone(),
                verification_receipt_id: *verification_receipt_id,
            }),
            _ => None,
        }
    }

    /// Complete the active `Publish` lease after observing confirmed publication.
    /// Marks `synced` when the published target still matches `desired`, clears
    /// any completed repair state, and releases the writer fence.
    pub fn finish_publish(&mut self, holder: Uuid, lease: Uuid, main: &str) -> bool {
        let Some(Writer::Publish {
            lease: current_lease,
            holder: current_holder,
            target,
            ..
        }) = &self.writer
        else {
            return false;
        };
        if *current_holder != holder || *current_lease != lease || target.revision != main {
            return false;
        }
        let target = target.clone();
        let current_target = self.desired.as_ref() == Some(&target);
        if current_target {
            self.synced = Some(target);
        }
        self.repair = None;
        self.repair_target = None;
        self.recovery_target = None;
        self.failures = 0;
        self.writer = None;
        current_target
    }

    /// Settle a non-success stop (`Retry` / `OomKilled`) on the active `Publish`
    /// lease so a fresh preparation + verification cycle can proceed.
    pub fn fail_publish(
        &mut self,
        holder: Uuid,
        lease: Uuid,
        stop: PublishStop,
    ) -> PublishDisposition {
        let Some(Writer::Publish {
            lease: current_lease,
            holder: current_holder,
            target,
            ..
        }) = &self.writer
        else {
            return PublishDisposition::Superseded;
        };
        if *current_holder != holder || *current_lease != lease {
            return PublishDisposition::Superseded;
        }
        if matches!(stop, PublishStop::OomKilled) {
            self.recovery_target = Some(target.clone());
        }
        self.writer = None;
        self.failures = self.failures.saturating_add(1);
        if self.failures >= MAX_FAILURES {
            PublishDisposition::RetryExhausted
        } else {
            PublishDisposition::RetryScheduled
        }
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
