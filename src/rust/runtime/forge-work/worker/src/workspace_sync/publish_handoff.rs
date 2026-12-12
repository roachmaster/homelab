//! Production verification-completion to Publish-order handoff.
//!
//! When independent verification of a `bundle_ready` workspace snapshot completes,
//! `WorkspacePublishHandoffTask` records the authoritative receipt in PostgreSQL
//! (`forge_agent.record_verified_publish_receipt`), promotes the fenced workspace
//! writer lease to `Publish` pinned to that stored `receipt_id`, and admits the
//! `Publish` order through `PublishOrders` (`forge_agent.admit_workspace_job`).
//! Neither files on disk nor caller-supplied `CheckoutReceipt` payloads can
//! authorize publication.

use super::coordinator::revision;
use super::{Assignment, PublishGrant, PublishLease};
use forge_core::{io_client::IoClient, task::Task};
use uuid::Uuid;

/// Typed completion input delivered by the independent bundle verifier after a
/// `bundle_ready` snapshot in `forge_agent.workspace_verification_inputs` passes.
/// Carries no `CheckoutReceipt` and no file path — PostgreSQL derives the
/// authoritative checkout strictly from `workspace_verification_inputs`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundleVerificationCompletion {
    pub source_lease: Uuid,
    pub verification_digest: String,
    pub verified_by: String,
    pub candidate_commit: String,
    pub candidate_tree: String,
}

impl BundleVerificationCompletion {
    pub fn from_strings(
        source_lease: &str,
        verification_digest: String,
        verified_by: String,
        candidate_commit: String,
        candidate_tree: String,
    ) -> Result<Self, String> {
        let source_lease = source_lease
            .parse::<Uuid>()
            .map_err(|_| "invalid --source-lease UUID".to_owned())?;
        let completion = Self {
            source_lease,
            verification_digest,
            verified_by,
            candidate_commit,
            candidate_tree,
        };
        completion.validate()?;
        Ok(completion)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.source_lease.is_nil() {
            return Err("missing verified source lease".into());
        }
        if self.verification_digest.len() != 64
            || !self
                .verification_digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || self.verification_digest.bytes().all(|b| b == b'0')
        {
            return Err("invalid verification receipt digest".into());
        }
        let actor = self.verified_by.trim();
        if actor.is_empty() || actor.len() > 128 {
            return Err("invalid verifier identity".into());
        }
        if !revision(&self.candidate_commit) {
            return Err("invalid candidate commit revision".into());
        }
        if !revision(&self.candidate_tree) {
            return Err("invalid candidate tree revision".into());
        }
        Ok(())
    }
}

/// Admitted publication order state returned by `forge_agent.admit_workspace_job(..., 'Publish', ...)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublishOrderObservation {
    Pending {
        grant: PublishGrant,
    },
    Published {
        ref_name: String,
        before_oid: String,
        after_oid: String,
        tree_sha: String,
        verification_digest: String,
    },
    Retry {
        reason: String,
    },
    OomKilled,
}

/// Non-success terminal observation from a bound `Publish` writer Pod.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublishStop {
    Retry { reason: String },
    OomKilled,
}

/// Ledger disposition after a failed/interrupted `Publish` writer stops.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublishDisposition {
    RetryScheduled,
    RetryExhausted,
    Superseded,
}

/// Result returned by `WorkspacePublishHandoffTask` after recording the
/// authoritative receipt, promoting the lease, and admitting the `Publish` order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishHandoffOutcome {
    pub receipt_id: Uuid,
    pub lease: PublishLease,
    pub observation: PublishOrderObservation,
}

/// Consumer-owned store port for authoritative publish-receipt recording and
/// `Publish` lease transitions in `workspace_sync`.
pub trait PublishStore {
    fn record_verified_publish_receipt(
        &self,
        source_lease: Uuid,
        verification_digest: &str,
        verified_by: &str,
        candidate_commit: &str,
        candidate_tree: &str,
    ) -> Result<Uuid, String>;

    fn promote_verified_publish(
        &self,
        source_lease: Uuid,
        verification_receipt_id: Uuid,
    ) -> Result<PublishLease, String>;

    fn active_publish(&self) -> Result<Option<PublishLease>, String>;

