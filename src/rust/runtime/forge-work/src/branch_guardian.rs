//! Candidate-bound branch guardian turn over injected Git, suite, and ledger ports.

use crate::event_delivery::{
    BranchDefectNotice, DeliveryEvent, DeliveryKind, GuardianRcPromoted, ReleaseBuildRequested,
    DELIVERY_SCHEMA_VERSION,
};
use forge_core::bridge::DispatchError;
use forge_core::ingress::{Envelope, Header, Payload};
use forge_core::io_client::IoClient;

pub mod dlq;
pub mod feature_merge;
#[cfg(feature = "worker")]
pub mod git_objects;
pub mod git_ref;
pub mod routes;
pub mod suite_runner;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchGuardianConfig {
    Main,
    Rc,
    Release,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerificationOrder {
    MainEmbeddedE2e,
    RcExternalBrowserE2e,
    ProvenanceReceipt,
}

impl VerificationOrder {
    pub fn rank(self) -> u8 {
        match self {
            Self::MainEmbeddedE2e => 2,
            Self::RcExternalBrowserE2e => 3,
            Self::ProvenanceReceipt => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RewindMode {
    TreeExactRevertCommit,
    CompareAndSwapReset,
    FastForwardReceiptOnly,
}

impl BranchGuardianConfig {
    pub fn rewind_mode(self) -> RewindMode {
        match self {
            Self::Main => RewindMode::TreeExactRevertCommit,
            Self::Rc => RewindMode::CompareAndSwapReset,
            Self::Release => RewindMode::FastForwardReceiptOnly,
        }
    }

    pub fn owned_ref(self) -> &'static str {
        match self {
            Self::Main => "refs/heads/main",
            Self::Rc => "refs/heads/rc",
            Self::Release => "refs/heads/release",
        }
    }

    pub fn order(self) -> VerificationOrder {
        match self {
            Self::Main => VerificationOrder::MainEmbeddedE2e,
            Self::Rc => VerificationOrder::RcExternalBrowserE2e,
            Self::Release => VerificationOrder::ProvenanceReceipt,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchPublished {
    pub repository: String,
    pub ref_name: String,
    pub before_oid: String,
    pub after_oid: String,
}

/// A `forge.guardian.main.excise` notice: the rc guardian's half of the
/// coordinated rollback, consumed by the main guardian.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExciseNotice {
    #[serde(with = "crate::event_delivery::uuid_wire")]
    pub defect_id: uuid::Uuid,
    pub culprit_oid: String,
    pub rc_healthy_oid: String,
    pub rc_healthy_tree_sha: String,
    pub author_agent: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revision {
    pub oid: String,
    pub tree: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub id: uuid::Uuid,
    pub healthy: Revision,
    /// The agent whose work is under evaluation. For a feature turn this is
    /// the branch author; for an rc turn it is the author recorded by the
    /// main settlement that produced the candidate.
    pub author: String,
    /// The originating feature branch (`refs/heads/feature/<agent>`),
    /// resolved by the store at claim time. The branch_defects ledger
    /// requires it (and a matching author_agent) for any defect row, so an
    /// rc turn whose claim cannot attribute the candidate must not start:
    /// there would be no persistable defect if verification failed.
    pub source_branch: Option<String>,
    /// Excise turns only: the healthy revision recorded on the defect row
    /// the claim resolved (the ledger keys defects by culprit_oid). The
    /// FSM binds the notice's tree to this record before trusting it.
    pub defect_anchor: Option<Revision>,
    /// Release turns only: the qualifying H_rc receipt, supplied by the
    /// store at claim time.
    pub qualified: Option<QualifyingReceipt>,
    /// Main turns only: highest-order open `branch_defects` record on
    /// `source_branch`, resolved by the store at claim time. When
    /// `required_order` exceeds the tier's default order, admission enters
    /// `QuarantinePrecheck` before touching `refs/heads/main`.
    pub open_defect: Option<OpenDefect>,
}

/// An open `branch_defects` row on `source_branch` gating admission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenDefect {
    pub defect_id: uuid::Uuid,
    pub required_order: VerificationOrder,
    pub repair_attempts: u16,
    pub max_attempts: u16,
    pub culprit_oid: String,
    pub repro_target: String,
}

impl OpenDefect {
    fn is_valid(&self) -> bool {
        !self.defect_id.is_nil()
            && matches!(
                self.required_order,
                VerificationOrder::MainEmbeddedE2e | VerificationOrder::RcExternalBrowserE2e
            )
            && (1..=5).contains(&self.max_attempts)
            && valid_oid(&self.culprit_oid)
            && !self.repro_target.is_empty()
            && self.repro_target.len() <= 256
    }
}

/// A settled rc promotion offered as evidence at a release claim: the
/// producing rc turn's identity and the exact candidate it qualified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QualifyingReceipt {
    pub turn_id: uuid::Uuid,
    pub candidate: Revision,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Staged {
    pub source_oid: String,
    pub head: Revision,
    pub candidate: Revision,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitRequest {
    /// Read-only staging inspection: resolves the owned ref's head and the
    /// candidate without mutating any ref. The release tier uses this
    /// because its receipt check must be able to refuse with the release
    /// ref provably unchanged.
    InspectRef {
        config: BranchGuardianConfig,
        event: BranchPublished,
        healthy: Revision,
    },
    FetchAndStage {
        config: BranchGuardianConfig,
        event: BranchPublished,
        healthy: Revision,
    },
    Promote {
        expected: Revision,
        candidate: Revision,
    },
    TreeExactRevertCommit {
        head: Revision,
        healthy_tree: String,
    },
    CompareAndSwapReset {
        expected: Revision,
        healthy: Revision,
    },
    MergeTreeRevert {
        head: Revision,
        culprit_oid: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitResponse {
    Staged(Staged),
    Observed(Revision),
    /// Result of an in-memory merge-tree revert: the resulting tree when the
    /// revert applied cleanly, `None` when it conflicted.
    MergeTree {
        tree: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verify {
    pub candidate: Revision,
    pub order: VerificationOrder,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateFailure {
    pub repro_target: String,
    pub summary: String,
    pub artifact_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub verified: Verify,
    pub outcome: Result<(), GateFailure>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Echo,
    Promoted(Revision),
    Quarantined {
        restored: Revision,
        failure: GateFailure,
    },
    Excised {
        restored: Revision,
    },
    Refused {
        reason: RefusalReason,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalReason {
    NoQualifyingReceipt,
    ReceiptMismatch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub stream: &'static str,
    pub subject: String,
    pub payload: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreRequest {
    Claim {
        config: BranchGuardianConfig,
        event: BranchPublished,
    },
    Settle {
        turn: Turn,
        event: BranchPublished,
        decision: Decision,
        notifications: Vec<Notification>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreResponse {
    Claimed(Turn),
    Settled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardianError {
    Unsupported,
    InvalidEvent,
    Port,
    Contract,
}

pub type GitRefPort<'a> =
    dyn IoClient<Request = GitRequest, Response = GitResponse, Error = GuardianError> + 'a;
pub type SuiteRunnerPort<'a> =
    dyn IoClient<Request = Verify, Response = Receipt, Error = GuardianError> + 'a;
pub type GuardianStorePort<'a> =
    dyn IoClient<Request = StoreRequest, Response = StoreResponse, Error = GuardianError> + 'a;

pub struct BranchGuardian<'a> {
    repository: &'a str,
    project_alias: &'a str,
    config: BranchGuardianConfig,
    git: &'a GitRefPort<'a>,
    suites: &'a SuiteRunnerPort<'a>,
    store: &'a GuardianStorePort<'a>,
}

impl<'a> BranchGuardian<'a> {
    pub fn new(
        repository: &'a str,
        project_alias: &'a str,
        config: BranchGuardianConfig,
        git: &'a GitRefPort<'a>,
        suites: &'a SuiteRunnerPort<'a>,
        store: &'a GuardianStorePort<'a>,
    ) -> Self {
        Self {
            repository,
            project_alias,
            config,
            git,
            suites,
            store,
        }
    }

    pub fn evaluate(&self, event: BranchPublished) -> Result<Decision, GuardianError> {
        if self.config == BranchGuardianConfig::Release {
            return self.evaluate_release(event);
        }
        let feature_author = match self.config {
            BranchGuardianConfig::Main => {
                let author = event.ref_name.strip_prefix("refs/heads/feature/");
                let Some(author @ ("agy" | "codex" | "grok" | "muse")) = author else {
                    return Err(GuardianError::InvalidEvent);
                };
                Some(author.to_owned())
            }
            BranchGuardianConfig::Rc => {
                if event.ref_name != "refs/heads/main" {
                    return Err(GuardianError::InvalidEvent);
                }
                None
            }
            BranchGuardianConfig::Release => unreachable!(),
        };
        if event.repository != self.repository
            || !valid_oid(&event.before_oid)
            || !valid_oid(&event.after_oid)
            || event.after_oid == "0000000000000000000000000000000000000000"
        {
            return Err(GuardianError::InvalidEvent);
        }
        let StoreResponse::Claimed(turn) = self.dispatch(StoreRequest::Claim {
            config: self.config,
            event: event.clone(),
        })?
        else {
            return Err(GuardianError::Contract);
        };
        let author = match feature_author {
            Some(author) => author,
            None => {
                if !matches!(turn.author.as_str(), "agy" | "codex" | "grok" | "muse")
                    || turn.source_branch.as_deref()
                        != Some(format!("refs/heads/feature/{}", turn.author).as_str())
                {
                    return Err(GuardianError::Contract);
                }
                turn.author.clone()
            }
        };
        if turn.id.is_nil() || !valid_oid(&turn.healthy.oid) || !valid_oid(&turn.healthy.tree) {
            return Err(GuardianError::Contract);
        }
        if let Some(defect) = &turn.open_defect {
            if !defect.is_valid() {
                return Err(GuardianError::Contract);
            }
        }
        let precheck_defect = match (self.config, turn.open_defect.as_ref()) {
            (BranchGuardianConfig::Main, Some(defect))
                if defect.required_order.rank() > self.config.order().rank() =>
            {
                Some(defect)
            }
            _ => None,
        };
        let mut prechecked_tree = None;
        if let Some(defect) = precheck_defect {
            let GitResponse::Staged(inspected) = self.git.execute(GitRequest::InspectRef {
                config: self.config,
                event: event.clone(),
                healthy: turn.healthy.clone(),
            })?
            else {
                return Err(GuardianError::Contract);
            };
            if inspected.source_oid != event.after_oid
                || [&inspected.head, &inspected.candidate]
                    .iter()
                    .any(|revision| !valid_oid(&revision.oid) || !valid_oid(&revision.tree))
            {
                return Err(GuardianError::Contract);
            }
            if inspected.candidate.oid == turn.healthy.oid
                || (inspected.candidate.tree == turn.healthy.tree
                    && inspected.head.tree == turn.healthy.tree)
            {
                self.settle(turn, event, Decision::Echo, Vec::new())?;
                return Ok(Decision::Echo);
            }
            let precheck = Verify {
                candidate: inspected.candidate.clone(),
                order: defect.required_order,
            };
            let receipt = self.suites.execute(precheck.clone())?;
            if receipt.verified != precheck {
                return Err(GuardianError::Contract);
            }
            if let Err(failure) = receipt.outcome {
                if !valid_gate_failure(&failure) {
                    return Err(GuardianError::Contract);
                }
                let next_attempts = defect.repair_attempts.saturating_add(1);
                let escalated_to_pool = next_attempts >= defect.max_attempts;
                let attempt_remaining = defect.max_attempts.saturating_sub(next_attempts);
                let target = if escalated_to_pool {
                    "unclaimed"
                } else {
                    author.as_str()
                };
                let notice = Self::notification(
                    &turn,
                    b"defect",
                    DeliveryKind::BranchDefectNotice(BranchDefectNotice {
                        tier: "rc".into(),
                        target: target.into(),
                        defect_id: defect.defect_id,
                        culprit_oid: defect.culprit_oid.clone(),
                        candidate_oid: Some(event.after_oid.clone()),
                        candidate_tree_sha: Some(inspected.candidate.tree),
                        healthy_anchor_oid: turn.healthy.oid.clone(),
                        source_branch: event.ref_name.clone(),
                        repro_target: failure.repro_target.clone(),
                        failure_artifact_sha256: failure.artifact_sha256.clone(),
                        repair_attempts: Some(next_attempts),
                        attempt_remaining,
                        status: Some(
                            if escalated_to_pool {
                                "unclaimed_pool"
                            } else {
                                "open"
                            }
                            .into(),
                        ),
                    }),
                )?;
                let decision = Decision::Quarantined {
                    restored: inspected.head,
                    failure,
                };
                self.settle(turn, event, decision.clone(), vec![notice])?;
                return Ok(decision);
            }
            prechecked_tree = Some(inspected.candidate.tree);
        }
        let GitResponse::Staged(staged) = self.git.execute(GitRequest::FetchAndStage {
            config: self.config,
            event: event.clone(),
            healthy: turn.healthy.clone(),
        })?
        else {
            return Err(GuardianError::Contract);
        };
        if staged.source_oid != event.after_oid
            || [&staged.head, &staged.candidate]
                .iter()
                .any(|revision| !valid_oid(&revision.oid) || !valid_oid(&revision.tree))
        {
            return Err(GuardianError::Contract);
        }
        if prechecked_tree.is_some_and(|tree| tree != staged.candidate.tree) {
            let decision = Decision::Refused {
                reason: RefusalReason::ReceiptMismatch,
            };
            self.settle(turn, event, decision.clone(), Vec::new())?;
            return Ok(decision);
        }
        let (decision, notifications) = self.decide(&turn, staged, &author, &event)?;
        self.settle(turn, event, decision.clone(), notifications)?;
        Ok(decision)
    }

    /// Verify a checked, already landed main revision through the same Order-2
    /// guard used by the main guardian. The exact merged head is the CAS fence.
    pub fn verify_landed_main(
        &self,
        ready: &crate::event_delivery::WorkspacePrReady,
        main: &feature_merge::MergedMain,
        claim: impl FnOnce(&BranchPublished) -> Result<Turn, GuardianError>,
    ) -> Result<(), GuardianError> {
        if self.config != BranchGuardianConfig::Main
            || ready.validate().is_err()
            || ready.workspace.project != self.project_alias
            || !valid_oid(&main.previous_oid)
            || !valid_oid(&main.revision.oid)
            || !valid_oid(&main.revision.tree)
        {
            return Err(GuardianError::InvalidEvent);
        }
        let source = BranchPublished {
            repository: self.repository.to_owned(),
            ref_name: format!("refs/heads/{}", ready.workspace.branch),
            before_oid: main.previous_oid.clone(),
            after_oid: main.revision.oid.clone(),
        };
        let turn = claim(&source)?;
        let author = &ready.workspace.agent;
        if &turn.author != author
            || turn.source_branch.as_deref() != Some(source.ref_name.as_str())
            || turn.healthy.oid != main.previous_oid
            || turn
                .open_defect
                .as_ref()
                .is_some_and(|defect| defect.required_order.rank() > self.config.order().rank())
        {
            return Err(GuardianError::Contract);
        }
        let staged = Staged {
            source_oid: source.after_oid.clone(),
            head: main.revision.clone(),
            candidate: main.revision.clone(),
        };
        let (decision, notifications) = self.decide(&turn, staged, author, &source)?;
        if let Decision::Quarantined { restored, .. } = &decision {
            let observed = self.observe(GitRequest::Promote {
                expected: main.revision.clone(),
                candidate: restored.clone(),
            })?;
            if &observed != restored {
                return Err(GuardianError::Contract);
            }
        }
        self.settle(turn, source, decision, notifications)
    }

    /// Release promotion: no suite runs at this tier. The promoter advances
    /// `refs/heads/release` only when the store's claim carries a qualifying
    /// H_rc receipt for exactly the staged rc candidate, and emits
    /// a publisher build request only after the fast-forward lands.
    pub fn evaluate_release(&self, event: BranchPublished) -> Result<Decision, GuardianError> {
        if self.config != BranchGuardianConfig::Release {
            return Err(GuardianError::Unsupported);
        }
        if event.ref_name != "refs/heads/rc"
            || event.repository != self.repository
            || !valid_oid(&event.before_oid)
            || !valid_oid(&event.after_oid)
            || event.after_oid == "0000000000000000000000000000000000000000"
        {
            return Err(GuardianError::InvalidEvent);
        }
        let StoreResponse::Claimed(turn) = self.dispatch(StoreRequest::Claim {
            config: self.config,
            event: event.clone(),
        })?
        else {
            return Err(GuardianError::Contract);
        };
        let GitResponse::Staged(staged) = self.git.execute(GitRequest::InspectRef {
            config: self.config,
            event: event.clone(),
            healthy: turn.healthy.clone(),
        })?
        else {
            return Err(GuardianError::Contract);
        };
        if turn.id.is_nil()
            || staged.source_oid != event.after_oid
            || [&staged.head, &staged.candidate, &turn.healthy]
                .iter()
                .any(|revision| !valid_oid(&revision.oid) || !valid_oid(&revision.tree))
        {
            return Err(GuardianError::Contract);
        }
        let Some(qualified) = &turn.qualified else {
            let decision = Decision::Refused {
                reason: RefusalReason::NoQualifyingReceipt,
            };
            self.settle(turn, event, decision.clone(), Vec::new())?;
            return Ok(decision);
        };
        if qualified.candidate != staged.candidate {
            let decision = Decision::Refused {
                reason: RefusalReason::ReceiptMismatch,
            };
            self.settle(turn, event, decision.clone(), Vec::new())?;
            return Ok(decision);
        }
        let observed = self.observe(GitRequest::Promote {
            expected: staged.head,
            candidate: staged.candidate.clone(),
        })?;
        if observed != staged.candidate {
            return Err(GuardianError::Contract);
        }
        let notice = Self::notification(
            &turn,
            b"release_build",
            DeliveryKind::ReleaseBuildRequested(ReleaseBuildRequested {
                candidate_oid: observed.oid.clone(),
                candidate_tree_sha: observed.tree.clone(),
                receipt_turn_id: qualified.turn_id,
            }),
        )?;
        let decision = Decision::Promoted(observed);
        self.settle(turn, event, decision.clone(), vec![notice])?;
        Ok(decision)
    }

    /// Coordinated rollback, main side: consume a `forge.guardian.main.excise`
    /// notice after an rc failure and remove the culprit commit from main.
    /// Tip case restores the rc-healthy tree directly; the post-commit case
    /// first tries an in-memory merge-tree revert verified at Order 2 and
    /// falls back to the rc-healthy tree atop the current head.
    pub fn evaluate_excise(&self, excise: ExciseNotice) -> Result<Decision, GuardianError> {
        if self.config != BranchGuardianConfig::Main {
            return Err(GuardianError::Unsupported);
        }
        if excise.defect_id.is_nil()
            || !valid_oid(&excise.culprit_oid)
            || !valid_oid(&excise.rc_healthy_oid)
            || !valid_oid(&excise.rc_healthy_tree_sha)
            || !matches!(
                excise.author_agent.as_str(),
                "agy" | "codex" | "grok" | "muse" | "unclaimed"
            )
        {
            return Err(GuardianError::InvalidEvent);
        }
        let event = BranchPublished {
            repository: self.repository.to_owned(),
            ref_name: "refs/heads/main".to_owned(),
            before_oid: excise.rc_healthy_oid.clone(),
            after_oid: excise.culprit_oid.clone(),
        };
        let StoreResponse::Claimed(turn) = self.dispatch(StoreRequest::Claim {
            config: self.config,
            event: event.clone(),
        })?
        else {
            return Err(GuardianError::Contract);
        };
        let recorded_anchor = Revision {
            oid: excise.rc_healthy_oid.clone(),
            tree: excise.rc_healthy_tree_sha.clone(),
        };
        if turn.defect_anchor.as_ref() != Some(&recorded_anchor) {
            return Err(GuardianError::Contract);
        }
        let GitResponse::Staged(staged) = self.git.execute(GitRequest::FetchAndStage {
            config: self.config,
            event: event.clone(),
            healthy: turn.healthy.clone(),
        })?
        else {
            return Err(GuardianError::Contract);
        };
        if turn.id.is_nil()
            || staged.source_oid != excise.culprit_oid
            || [&staged.head, &staged.candidate, &turn.healthy]
                .iter()
                .any(|revision| !valid_oid(&revision.oid) || !valid_oid(&revision.tree))
        {
            return Err(GuardianError::Contract);
        }
        let restored = if staged.head.oid == excise.culprit_oid {
            self.restore_tree(&staged.head, &excise.rc_healthy_tree_sha)?
        } else {
            match self.git.execute(GitRequest::MergeTreeRevert {
                head: staged.head.clone(),
                culprit_oid: excise.culprit_oid.clone(),
            })? {
                GitResponse::MergeTree { tree: Some(tree) } => {
                    let candidate = self.restore_tree(&staged.head, &tree)?;
                    let verified = Verify {
                        candidate: candidate.clone(),
                        order: VerificationOrder::MainEmbeddedE2e,
                    };
                    let receipt = self.suites.execute(verified.clone())?;
                    if receipt.verified != verified {
                        return Err(GuardianError::Contract);
                    }
                    match receipt.outcome {
                        Ok(()) => candidate,
                        Err(_) => self.restore_tree(&staged.head, &excise.rc_healthy_tree_sha)?,
                    }
                }
                GitResponse::MergeTree { tree: None } => {
                    self.restore_tree(&staged.head, &excise.rc_healthy_tree_sha)?
                }
                _ => return Err(GuardianError::Contract),
            }
        };
        let observed = self.observe(GitRequest::Promote {
            expected: staged.head,
            candidate: restored.clone(),
        })?;
        if observed != restored {
            return Err(GuardianError::Contract);
        }
        let wake = self.wake_notification(&turn)?;
        let decision = Decision::Excised { restored: observed };
        self.settle(turn, event, decision.clone(), vec![wake])?;
        Ok(decision)
    }

    fn restore_tree(&self, head: &Revision, tree: &str) -> Result<Revision, GuardianError> {
        let restored = self.observe(GitRequest::TreeExactRevertCommit {
            head: head.clone(),
            healthy_tree: tree.to_owned(),
        })?;
        if !valid_oid(&restored.oid) || restored.tree != tree || restored.oid == head.oid {
            return Err(GuardianError::Contract);
        }
        Ok(restored)
    }

    fn wake_notification(&self, turn: &Turn) -> Result<Notification, GuardianError> {
        Self::notification(
            turn,
            b"workspace_wake",
            DeliveryKind::WorkspaceWake {
                project: self.project_alias.to_owned(),
            },
        )
    }

    fn notification(
        turn: &Turn,
        identity: &[u8],
        kind: DeliveryKind,
    ) -> Result<Notification, GuardianError> {
        let wake = DeliveryEvent {
            schema_version: DELIVERY_SCHEMA_VERSION,
            event_id: uuid::Uuid::new_v5(&turn.id, identity),
            kind,
        };
        let payload = wake.to_payload().map_err(|_| GuardianError::Contract)?;
        Ok(Notification {
            stream: wake.stream(),
            subject: wake.subject(),
            payload,
        })
    }

    fn settle(
        &self,
        turn: Turn,
        event: BranchPublished,
        decision: Decision,
        notifications: Vec<Notification>,
    ) -> Result<(), GuardianError> {
        let result = self.dispatch(StoreRequest::Settle {
            turn,
            event,
            decision,
            notifications,
        })?;
        if result != StoreResponse::Settled {
            return Err(GuardianError::Contract);
        }
        Ok(())
    }

    fn decide(
        &self,
        turn: &Turn,
        staged: Staged,
        author: &str,
        source: &BranchPublished,
    ) -> Result<(Decision, Vec<Notification>), GuardianError> {
        if staged.candidate.oid == turn.healthy.oid
            || (staged.candidate.tree == turn.healthy.tree && staged.head.tree == turn.healthy.tree)
        {
            return Ok((Decision::Echo, Vec::new()));
        }
        let verified = Verify {
            candidate: staged.candidate.clone(),
            order: self.config.order(),
        };
        let receipt = self.suites.execute(verified.clone())?;
        if receipt.verified != verified {
            return Err(GuardianError::Contract);
        }
        let (decision, notices) = match receipt.outcome {
            Ok(()) => {
                let observed = self.observe(GitRequest::Promote {
                    expected: staged.head,
                    candidate: staged.candidate.clone(),
                })?;
                if observed != staged.candidate {
                    return Err(GuardianError::Contract);
                }
                let notice = match self.config {
                    BranchGuardianConfig::Main => self.wake_notification(turn)?,
                    BranchGuardianConfig::Rc => Self::notification(
                        turn,
                        b"rc_promoted",
                        DeliveryKind::GuardianRcPromoted(GuardianRcPromoted {
                            turn_id: turn.id,
                            candidate_oid: observed.oid.clone(),
                            candidate_tree_sha: observed.tree.clone(),
                        }),
                    )?,
                    BranchGuardianConfig::Release => return Err(GuardianError::Unsupported),
                };
                (Decision::Promoted(observed), vec![notice])
            }
            Err(failure) => {
                if !valid_gate_failure(&failure) {
                    return Err(GuardianError::Contract);
                }
                let defect_id = uuid::Uuid::new_v5(&turn.id, b"branch_defect");
                let defect_source = match self.config {
                    BranchGuardianConfig::Main => source.ref_name.clone(),
                    BranchGuardianConfig::Rc => {
                        turn.source_branch.clone().ok_or(GuardianError::Contract)?
                    }
                    BranchGuardianConfig::Release => return Err(GuardianError::Unsupported),
                };
                let tier = match self.config {
                    BranchGuardianConfig::Main => "main",
                    BranchGuardianConfig::Rc => "rc",
                    BranchGuardianConfig::Release => return Err(GuardianError::Unsupported),
                };
                let defect = Self::notification(
                    turn,
                    b"defect",
                    DeliveryKind::BranchDefectNotice(BranchDefectNotice {
                        tier: tier.into(),
                        target: author.to_owned(),
                        defect_id,
                        culprit_oid: source.after_oid.clone(),
                        candidate_oid: None,
                        candidate_tree_sha: None,
                        healthy_anchor_oid: turn.healthy.oid.clone(),
                        source_branch: defect_source,
                        repro_target: failure.repro_target.clone(),
                        failure_artifact_sha256: failure.artifact_sha256.clone(),
                        repair_attempts: None,
                        attempt_remaining: 3,
                        status: None,
                    }),
                )?;
                match self.config {
                    BranchGuardianConfig::Main => {
                        let restored = self.restore_tree(&staged.head, &turn.healthy.tree)?;
                        (Decision::Quarantined { restored, failure }, vec![defect])
                    }
                    BranchGuardianConfig::Rc => {
                        let restored = self.observe(GitRequest::CompareAndSwapReset {
                            expected: staged.head.clone(),
                            healthy: turn.healthy.clone(),
                        })?;
                        if restored != turn.healthy {
                            return Err(GuardianError::Contract);
                        }
                        let excise = Self::notification(
                            turn,
                            b"main_excise",
                            DeliveryKind::GuardianMainExcise(ExciseNotice {
                                defect_id,
                                culprit_oid: source.after_oid.clone(),
                                rc_healthy_oid: turn.healthy.oid.clone(),
                                rc_healthy_tree_sha: turn.healthy.tree.clone(),
                                author_agent: author.to_owned(),
                            }),
                        )?;
                        (
                            Decision::Quarantined { restored, failure },
                            vec![defect, excise],
                        )
                    }
                    BranchGuardianConfig::Release => return Err(GuardianError::Unsupported),
                }
            }
        };
        Ok((decision, notices))
    }

    fn dispatch(&self, request: StoreRequest) -> Result<StoreResponse, GuardianError> {
        let bridge = routes::turn_bridge().map_err(|_| GuardianError::Contract)?;
        let header = Header::new(request.kind().route(), uuid::Uuid::new_v4().to_string())
            .map_err(|_| GuardianError::Contract)?;
        let context = routes::TurnContext {
            principal: routes::GUARDIAN_PRINCIPAL,
            store: self.store,
        };
        bridge
            .dispatch(Envelope::new(header, request), &context)
            .map(|reply| reply.payload)
            .map_err(|error| match error {
                DispatchError::Handler(error) => error,
                _ => GuardianError::Contract,
            })
    }

    fn observe(&self, request: GitRequest) -> Result<Revision, GuardianError> {
        let GitResponse::Observed(revision) = self.git.execute(request)? else {
            return Err(GuardianError::Contract);
        };
        Ok(revision)
    }
}

fn valid_gate_failure(failure: &GateFailure) -> bool {
    !failure.repro_target.is_empty()
        && failure.repro_target.len() <= 256
        && !failure.summary.is_empty()
        && failure.summary.len() <= 4096
        && valid_hex(&failure.artifact_sha256, 64)
}

fn valid_oid(oid: &str) -> bool {
    valid_hex(oid, 40)
}

fn valid_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(test)]
mod ports_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod tier_fixture;
#[cfg(test)]
mod turn_fixture;

#[cfg(test)]
#[test]
fn release_promotion_settles_only_a_typed_build_request() {
    use turn_fixture::Double;

    let candidate = Revision {
        oid: "c".repeat(40),
        tree: "d".repeat(40),
    };
    let healthy = Revision {
        oid: "a".repeat(40),
        tree: "b".repeat(40),
    };
    let receipt_id = uuid::Uuid::from_u128(17);
    let turn = Turn {
        id: uuid::Uuid::from_u128(18),
        healthy: healthy.clone(),
        author: "unclaimed".into(),
        source_branch: None,
        defect_anchor: None,
        qualified: Some(QualifyingReceipt {
            turn_id: receipt_id,
            candidate: candidate.clone(),
        }),
        open_defect: None,
    };
    let store = Double::new(|request| match request {
        StoreRequest::Claim {
            config: BranchGuardianConfig::Release,
            ..
        } => Ok(StoreResponse::Claimed(turn.clone())),
        StoreRequest::Settle {
            decision: Decision::Promoted(revision),
            notifications,
            ..
        } => {
            assert_eq!(revision, candidate);
            let [notification] = notifications.as_slice() else {
                panic!("expected exactly one release promotion notification");
            };
            let event = DeliveryEvent::from_payload(&notification.payload).unwrap();
            assert_eq!(
                notification.subject,
                crate::event_delivery::RELEASE_BUILD_REQUESTED_SUBJECT
            );
            assert_eq!(event.subject(), notification.subject);
            assert_eq!(event.stream(), notification.stream);
            assert_eq!(
                event.kind,
                DeliveryKind::ReleaseBuildRequested(ReleaseBuildRequested {
                    candidate_oid: candidate.oid.clone(),
                    candidate_tree_sha: candidate.tree.clone(),
                    receipt_turn_id: receipt_id,
                })
            );
            Ok(StoreResponse::Settled)
        }
        other => panic!("unexpected store effect: {other:?}"),
    });
    let git = Double::new(|request| match request {
        GitRequest::InspectRef { .. } => Ok(GitResponse::Staged(Staged {
            source_oid: candidate.oid.clone(),
            head: healthy.clone(),
            candidate: candidate.clone(),
        })),
        GitRequest::Promote {
            expected,
            candidate: tested,
        } => {
            assert_eq!(expected, healthy);
            assert_eq!(tested, candidate);
            Ok(GitResponse::Observed(tested))
        }
        other => panic!("unexpected git effect: {other:?}"),
    });
    let suite = Double::new(|_: Verify| panic!("release must use recorded RC verification"));
    let guardian = BranchGuardian::new(
        "forge/homelab",
        "homelab",
        BranchGuardianConfig::Release,
        &git,
        &suite,
        &store,
    );
    assert_eq!(
        guardian.evaluate_release(BranchPublished {
            repository: "forge/homelab".into(),
            ref_name: "refs/heads/rc".into(),
            before_oid: healthy.oid.clone(),
            after_oid: candidate.oid.clone(),
        }),
        Ok(Decision::Promoted(candidate))
    );
}
