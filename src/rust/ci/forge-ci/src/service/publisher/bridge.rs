//! Header-routed Forge `Bridge`, typed payloads, and independent admission for `forge-ci-service`.

use crate::service::ledger::{LedgerError, RunRecord, RunStatus};
use crate::service::supervisor::SupervisorEngine;
use forge_ci_common::native_policy::NATIVE_PROFILE;
use forge_ci_common::order2::{Candidate, Receipt, DESTINATION};
use forge_ci_common::pipeline_policy::{
    plan_pipeline, PipelinePlan, PipelineScope, PIPELINE_PROFILE,
};
use forge_clients::process::{EnvPolicy, StdioPolicy, TeardownPolicy};
use forge_core::bridge::{Bridge, DuplicateRoute, RegistryBuilder};
use forge_core::ingress::{AdmissionDenied, AdmissionPolicy, Header, Payload, RouteKey};
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;
use std::sync::Arc;

pub const CONTRACT_VERSION: u16 = 1;
pub const ROUTE_SUBMIT: &str = "ci.verifier.submit";
pub const ROUTE_STATUS: &str = "ci.verifier.status";
pub const ROUTE_RESULT: &str = "ci.verifier.result";
pub const ROUTE_CANCEL: &str = "ci.verifier.cancel";
pub const ROUTE_HISTORY: &str = "ci.verifier.history";
pub const ROUTE_PIPELINE_PLAN: &str = "ci.pipeline.plan";

/// Host-issued caller authentication proof produced at the trusted HTTP/IPC boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerifiedCallerContext {
    pub authenticated: bool,
}

impl VerifiedCallerContext {
    pub const fn authenticated() -> Self {
        Self {
            authenticated: true,
        }
    }

    pub const fn unauthenticated() -> Self {
        Self {
            authenticated: false,
        }
    }
}

/// Independent admission guard enforcing trusted authentication before any handler executes.
#[derive(Clone, Copy, Debug, Default)]
pub struct TokenAdmission;

impl AdmissionPolicy<VerifiedCallerContext> for TokenAdmission {
    fn admit(
        &self,
        _header: &Header,
        context: &VerifiedCallerContext,
    ) -> Result<(), AdmissionDenied> {
        if context.authenticated {
            Ok(())
        } else {
            Err(AdmissionDenied)
        }
    }
}

/// Finite variant tag checked against the registered [`RouteKey`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CiServiceKind {
    Submit,
    Status,
    Result,
    Cancel,
    History,
    PipelinePlan,
    Order2Verify,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmitArgs {
    pub action_id: String,
    pub branch_scope: String,
    #[serde(default = "default_profile")]
    pub verification_profile: String,
    #[serde(default)]
    pub gate_manifest_sha256: Option<String>,
}

fn default_profile() -> String {
    NATIVE_PROFILE.to_string()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunLookupArgs {
    #[serde(default)]
    pub run_number: Option<u64>,
    #[serde(default)]
    pub action_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultLookupArgs {
    #[serde(default)]
    pub run_number: Option<u64>,
    #[serde(default)]
    pub action_id: Option<String>,
    #[serde(default = "default_include_output")]
    pub include_output: bool,
}

fn default_include_output() -> bool {
    true
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryQueryArgs {
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub branch_scope: Option<String>,
    #[serde(default)]
    pub status: Option<RunStatus>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelinePlanArgs {
    pub scope: PipelineScope,
}

/// Typed dispatch payload accepted by the `forge-ci-service` [`Bridge`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CiServicePayload {
    Submit(SubmitArgs),
    Status(RunLookupArgs),
    Result(ResultLookupArgs),
    Cancel(RunLookupArgs),
    History(HistoryQueryArgs),
    PipelinePlan(PipelinePlanArgs),
    Order2Verify(Order2Args),
}

impl Payload for CiServicePayload {
    type Kind = CiServiceKind;

    fn kind(&self) -> Self::Kind {
        match self {
            Self::Submit(_) => CiServiceKind::Submit,
            Self::Status(_) => CiServiceKind::Status,
            Self::Result(_) => CiServiceKind::Result,
            Self::Cancel(_) => CiServiceKind::Cancel,
            Self::History(_) => CiServiceKind::History,
            Self::PipelinePlan(_) => CiServiceKind::PipelinePlan,
            Self::Order2Verify(_) => CiServiceKind::Order2Verify,
        }
    }
}

/// Typed response returned by [`build_bridge`] handlers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CiServiceResponse {
    Submitted {
        created: bool,
        run: RunRecord,
    },
    Status {
        run: RunRecord,
        queue_depth: usize,
        active_run: Option<u64>,
    },
    Result {
        run: RunRecord,
        output: Option<String>,
    },
    Cancelled {
        signaled: bool,
        run: RunRecord,
    },
    History {
        runs: Vec<RunRecord>,
        next_run_number: u64,
        active_run: Option<u64>,
        queue_depth: usize,
    },
    Order2Verified {
        receipt: Receipt,
    },
    PipelinePlanned {
        profile: &'static str,
        plan: PipelinePlan,
    },
}

/// Handler error returned through [`forge_core::bridge::DispatchError::Handler`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CiServiceError {
    InvalidRequest(String),
    Conflict(String),
    NotFound(String),
    Storage(String),
}

impl fmt::Display for CiServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest(m) | Self::Conflict(m) | Self::NotFound(m) | Self::Storage(m) => {
                f.write_str(m)
            }
        }
    }
}