    fn finish_publish(&self, lease: &PublishLease) -> Result<bool, String>;

    fn fail_publish(
        &self,
        lease: &PublishLease,
        stop: PublishStop,
    ) -> Result<PublishDisposition, String>;
}

/// Production task that executes the verification-completion -> Publish-order handoff.
pub struct WorkspacePublishHandoffTask<S, P> {
    assignment: Assignment,
    store: S,
    orders: P,
}

impl<S, P> WorkspacePublishHandoffTask<S, P> {
    pub fn new(assignment: Assignment, store: S, orders: P) -> Result<Self, String> {
        assignment.validate()?;
        Ok(Self {
            assignment,
            store,
            orders,
        })
    }
}

impl<S, P> Task for WorkspacePublishHandoffTask<S, P>
where
    S: PublishStore,
    P: IoClient<Request = PublishLease, Response = PublishOrderObservation, Error = String>,
{
    type Input = BundleVerificationCompletion;
    type Output = PublishHandoffOutcome;
    type Error = String;

    fn run(&self, completion: Self::Input) -> Result<Self::Output, Self::Error> {
        completion.validate()?;
        let receipt_id = self.store.record_verified_publish_receipt(
            completion.source_lease,
            &completion.verification_digest,
            completion.verified_by.trim(),
            &completion.candidate_commit,
            &completion.candidate_tree,
        )?;
        if receipt_id.is_nil() {
            return Err("store returned nil verified publish receipt id".into());
        }
        let lease = self
            .store
            .promote_verified_publish(completion.source_lease, receipt_id)?;
        if lease.assignment != self.assignment
            || lease.lease.is_nil()
            || lease.verification_receipt_id != receipt_id
        {
            return Err(
                "promoted publish lease disagrees with recorded verification receipt".into(),
            );
        }
        let observation = self.orders.execute(lease.clone())?;
        if let PublishOrderObservation::Pending { ref grant } = observation {
            grant.validate_for(&self.assignment, &lease.main_revision)?;
            if grant.receipt_id != receipt_id
                || grant.verification_digest != completion.verification_digest
            {
                return Err(
                    "admitted publish grant disagrees with recorded verification receipt".into(),
                );
            }
        }
        Ok(PublishHandoffOutcome {
            receipt_id,
            lease,
            observation,
        })
    }
}

/// Default placeholder for legacy `Proxy<S, J, R>` callers that do not wire `PublishOrders`.
#[derive(Clone, Copy, Debug, Default)]
pub struct DisabledPublishOrders;

impl IoClient for DisabledPublishOrders {
    type Request = PublishLease;
    type Response = PublishOrderObservation;
    type Error = String;

