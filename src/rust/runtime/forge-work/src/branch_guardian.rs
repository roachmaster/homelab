//! Candidate-bound branch guardian turn over injected Git, suite, and ledger ports.

use crate::event_delivery::{DeliveryEvent, DeliveryKind, DELIVERY_SCHEMA_VERSION};
use forge_core::bridge::DispatchError;
use forge_core::ingress::{Envelope, Header, Payload};
use forge_core::io_client::IoClient;

#[cfg(feature = "worker")]
pub mod git_objects;
pub mod routes;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchGuardianConfig {
    Main,
    Rc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerificationOrder {
    MainEmbeddedE2e,
    RcExternalBrowserE2e,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RewindMode {
    TreeExactRevertCommit,
    CompareAndSwapReset,
}

impl BranchGuardianConfig {
    pub fn rewind_mode(self) -> RewindMode {
        match self {
            Self::Main => RewindMode::TreeExactRevertCommit,
            Self::Rc => RewindMode::CompareAndSwapReset,
        }
    }

    pub fn owned_ref(self) -> &'static str {
        match self {
            Self::Main => "refs/heads/main",
            Self::Rc => "refs/heads/rc",
        }
    }

    pub fn order(self) -> VerificationOrder {
        match self {
            Self::Main => VerificationOrder::MainEmbeddedE2e,
            Self::Rc => VerificationOrder::RcExternalBrowserE2e,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revision {
    pub oid: String,
    pub tree: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub id: uuid::Uuid,
    pub healthy: Revision,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Staged {
    pub source_oid: String,
    pub head: Revision,
    pub candidate: Revision,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitRequest {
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitResponse {
    Staged(Staged),
    Observed(Revision),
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
        notification: Option<Notification>,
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
        if self.config != BranchGuardianConfig::Main {
            return Err(GuardianError::Unsupported);
        }
        let author = event.ref_name.strip_prefix("refs/heads/feature/");
        let Some(author @ ("agy" | "codex" | "grok" | "muse")) = author else {
            return Err(GuardianError::InvalidEvent);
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
        let GitResponse::Staged(staged) = self.git.execute(GitRequest::FetchAndStage {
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
        let (decision, notification) = self.decide(&turn, staged, author, &event)?;
        let result = self.dispatch(StoreRequest::Settle {
            turn,
            event,
            decision: decision.clone(),
            notification,
        })?;
        if result != StoreResponse::Settled {
            return Err(GuardianError::Contract);
        }
        Ok(decision)
    }

    fn decide(
        &self,
        turn: &Turn,
        staged: Staged,
        author: &str,
        source: &BranchPublished,
    ) -> Result<(Decision, Option<Notification>), GuardianError> {
        if staged.candidate.tree == turn.healthy.tree && staged.head.tree == turn.healthy.tree {
            return Ok((Decision::Echo, None));
        }
        let verified = Verify {
            candidate: staged.candidate.clone(),
            order: self.config.order(),
        };
        let receipt = self.suites.execute(verified.clone())?;
        if receipt.verified != verified {
            return Err(GuardianError::Contract);
        }
        let (decision, notice) = match receipt.outcome {
            Ok(()) => {
                let wake = DeliveryEvent {
                    schema_version: DELIVERY_SCHEMA_VERSION,
                    event_id: uuid::Uuid::new_v5(&turn.id, b"workspace_wake"),
                    kind: DeliveryKind::WorkspaceWake {
                        project: self.project_alias.to_owned(),
                    },
                };
                let payload = wake.to_payload().map_err(|_| GuardianError::Contract)?;
                let observed = self.observe(GitRequest::Promote {
                    expected: staged.head,
                    candidate: staged.candidate.clone(),
                })?;
                if observed != staged.candidate {
                    return Err(GuardianError::Contract);
                }
                (
                    Decision::Promoted(observed),
                    Notification {
                        stream: wake.stream(),
                        subject: wake.subject(),
                        payload,
                    },
                )
            }
            Err(failure) => {
                if failure.repro_target.is_empty()
                    || failure.repro_target.len() > 256
                    || failure.summary.is_empty()
                    || failure.summary.len() > 4096
                    || !valid_hex(&failure.artifact_sha256, 64)
                {
                    return Err(GuardianError::Contract);
                }
                let defect_id = uuid::Uuid::new_v5(&turn.id, b"branch_defect");
                let payload = serde_json::to_vec(&serde_json::json!({
                    "defect_id": defect_id.to_string(),
                    "culprit_oid": source.after_oid,
                    "healthy_anchor_oid": turn.healthy.oid,
                    "source_branch": source.ref_name,
                    "repro_target": failure.repro_target,
                    "failure_artifact_sha256": failure.artifact_sha256,
                    "attempt_remaining": 3,
                }))
                .map_err(|_| GuardianError::Contract)?;
                let restored = self.observe(GitRequest::TreeExactRevertCommit {
                    head: staged.head.clone(),
                    healthy_tree: turn.healthy.tree.clone(),
                })?;
                if !valid_oid(&restored.oid)
                    || restored.tree != turn.healthy.tree
                    || restored.oid == staged.head.oid
                {
                    return Err(GuardianError::Contract);
                }
                (
                    Decision::Quarantined { restored, failure },
                    Notification {
                        stream: "FORGE_DEFECTS",
                        subject: format!("forge.defects.main.{author}"),
                        payload,
                    },
                )
            }
        };
        Ok((decision, Some(notice)))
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
mod tests;

#[cfg(test)]
mod turn_fixture;