impl Error for CiServiceError {}

impl From<LedgerError> for CiServiceError {
    fn from(err: LedgerError) -> Self {
        match err {
            LedgerError::InvalidRequest(m) => Self::InvalidRequest(m),
            LedgerError::Conflict(m) => Self::Conflict(m),
            LedgerError::NotFound(m) => Self::NotFound(m),
            LedgerError::Storage(m) => Self::Storage(m),
        }
    }
}

fn resolve_run_record(
    engine: &SupervisorEngine,
    run_number: Option<u64>,
    action_id: Option<&str>,
) -> Result<RunRecord, CiServiceError> {
    match (run_number, action_id) {
        (Some(num), None) => engine
            .get_by_run(num)
            .ok_or_else(|| CiServiceError::NotFound(format!("run {num} not found"))),
        (None, Some(action)) => engine
            .get_by_action(action)
            .ok_or_else(|| CiServiceError::NotFound(format!("action {action} not found"))),
        (Some(num), Some(action)) => {
            let record = engine
                .get_by_run(num)
                .ok_or_else(|| CiServiceError::NotFound(format!("run {num} not found")))?;
            if record.action_id != action {
                return Err(CiServiceError::InvalidRequest(format!(
                    "run_number {num} does not match action_id {action}"
                )));
            }
            Ok(record)
        }
        (None, None) => Err(CiServiceError::InvalidRequest(
            "either run_number or action_id is required".into(),
        )),
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Order2Args {
    pub candidate: Candidate,
}

fn verify_order2(
    engine: &SupervisorEngine,
    args: Order2Args,
) -> Result<CiServiceResponse, CiServiceError> {
    use forge_ci_common::order2::Outcome;
    use std::time::Duration;

    if !args.candidate.valid() {
        return Err(CiServiceError::InvalidRequest(
            "invalid Order-2 candidate identity".into(),
        ));
    }
    let unavailable = || CiServiceError::Storage("Order-2 verifier unavailable".into());
    let command = engine
        .config()
        .order2_command
        .as_ref()
        .and_then(|path| path.to_str())
        .ok_or_else(unavailable)?;
    let result = engine
        .facade()
        .process_call(command)
        .map_err(|_| unavailable())?
        .args([&args.candidate.oid, &args.candidate.tree])
        .env(EnvPolicy::Cleared {
            retain: Vec::new(),
            set: Default::default(),
        })
        .stdio(StdioPolicy::Capture {
            max_stdout: Some(64 * 1024),
            max_stderr: None,
            discard_stderr: true,
        })
        .bounded_timeout(Duration::from_secs(900))
        .teardown(TeardownPolicy::ProcessGroup {
            grace: Duration::from_secs(5),
            kill_wait: Duration::from_secs(5),
        })
        .execute()
        .map_err(|_| unavailable())?;
    let invalid_receipt = || CiServiceError::Storage("invalid Order-2 verifier receipt".into());
    if result.timed_out || result.stdout_truncated || !result.cleanup_confirmed {
        return Err(invalid_receipt());
    }
    let value = forge_ci_common::strict_json::strict_parse(&result.stdout)
        .map_err(|_| invalid_receipt())?;
    let receipt: Receipt = serde_json::from_value(value).map_err(|_| invalid_receipt())?;
    let expected_exit = match receipt.outcome {
        Outcome::Pass => 0,
        Outcome::Fail { .. } => 1,
    };
    if receipt.candidate != args.candidate || result.status.code() != Some(expected_exit) {
        return Err(invalid_receipt());
    }
    Ok(CiServiceResponse::Order2Verified { receipt })
}

pub type VerifierBridge = Bridge<
    'static,
    CiServicePayload,
    VerifiedCallerContext,
    CiServiceResponse,
    CiServiceError,
    TokenAdmission,
>;

/// Build the frozen Forge `Bridge` for the verifier and pipeline planner.
pub fn build_bridge(engine: Arc<SupervisorEngine>) -> Result<VerifierBridge, DuplicateRoute> {
    let mut reg = RegistryBuilder::new();

    {
        let eng = Arc::clone(&engine);
        reg.register(
            RouteKey::new(ROUTE_SUBMIT, CONTRACT_VERSION).expect("static valid route"),
            CiServiceKind::Submit,
            move |payload, _| match payload {
                CiServicePayload::Submit(args) => {
                    let (run, created) = eng.submit(
                        args.action_id,
                        args.branch_scope,
                        args.verification_profile,
                        args.gate_manifest_sha256,
                    )?;
                    Ok(CiServiceResponse::Submitted { created, run })
                }
                _ => Err(CiServiceError::InvalidRequest("variant mismatch".into())),
            },
        )?;
    }

    {
        let eng = Arc::clone(&engine);
        reg.register(
            RouteKey::new(ROUTE_STATUS, CONTRACT_VERSION).expect("static valid route"),
            CiServiceKind::Status,
            move |payload, _| match payload {
                CiServicePayload::Status(args) => {
                    let run = resolve_run_record(&eng, args.run_number, args.action_id.as_deref())?;
                    let stats = eng.stats();
                    Ok(CiServiceResponse::Status {
                        run,
                        queue_depth: stats.queue_depth,
                        active_run: stats.active_run,
                    })
                }
                _ => Err(CiServiceError::InvalidRequest("variant mismatch".into())),
            },
        )?;
    }

    {
        let eng = Arc::clone(&engine);
        reg.register(
            RouteKey::new(ROUTE_RESULT, CONTRACT_VERSION).expect("static valid route"),
            CiServiceKind::Result,
            move |payload, _| match payload {
                CiServicePayload::Result(args) => {
                    let run = resolve_run_record(&eng, args.run_number, args.action_id.as_deref())?;
                    let output = if args.include_output {
                        Some(eng.read_output(run.run_number)?)
                    } else {
                        None
                    };
                    Ok(CiServiceResponse::Result { run, output })
                }
                _ => Err(CiServiceError::InvalidRequest("variant mismatch".into())),
            },
        )?;
    }

    {
        let eng = Arc::clone(&engine);
        reg.register(
            RouteKey::new(ROUTE_CANCEL, CONTRACT_VERSION).expect("static valid route"),
            CiServiceKind::Cancel,
            move |payload, _| match payload {
                CiServicePayload::Cancel(args) => {
                    let existing =
                        resolve_run_record(&eng, args.run_number, args.action_id.as_deref())?;
                    let (run, signaled) = eng.cancel(existing.run_number)?;
                    Ok(CiServiceResponse::Cancelled { signaled, run })
                }
                _ => Err(CiServiceError::InvalidRequest("variant mismatch".into())),
            },
        )?;
    }

    {
        let eng = Arc::clone(&engine);
        reg.register(
            RouteKey::new(ROUTE_HISTORY, CONTRACT_VERSION).expect("static valid route"),
            CiServiceKind::History,
            move |payload, _| match payload {
                CiServicePayload::History(args) => {
                    let runs = eng.history(args.limit, args.branch_scope.as_deref(), args.status);
                    let stats = eng.stats();
                    Ok(CiServiceResponse::History {
                        runs,
                        next_run_number: stats.next_run_number,
                        active_run: stats.active_run,
                        queue_depth: stats.queue_depth,
                    })
                }
                _ => Err(CiServiceError::InvalidRequest("variant mismatch".into())),
            },
        )?;
    }

    reg.register(
        RouteKey::new(ROUTE_PIPELINE_PLAN, CONTRACT_VERSION).expect("static valid route"),
        CiServiceKind::PipelinePlan,
        |payload, _| match payload {
            CiServicePayload::PipelinePlan(args) => Ok(CiServiceResponse::PipelinePlanned {
                profile: PIPELINE_PROFILE,
                plan: plan_pipeline(args.scope),
            }),
            _ => Err(CiServiceError::InvalidRequest("variant mismatch".into())),
        },
    )?;

    reg.register(
        RouteKey::new(DESTINATION, CONTRACT_VERSION).expect("static valid route"),
        CiServiceKind::Order2Verify,
        move |payload, _| match payload {
            CiServicePayload::Order2Verify(args) => verify_order2(&engine, args),
            _ => Err(CiServiceError::InvalidRequest("variant mismatch".into())),
        },
    )?;

    Ok(Bridge::new(reg.freeze(), TokenAdmission))
}

#[cfg(test)]
#[path = "bridge_test.rs"]
mod tests;