    fn execute(&self, _request: Self::Request) -> Result<Self::Response, Self::Error> {
        Err("publish order client is not configured".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::workspace_sync::{SyncScope, Target, WorkspaceLedger};
    use std::sync::Mutex;

    fn sample_assignment() -> Assignment {
        Assignment {
            scope: SyncScope {
                owner: "mission-control".into(),
                project: "homelab".into(),
                agent: "agy".into(),
            },
            namespace: "cicd".into(),
            claim: "forge-agy-proxy-smoke-workspace".into(),
            branch: "feature/agy".into(),
        }
    }

    struct MemoryPublishStore {
        holder: Uuid,
        ledger: Mutex<WorkspaceLedger>,
        bundle_ready_lease: Option<(Uuid, String, String)>,
        recorded_receipt: Mutex<Option<(Uuid, String)>>,
    }

    impl PublishStore for MemoryPublishStore {
        fn record_verified_publish_receipt(
            &self,
            source_lease: Uuid,
            verification_digest: &str,
            _verified_by: &str,
            candidate_commit: &str,
            candidate_tree: &str,
        ) -> Result<Uuid, String> {
            let Some((lease, expected_commit, expected_tree)) = self.bundle_ready_lease.as_ref()
            else {
                return Err("missing bundle-ready workspace verification input".into());
            };
            if *lease != source_lease {
                return Err("missing bundle-ready workspace verification input".into());
            }
            if expected_commit != candidate_commit || expected_tree != candidate_tree {
                return Err("verified publish receipt candidate mismatch".into());
            }
            let receipt_id = Uuid::new_v4();
            *self.recorded_receipt.lock().unwrap() =
                Some((receipt_id, verification_digest.to_owned()));
            Ok(receipt_id)
        }

        fn promote_verified_publish(
            &self,
            source_lease: Uuid,
            verification_receipt_id: Uuid,
        ) -> Result<PublishLease, String> {
            self.ledger
                .lock()
                .unwrap()
                .promote_verified_publish(
                    self.holder,
                    source_lease,
                    Uuid::new_v4(),
                    verification_receipt_id,
                )
                .map_err(str::to_owned)
        }

        fn active_publish(&self) -> Result<Option<PublishLease>, String> {
            Ok(self.ledger.lock().unwrap().active_publish(self.holder))
        }

        fn finish_publish(&self, lease: &PublishLease) -> Result<bool, String> {
            Ok(self.ledger.lock().unwrap().finish_publish(
                self.holder,
                lease.lease,
                &lease.main_revision,
            ))
        }

        fn fail_publish(
            &self,
            lease: &PublishLease,
            stop: PublishStop,
        ) -> Result<PublishDisposition, String> {
            Ok(self
                .ledger
                .lock()
                .unwrap()
                .fail_publish(self.holder, lease.lease, stop))
        }
    }

    struct MemoryPublishOrders<'a> {
        store: &'a MemoryPublishStore,
    }

    impl IoClient for MemoryPublishOrders<'_> {
        type Request = PublishLease;
        type Response = PublishOrderObservation;
        type Error = String;

        fn execute(&self, lease: PublishLease) -> Result<PublishOrderObservation, String> {
            let guard = self.store.recorded_receipt.lock().unwrap();
            let Some((receipt_id, digest)) = guard.as_ref() else {
                return Err("missing verified publication receipt".into());
            };
            if *receipt_id != lease.verification_receipt_id {
                return Err("missing verified publication receipt".into());
            }
            Ok(PublishOrderObservation::Pending {
                grant: PublishGrant {
                    receipt_id: *receipt_id,
                    target_ref: format!("refs/heads/{}", lease.assignment.branch),
                    verification_digest: digest.clone(),
                },
            })
        }
    }

    #[test]
    fn handoff_records_receipt_promotes_lease_and_admits_publish_order() {
        let assignment = sample_assignment();
        let holder = assignment.coordinator_id().unwrap();
        let main = "a".repeat(40);
        let mut ledger = WorkspaceLedger::new(assignment.clone()).unwrap();
        ledger
            .desire(Target {
                sequence: 1,
                revision: main.clone(),
            })
            .unwrap();
        let prep_lease = Uuid::new_v4();
        let _ = ledger.acquire_sync(holder, prep_lease);

        let candidate_commit = "3".repeat(40);
        let candidate_tree = "4".repeat(40);
        let store = MemoryPublishStore {
            holder,
            ledger: Mutex::new(ledger),
            bundle_ready_lease: Some((
                prep_lease,
                candidate_commit.clone(),
                candidate_tree.clone(),
            )),
            recorded_receipt: Mutex::new(None),
        };
        let task = WorkspacePublishHandoffTask::new(
            assignment.clone(),
            &store,
            MemoryPublishOrders { store: &store },
        )
        .unwrap();

        let digest = "b".repeat(64);
        let wrong_commit = task
            .run(BundleVerificationCompletion {
                source_lease: prep_lease,
                verification_digest: digest.clone(),
                verified_by: "forge-ci-verifier".into(),
                candidate_commit: "9".repeat(40),
                candidate_tree: candidate_tree.clone(),
            })
            .unwrap_err();
        assert!(wrong_commit.contains("candidate mismatch"));
        assert!(store.active_publish().unwrap().is_none());

        let outcome = task
            .run(BundleVerificationCompletion {
                source_lease: prep_lease,
                verification_digest: digest.clone(),
                verified_by: "forge-ci-verifier".into(),
                candidate_commit,
                candidate_tree,
            })
            .unwrap();
        assert_eq!(outcome.lease.verification_receipt_id, outcome.receipt_id);
        assert_eq!(outcome.lease.main_revision, main);
        assert_eq!(
            outcome.observation,
            PublishOrderObservation::Pending {
                grant: PublishGrant {
                    receipt_id: outcome.receipt_id,
                    target_ref: "refs/heads/feature/agy".into(),
                    verification_digest: digest,
                }
            }
        );
        assert_eq!(store.active_publish().unwrap(), Some(outcome.lease));
    }

