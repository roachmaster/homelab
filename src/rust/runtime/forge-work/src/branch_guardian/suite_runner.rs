//! Production `SuiteRunnerPort` wiring Order-2 (embedded E2E) and Order-3
//! (`charts/forge-rc-smoke` Job with full 40-hex `sourceCommit`) verification
//! for both the `rc` tier and `main` tier `QuarantinePrecheck` (Slice 6).

use super::{
    routes::GUARDIAN_PRINCIPAL, valid_gate_failure, valid_oid, GateFailure, GuardianError, Receipt,
    Revision, VerificationOrder, Verify,
};
use forge_core::bridge::{Bridge, DuplicateRoute, RegistryBuilder};
use forge_core::ingress::{AdmissionDenied, AdmissionPolicy, Header, Payload, RouteKey};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};

/// Canonical front-door destination for host-side `forge-rc-smoke` execution.
pub const RC_SMOKE_RUN_DESTINATION: &str = "guardian.rc_smoke.run";
pub const RC_SMOKE_RUN_KIND: &str = "guardian_rc_smoke_run";
pub const MAX_RC_SMOKE_DISPATCH_BYTES: usize = 16 * 1024;

/// Order-2 verification request targeting the embedded main E2E verifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Order2VerifyRequest {
    pub candidate: Revision,
}

/// Deterministic Order-3 verification job order targeting `charts/forge-rc-smoke`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RcSmokeJobOrder {
    pub release_name: String,
    pub namespace: String,
    /// Full 40-hex lowercase commit SHA passed to `forge-rc-smoke`'s `sourceCommit`.
    pub source_commit: String,
    /// Full 40-hex lowercase tree SHA bound to `source_commit`.
    pub candidate_tree: String,
    /// Absolute node path to the candidate source checkout.
    pub source_path: String,
    /// Owner ID passed to `forge-rc-smoke` (`ownerId`).
    pub owner_id: String,
    /// Optional prebuilt smoke binary host path (`smokeBinaryPath`).
    pub smoke_binary_path: Option<String>,
    /// Calling tier label (`rc` or `main_precheck`).
    pub tier_label: String,
}

impl RcSmokeJobOrder {
    /// Enforce the exact static contract of `charts/forge-rc-smoke/templates/job.yaml`.
    pub fn validate(&self) -> Result<(), GuardianError> {
        let valid_release = !self.release_name.is_empty()
            && self.release_name.len() <= 53
            && self
                .release_name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !self.release_name.starts_with('-')
            && !self.release_name.ends_with('-');
        let valid_ns = self.namespace == "cicd"
            || (self.namespace.starts_with("forge-rc-smoke-")
                && self.namespace.ends_with("-fixture")
                && self.namespace.len() > "forge-rc-smoke--fixture".len());
        let valid_source_path =
            self.source_path.starts_with('/') && !self.source_path.contains("..");
        let valid_binary = self
            .smoke_binary_path
            .as_deref()
            .is_none_or(|p| p.starts_with('/') && !p.contains(".."));
        let valid_owner = !self.owner_id.trim().is_empty() && self.owner_id.len() <= 128;
        let valid_tier = matches!(self.tier_label.as_str(), "rc" | "main_precheck");
        if !valid_release
            || !valid_ns
            || !valid_oid(&self.source_commit)
            || !valid_oid(&self.candidate_tree)
            || !valid_source_path
            || !valid_binary
            || !valid_owner
            || !valid_tier
        {
            return Err(GuardianError::Contract);
        }
        Ok(())
    }
}

/// Configuration used by `GuardianSuiteRunner` to build Order-3 `forge-rc-smoke` orders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RcSmokeDispatchConfig {
    pub namespace: String,
    pub source_path: String,
    pub owner_id: String,
    pub smoke_binary_path: Option<String>,
    pub tier_label: String,
}

impl RcSmokeDispatchConfig {
    pub fn for_rc(
        source_path: impl Into<String>,
        owner_id: impl Into<String>,
        smoke_binary_path: Option<String>,
    ) -> Self {
        Self {
            namespace: "cicd".into(),
            source_path: source_path.into(),
            owner_id: owner_id.into(),
            smoke_binary_path,
            tier_label: "rc".into(),
        }
    }

    pub fn for_main_precheck(
        source_path: impl Into<String>,
        owner_id: impl Into<String>,
        smoke_binary_path: Option<String>,
    ) -> Self {
        Self {
            namespace: "cicd".into(),
            source_path: source_path.into(),
            owner_id: owner_id.into(),
            smoke_binary_path,
            tier_label: "main_precheck".into(),
        }
    }

    pub fn build_order(&self, candidate: &Revision) -> Result<RcSmokeJobOrder, GuardianError> {
        if !valid_oid(&candidate.oid) || !valid_oid(&candidate.tree) {
            return Err(GuardianError::Contract);
        }
        let short = &candidate.oid[..12];
        let tag = if self.tier_label == "main_precheck" {
            "precheck"
        } else {
            "rc"
        };
        let order = RcSmokeJobOrder {
            release_name: format!("forge-rc-smoke-{tag}-{short}"),
            namespace: self.namespace.clone(),
            source_commit: candidate.oid.clone(),
            candidate_tree: candidate.tree.clone(),
            source_path: self.source_path.clone(),
            owner_id: self.owner_id.clone(),
            smoke_binary_path: self.smoke_binary_path.clone(),
            tier_label: self.tier_label.clone(),
        };
        order.validate()?;
        Ok(order)
    }
}