    #[test]
    fn handoff_refuses_missing_bundle_ready_input_without_promoting_lease() {
        let assignment = sample_assignment();
        let holder = assignment.coordinator_id().unwrap();
        let mut ledger = WorkspaceLedger::new(assignment.clone()).unwrap();
        ledger
            .desire(Target {
                sequence: 1,
                revision: "c".repeat(40),
            })
            .unwrap();
        let prep_lease = Uuid::new_v4();
        let _ = ledger.acquire_sync(holder, prep_lease);

        let store = MemoryPublishStore {
            holder,
            ledger: Mutex::new(ledger),
            bundle_ready_lease: None,
            recorded_receipt: Mutex::new(None),
        };
        let task = WorkspacePublishHandoffTask::new(
            assignment,
            &store,
            MemoryPublishOrders { store: &store },
        )
        .unwrap();

        let err = task
            .run(BundleVerificationCompletion {
                source_lease: prep_lease,
                verification_digest: "d".repeat(64),
                verified_by: "forge-ci-verifier".into(),
                candidate_commit: "3".repeat(40),
                candidate_tree: "4".repeat(40),
            })
            .unwrap_err();
        assert!(err.contains("missing bundle-ready"));
        assert!(store.active_publish().unwrap().is_none());
    }

    #[test]
    fn completion_rejects_invalid_digest_or_actor_before_io() {
        assert!(BundleVerificationCompletion {
            source_lease: Uuid::nil(),
            verification_digest: "a".repeat(64),
            verified_by: "forge-ci-verifier".into(),
            candidate_commit: "3".repeat(40),
            candidate_tree: "4".repeat(40),
        }
        .validate()
        .is_err());
        assert!(BundleVerificationCompletion {
            source_lease: Uuid::new_v4(),
            verification_digest: "0".repeat(64),
            verified_by: "forge-ci-verifier".into(),
            candidate_commit: "3".repeat(40),
            candidate_tree: "4".repeat(40),
        }
        .validate()
        .is_err());
        assert!(BundleVerificationCompletion {
            source_lease: Uuid::new_v4(),
            verification_digest: "a".repeat(64),
            verified_by: "   ".into(),
            candidate_commit: "3".repeat(40),
            candidate_tree: "4".repeat(40),
        }
        .validate()
        .is_err());
        assert!(BundleVerificationCompletion {
            source_lease: Uuid::new_v4(),
            verification_digest: "a".repeat(64),
            verified_by: "forge-ci-verifier".into(),
            candidate_commit: "not-a-sha".into(),
            candidate_tree: "4".repeat(40),
        }
        .validate()
        .is_err());
        assert!(BundleVerificationCompletion {
            source_lease: Uuid::new_v4(),
            verification_digest: "a".repeat(64),
            verified_by: "forge-ci-verifier".into(),
            candidate_commit: "3".repeat(40),
            candidate_tree: "not-a-sha".into(),
        }
        .validate()
        .is_err());
    }
}

impl<T: PublishStore + ?Sized> PublishStore for &T {
    fn record_verified_publish_receipt(
        &self,
        source_lease: Uuid,
        verification_digest: &str,
        verified_by: &str,
        candidate_commit: &str,
        candidate_tree: &str,
    ) -> Result<Uuid, String> {
        (**self).record_verified_publish_receipt(
            source_lease,
            verification_digest,
            verified_by,
            candidate_commit,
            candidate_tree,
        )
    }

    fn promote_verified_publish(
        &self,
        source_lease: Uuid,
        verification_receipt_id: Uuid,
    ) -> Result<PublishLease, String> {
        (**self).promote_verified_publish(source_lease, verification_receipt_id)
    }

    fn active_publish(&self) -> Result<Option<PublishLease>, String> {
        (**self).active_publish()
    }

    fn finish_publish(&self, lease: &PublishLease) -> Result<bool, String> {
        (**self).finish_publish(lease)
    }

    fn fail_publish(
        &self,
        lease: &PublishLease,
        stop: PublishStop,
    ) -> Result<PublishDisposition, String> {
        (**self).fail_publish(lease, stop)
    }
}