/// Structured outcome returned by either the Order-2 verifier or the Order-3 `forge-rc-smoke` port.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SuiteOutcome {
    Pass,
    Fail {
        repro_target: String,
        summary: String,
        artifact_sha256: String,
    },
}

impl SuiteOutcome {
    pub fn into_receipt_outcome(self) -> Result<Result<(), GateFailure>, GuardianError> {
        match self {
            Self::Pass => Ok(Ok(())),
            Self::Fail {
                repro_target,
                summary,
                artifact_sha256,
            } => {
                let failure = GateFailure {
                    repro_target,
                    summary,
                    artifact_sha256,
                };
                if !valid_gate_failure(&failure) {
                    return Err(GuardianError::Contract);
                }
                Ok(Err(failure))
            }
        }
    }
}

/// Production `SuiteRunnerPort` routing:
/// - `VerificationOrder::MainEmbeddedE2e` -> `order2`
/// - `VerificationOrder::RcExternalBrowserE2e` -> `order3` (`forge-rc-smoke` Job order,
///   used by BOTH the `rc` tier AND `main`'s `QuarantinePrecheck`)
/// - `VerificationOrder::ProvenanceReceipt` -> `Err(GuardianError::Unsupported)`
pub struct GuardianSuiteRunner<O2, O3> {
    rc_smoke_config: RcSmokeDispatchConfig,
    order2: O2,
    order3: O3,
}

impl<O2, O3> GuardianSuiteRunner<O2, O3> {
    pub fn new(rc_smoke_config: RcSmokeDispatchConfig, order2: O2, order3: O3) -> Self {
        Self {
            rc_smoke_config,
            order2,
            order3,
        }
    }

    pub fn rc_smoke_config(&self) -> &RcSmokeDispatchConfig {
        &self.rc_smoke_config
    }
}

impl<O2, O3> IoClient for GuardianSuiteRunner<O2, O3>
where
    O2: IoClient<Request = Order2VerifyRequest, Response = SuiteOutcome, Error = GuardianError>,
    O3: IoClient<Request = RcSmokeJobOrder, Response = SuiteOutcome, Error = GuardianError>,
{
    type Request = Verify;
    type Response = Receipt;
    type Error = GuardianError;

    fn execute(&self, request: Verify) -> Result<Receipt, GuardianError> {
        if !valid_oid(&request.candidate.oid) || !valid_oid(&request.candidate.tree) {
            return Err(GuardianError::Contract);
        }
        let outcome = match request.order {
            VerificationOrder::MainEmbeddedE2e => self
                .order2
                .execute(Order2VerifyRequest {
                    candidate: request.candidate.clone(),
                })?
                .into_receipt_outcome()?,
            VerificationOrder::RcExternalBrowserE2e => {
                let order = self.rc_smoke_config.build_order(&request.candidate)?;
                self.order3.execute(order)?.into_receipt_outcome()?
            }
            VerificationOrder::ProvenanceReceipt => return Err(GuardianError::Unsupported),
        };
        Ok(Receipt {
            verified: request,
            outcome,
        })
    }
}

/// Front-door route enum for `guardian.rc_smoke.run@1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RcSmokeDestination {
    Run,
}

impl RcSmokeDestination {
    pub fn route(self) -> RouteKey {
        RouteKey::new(RC_SMOKE_RUN_DESTINATION, 1).expect("static rc_smoke destination")
    }
}

impl Payload for RcSmokeJobOrder {
    type Kind = RcSmokeDestination;

    fn kind(&self) -> Self::Kind {
        RcSmokeDestination::Run
    }
}

pub type RcSmokePort<'a> =
    dyn IoClient<Request = RcSmokeJobOrder, Response = SuiteOutcome, Error = GuardianError> + 'a;

pub struct RcSmokeContext<'a> {
    pub principal: &'a str,
    pub runner: &'a RcSmokePort<'a>,
}

pub struct RcSmokeAdmission;

impl AdmissionPolicy<RcSmokeContext<'_>> for RcSmokeAdmission {
    fn admit(&self, _: &Header, context: &RcSmokeContext<'_>) -> Result<(), AdmissionDenied> {
        if context.principal == GUARDIAN_PRINCIPAL {
            Ok(())
        } else {
            Err(AdmissionDenied)
        }
    }
}

pub type RcSmokeBridge<'a> =
    Bridge<'a, RcSmokeJobOrder, RcSmokeContext<'a>, SuiteOutcome, GuardianError, RcSmokeAdmission>;

/// Frozen header-routed bridge enforcing `GUARDIAN_PRINCIPAL` admission and
/// `RcSmokeJobOrder` validation before reaching the host `forge-rc-smoke` launcher.
pub fn rc_smoke_bridge<'a>() -> Result<RcSmokeBridge<'a>, DuplicateRoute> {
    let mut registry = RegistryBuilder::new();
    registry.register(
        RcSmokeDestination::Run.route(),
        RcSmokeDestination::Run,
        |order: RcSmokeJobOrder, context: &RcSmokeContext<'_>| {
            order.validate()?;
            context.runner.execute(order)
        },
    )?;
    Ok(Bridge::new(registry.freeze(), RcSmokeAdmission))
}
