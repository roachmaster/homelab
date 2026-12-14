//! `forge-release-orchestrator`: the sole `apps/v1` Deployment restart consumer.
//!
//! It admits `release.service.restart_request@1`, releases services in dependency
//! order, releases ABI-coupled roles together when `abi_epoch` increments, drains
//! and boots from `/owned/latest`, and on a readiness miss reverts
//! `/owned/latest` to `/owned/previous` inside [`RELEASE_RESTART_BOUND`] before
//! filing `FORGE_DEFECTS` (`failed_tier = release`).

use crate::error::K8sError;
use forge_clients::fs::{FsError, FsOps, FsRequest, FsResponse};
use forge_clients::jetstream::{
    AcknowledgeClient, JetStreamSession, PublishRequest, PullClient, PullRequest,
    ORCHESTRATOR_STREAM,
};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Default rollout readiness watch and mechanical rollback budget.
pub const RELEASE_RESTART_BOUND: Duration = Duration::from_secs(120);
/// Startup environment variable overriding [`RELEASE_RESTART_BOUND`] in the binary.
pub const ORCHESTRATOR_READY_TIMEOUT_ENV: &str = "FORGE_ORCHESTRATOR_READY_TIMEOUT_SECS";
/// Startup environment variable overriding [`ORCHESTRATOR_MAX_DELIVER`] in the binary.
pub const ORCHESTRATOR_MAX_DELIVER_ENV: &str = "FORGE_ORCHESTRATOR_MAX_DELIVER";
/// Default finite redelivery ceiling for `FORGE_ORCHESTRATOR / forge-release-orchestrator`.
pub use forge_clients::jetstream::ORCHESTRATOR_MAX_DELIVER;
/// Backoff delay applied on negative acknowledgment of transient delivery failures.
pub const ORCHESTRATOR_RETRY_BACKOFF: Duration = Duration::from_secs(5);
/// Required subject prefix for `FORGE_ORCHESTRATOR` restart deliveries.
pub const ORCHESTRATOR_SUBJECT_PREFIX: &str = "forge.orchestrator.restart.";
pub const ORCHESTRATOR_CONSUMER: &str = forge_clients::jetstream::ORCHESTRATOR_CONSUMER;
pub const DEFECT_STREAM: &str = "FORGE_DEFECTS";
pub const DEFECT_TIER: &str = "release";
/// Durable dead-letter subject on `FORGE_DEFECTS` (matches `forge.defects.release.*`).
pub const ORCHESTRATOR_DLQ_SUBJECT: &str = "forge.defects.release.dlq";
/// Schema kind tag for orchestrator dead-letter records stored in `FORGE_DEFECTS`.
pub const ORCHESTRATOR_DLQ_KIND: &str = "release.orchestrator.dead_letter@1";
/// Default operator listing limit for orchestrator dead-letter records.
pub const ORCHESTRATOR_DLQ_DEFAULT_LIMIT: usize = 50;
const MAX_DEAD_LETTER_REASON_CHARS: usize = 1024;

/// Parse an injected `FORGE_ORCHESTRATOR_READY_TIMEOUT_SECS` value into a
/// rollout readiness watch bound, defaulting to [`RELEASE_RESTART_BOUND`]
/// (120 seconds) when unset, empty, zero, or unparsable.
pub fn parse_readiness_bound(raw: Option<&str>) -> Duration {
    raw.and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|&secs| secs > 0)
        .map(Duration::from_secs)
        .unwrap_or(RELEASE_RESTART_BOUND)
}

/// Parse an injected `FORGE_ORCHESTRATOR_MAX_DELIVER` value into a bounded
/// consumer delivery ceiling (`2..=100`), defaulting to
/// [`ORCHESTRATOR_MAX_DELIVER`] when unset, empty, out of bounds, or unparsable.
pub fn parse_max_deliver(raw: Option<&str>) -> i64 {
    raw.and_then(|value| value.trim().parse::<i64>().ok())
        .filter(|&limit| (2..=100).contains(&limit))
        .unwrap_or(ORCHESTRATOR_MAX_DELIVER)
}

/// Classification of an orchestrator delivery failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryFailureClass {
    /// Deterministic schema, subject, or contract validation failure that can
    /// never succeed on retry. Dead-lettered and terminated immediately.
    Validation,
    /// Transient infrastructure or runtime failure (such as Kubernetes API
    /// unavailability) that retries with backoff until `max_deliver` is reached.
    Transient,
}

/// Explicitly distinguish deterministic validation/parse errors from transient
/// infrastructure failures.
pub fn classify_delivery_error(error: &K8sError) -> DeliveryFailureClass {
    match error {
        K8sError::Validation(_)
        | K8sError::Parse(_)
        | K8sError::Admission(_)
        | K8sError::ContractViolation(_) => DeliveryFailureClass::Validation,
        K8sError::HttpProbe(_)
        | K8sError::Io(_)
        | K8sError::NotReady(_)
        | K8sError::Process(_)
        | K8sError::CommandFailed { .. }
        | K8sError::CleanupFailed(_)
        | K8sError::Config(_)
        | K8sError::Registration(_)
        | K8sError::SchemaVerifyIncomplete { .. } => DeliveryFailureClass::Transient,
    }
}

/// Reason category captured on an [`OrchestratorDeadLetter`] record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeadLetterReasonKind {
    DeterministicValidation,
    MaxDeliverExhausted,
}

/// Durable, inspectable dead-letter record published to `FORGE_DEFECTS` on
/// [`ORCHESTRATOR_DLQ_SUBJECT`] before terminating a poison or exhausted
/// `FORGE_ORCHESTRATOR` delivery.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrchestratorDeadLetter {
    pub schema_version: u16,
    pub kind: String,
    pub failed_tier: String,
    pub stream: String,
    pub consumer: String,
    pub subject: String,
    pub stream_sequence: u64,
    pub delivery_count: i64,
    pub max_deliver: i64,
    pub payload_sha256: String,
    pub payload_bytes: usize,
    pub failure_class: DeadLetterReasonKind,
    pub failure_reason: String,
    pub recorded_at_unix_secs: u64,
}

/// One dead-letter record returned by [`list_dead_letters`], paired with its
/// durable sequence number on `FORGE_DEFECTS`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedDeadLetter {
    pub defect_sequence: u64,
    pub record: OrchestratorDeadLetter,
}

/// Compute lowercase hex SHA-256 digest of a raw delivery payload.
pub fn payload_sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Decode and validate an [`OrchestratorDeadLetter`] payload stored in `FORGE_DEFECTS`.
pub fn parse_dead_letter_record(bytes: &[u8]) -> Result<OrchestratorDeadLetter, K8sError> {
    if bytes.len() > 16 * 1024 {
        return Err(K8sError::Validation(
            "dead-letter record exceeds 16 KiB".into(),
        ));
    }
    let record: OrchestratorDeadLetter =
        serde_json::from_slice(bytes).map_err(|err| K8sError::Parse(err.to_string()))?;
    if record.schema_version != 1
        || record.kind != ORCHESTRATOR_DLQ_KIND
        || record.failed_tier != DEFECT_TIER
        || record.subject.is_empty()
        || record.failure_reason.is_empty()
        || !is_hex(&record.payload_sha256, 64)
    {
        return Err(K8sError::Validation(
            "invalid orchestrator dead-letter record".into(),
        ));
    }
    Ok(record)
}

/// Production `FORGE_DEFECTS` sink publishing [`DefectRecord`] over a
/// [`JetStreamSession`] with content-addressed deduplication IDs.
pub struct JetStreamDefectSink<'a> {
    session: &'a JetStreamSession,
}

impl<'a> JetStreamDefectSink<'a> {
    pub fn new(session: &'a JetStreamSession) -> Self {
        Self { session }
    }
}

impl IoClient for JetStreamDefectSink<'_> {
    type Request = DefectRecord;
    type Response = ();
    type Error = K8sError;

    fn execute(&self, request: DefectRecord) -> Result<(), K8sError> {
        let message_id = payload_sha256_hex(&request.payload);
        self.session
            .execute(PublishRequest {
                stream: request.stream,
                subject: request.subject,
                message_id,
                payload: request.payload,
            })
            .map(|_| ())
            .map_err(|err| K8sError::NotReady(err.to_string()))
    }
}

/// Result of verifying/ensuring the `FORGE_ORCHESTRATOR` consumer's
/// `max_deliver` policy at orchestrator boot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsumerPolicyReport {
    pub effective_max_deliver: i64,
    pub broker_enforced: bool,
    pub warning: Option<String>,
}

/// Verify or upgrade the `FORGE_ORCHESTRATOR` consumer's `max_deliver` bound at
/// boot. If the least-privilege `orchestrator` principal observes an unbounded
/// consumer (`-1`) before `forge-k8s jetstream-configure` has upgraded it, this
/// returns a non-fatal warning and still enforces `configured_max_deliver`
/// locally on every delivery.
pub fn ensure_orchestrator_consumer_policy(
    session: &JetStreamSession,
    configured_max_deliver: i64,
) -> ConsumerPolicyReport {
    let bounded = configured_max_deliver.clamp(2, 100);
    match session.ensure_consumer_max_deliver(ORCHESTRATOR_STREAM, ORCHESTRATOR_CONSUMER, bounded) {
        Ok(effective) => ConsumerPolicyReport {
            effective_max_deliver: effective,
            broker_enforced: true,
            warning: None,
        },
        Err(err) => ConsumerPolicyReport {
            effective_max_deliver: bounded,
            broker_enforced: false,
            warning: Some(format!(
                "could not confirm broker max_deliver on {ORCHESTRATOR_STREAM}/{ORCHESTRATOR_CONSUMER} ({err}); enforcing local max_deliver={bounded}"
            )),
        },
    }
}

/// Scoped kernel RPC used by boot reconciliation and the normal delivery consumer.
pub struct RestartRecovery<'a> {
    session: &'a JetStreamSession,
    timeout: Duration,
}

#[derive(Serialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
enum RecoveryRequest<'a> {
    Enumerate {
        after: Option<&'a str>,
    },
    Claim {
        event_id: &'a str,
        epoch: Option<i64>,
    },
    Transition {
        claim: &'a RecoveryClaim,
        outcome: RecoveryOutcome,
    },
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum RecoveryOutcome {
    Completed,
    Failed,
    Retry,
}

#[derive(Debug, Deserialize, Serialize)]
struct RecoveryClaim {
    event_id: String,
    epoch: i64,
    token: String,
}

#[derive(Deserialize)]
struct RecoveryRecord {
    event_id: String,
    epoch: i64,
    input: serde_json::Map<String, serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
enum RecoveryResponse {
    Records {
        records: Vec<RecoveryRecord>,
    },
    Claimed {
        claim: RecoveryClaim,
        input: serde_json::Map<String, serde_json::Value>,
    },
    Terminal,
    Unavailable,
    Transitioned,
    Rejected,
}

impl RecoveryRecord {
    fn restart_request(mut self) -> Result<RestartRequest, K8sError> {
        self.input.insert("event_id".into(), self.event_id.into());
        self.input.insert("schema_version".into(), 1.into());
        self.input
            .insert("kind".into(), "release.service.restart_request@1".into());
        let payload =
            serde_json::to_vec(&self.input).map_err(|error| K8sError::Parse(error.to_string()))?;
        parse_restart_payload(&payload)
    }
}

impl<'a> RestartRecovery<'a> {
    pub fn new(session: &'a JetStreamSession, timeout: Duration) -> Self {
        Self { session, timeout }
    }

    fn call(&self, request: RecoveryRequest<'_>) -> Result<RecoveryResponse, K8sError> {
        let payload =
            serde_json::to_vec(&request).map_err(|error| K8sError::Parse(error.to_string()))?;
        let reply = self
            .session
            .request(
                forge_clients::jetstream::RELEASE_RECOVERY_SUBJECT,
                payload,
                self.timeout,
            )
            .map_err(|error| K8sError::NotReady(error.to_string()))?;
        serde_json::from_slice(&reply).map_err(|error| K8sError::NotReady(error.to_string()))
    }

    fn transition(&self, claim: &RecoveryClaim, outcome: RecoveryOutcome) -> Result<(), K8sError> {
        match self.call(RecoveryRequest::Transition { claim, outcome })? {
            RecoveryResponse::Transitioned => Ok(()),
            _ => Err(K8sError::NotReady("restart transition rejected".into())),
        }
    }
}

/// The recovery operations the orchestrator depends on, abstracted so the
/// boot-recovery sequencing can be exercised with a scripted port in tests.
/// The production implementation is [`RestartRecovery`]; every transition
/// still goes through the responder protocol with epoch CAS, so event chains
/// stay consistent with the store heads.
trait RecoveryPort {
    fn call(&self, request: RecoveryRequest<'_>) -> Result<RecoveryResponse, K8sError>;

    fn transition(&self, claim: &RecoveryClaim, outcome: RecoveryOutcome) -> Result<(), K8sError> {
        match self.call(RecoveryRequest::Transition { claim, outcome })? {
            RecoveryResponse::Transitioned => Ok(()),
            _ => Err(K8sError::NotReady("restart transition rejected".into())),
        }
    }
}

impl RecoveryPort for RestartRecovery<'_> {
    fn call(&self, request: RecoveryRequest<'_>) -> Result<RecoveryResponse, K8sError> {
        RestartRecovery::call(self, request)
    }

    fn transition(&self, claim: &RecoveryClaim, outcome: RecoveryOutcome) -> Result<(), K8sError> {
        RestartRecovery::transition(self, claim, outcome)
    }
}

/// Runtime policy for one [`consume_orchestrator_batch`] cycle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsumerBatchConfig {
    pub max_deliver: i64,
    pub retry_backoff: Duration,
    pub initial_wait: Duration,
    pub drain_wait: Duration,
}

impl Default for ConsumerBatchConfig {
    fn default() -> Self {
        Self {
            max_deliver: ORCHESTRATOR_MAX_DELIVER,
            retry_backoff: ORCHESTRATOR_RETRY_BACKOFF,
            initial_wait: Duration::from_secs(1),
            drain_wait: Duration::from_millis(50),
        }
    }
}

/// Observable per-delivery settlement recorded by [`consume_orchestrator_batch`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryDisposition {
    Acked {
        subject: String,
        stream_sequence: u64,
        service_role: String,
    },
    PendingCoupled {
        subject: String,
        stream_sequence: u64,
        service_role: String,
    },
    Retried {
        subject: String,
        stream_sequence: u64,
        delivery_count: i64,
        failure_reason: String,
    },
    DeadLettered(OrchestratorDeadLetter),
}

/// Summary of one [`consume_orchestrator_batch`] pull-and-settle cycle.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BatchReport {
    pub pulled: usize,
    pub outcomes: Vec<OrchestratorOutcome>,
    pub dispositions: Vec<DeliveryDisposition>,
}

/// List durable orchestrator dead-letter records stored in `FORGE_DEFECTS`
/// under [`ORCHESTRATOR_DLQ_SUBJECT`].
pub fn list_dead_letters(
    session: &JetStreamSession,
    limit: usize,
) -> Result<Vec<ListedDeadLetter>, K8sError> {
    let stored = session
        .list_subject_messages(DEFECT_STREAM, ORCHESTRATOR_DLQ_SUBJECT, limit)
        .map_err(|err| K8sError::NotReady(err.to_string()))?;
    let mut records = Vec::with_capacity(stored.len());
    for msg in stored {
        let record = parse_dead_letter_record(&msg.payload)?;
        records.push(ListedDeadLetter {
            defect_sequence: msg.sequence,
            record,
        });
    }
    Ok(records)
}

/// `pg-proxy`, then `event-relay`, then core workers, then `mcp` / `portal`.
pub const RESTART_ORDER: [&str; 8] = [
    "pg-proxy",
    "event-relay",
    "ci",
    "branch-guardian",
    "github-observer",
    "source-agent",
    "mcp",
    "portal",
];

const COUPLED_ON_EPOCH: [[&str; 2]; 2] = [["pg-proxy", "event-relay"], ["portal", "source-agent"]];

const SERVICES: &[(&str, &str, &str)] = &[
    ("portal", "mission-control", "forge-portal"),
    ("mcp", "mission-control", "forge-mcp"),
    ("source-agent", "mission-control", "forge-source-agent"),
    ("ci", "cicd", "forge-ci-planner"),
    ("pg-proxy", "database", "forge-pg-proxy"),
    ("event-relay", "cicd", "forge-event-relay"),
    ("branch-guardian", "cicd", "forge-branch-guardian"),
    ("github-observer", "cicd", "forge-github-observer"),
];

/// One admitted `release.service.restart_request@1` payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestartRequest {
    pub event_id: String,
    pub service_role: String,
    pub namespace: String,
    pub deployment: String,
    pub from_version: Option<String>,
    pub target_version: String,
    pub abi_epoch: u32,
    pub staged_manifest_sha256: String,
}

/// Deployment restart port. Production patches and watches `apps/v1` only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeployRequest {
    Restart {
        namespace: String,
        deployment: String,
    },
    WatchReadiness {
        namespace: String,
        deployment: String,
        bound: Duration,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeployResponse {
    Restarted,
    Readiness { ready: bool, startup_log: String },
}

/// Owned-slice pointer port. The revert is a symlink replace, not a shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointerRequest {
    EnsureLatest {
        role: String,
        target_version: String,
    },
    RevertLatestToPrevious {
        role: String,
    },
    PruneExcept {
        role: String,
        keep: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointerResponse {
    LatestEnsured,
    Reverted {
        previous_version: String,
    },
    /// `/owned/previous` is absent, so no symlink revert was performed.
    NoPrevious,
    Pruned {
        removed: Vec<String>,
    },
}

/// Defect filed on `FORGE_DEFECTS` after a failed boot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefectRecord {
    pub stream: String,
    pub subject: String,
    pub payload: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Settlement {
    Activated { version: String },
    RolledBack { previous_version: Option<String> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrchestratorOutcome {
    pub service_role: String,
    pub settlement: Settlement,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Activated {
    version: String,
    abi_epoch: u32,
}

/// Orders and executes one restart wave over injected ports.
pub struct ReleaseOrchestrator<D, P, N> {
    deploy: D,
    pointers: P,
    defects: N,
    readiness_bound: Duration,
    pending: BTreeMap<String, RestartRequest>,
    activated: BTreeMap<String, Activated>,
}

impl<D, P, N> ReleaseOrchestrator<D, P, N>
where
    D: IoClient<Request = DeployRequest, Response = DeployResponse, Error = K8sError>,
    P: IoClient<Request = PointerRequest, Response = PointerResponse, Error = K8sError>,
    N: IoClient<Request = DefectRecord, Response = (), Error = K8sError>,
{
    pub fn new(deploy: D, pointers: P, defects: N) -> Self {
        Self::with_readiness_bound(deploy, pointers, defects, RELEASE_RESTART_BOUND)
    }

    pub fn with_readiness_bound(
        deploy: D,
        pointers: P,
        defects: N,
        readiness_bound: Duration,
    ) -> Self {
        Self {
            deploy,
            pointers,
            defects,
            readiness_bound,
            pending: BTreeMap::new(),
            activated: BTreeMap::new(),
        }
    }

    pub fn readiness_bound(&self) -> Duration {
        self.readiness_bound
    }

    pub fn is_pending(&self, role: &str) -> bool {
        self.pending.contains_key(role)
    }

    pub fn activated_version(&self, role: &str) -> Option<&str> {
        self.activated.get(role).map(|row| row.version.as_str())
    }

    /// Validate and buffer `incoming`, then release every ready batch.
    pub fn drive(
        &mut self,
        incoming: Vec<RestartRequest>,
    ) -> Result<Vec<OrchestratorOutcome>, K8sError> {
        for request in &incoming {
            validate_request(request)?;
        }
        for request in incoming {
            self.insert(request);
        }
        let mut outcomes = Vec::new();
        while let Some(batch) = self.select_batch() {
            outcomes.extend(self.run_batch(&batch)?);
        }
        Ok(outcomes)
    }

    /// Persist one durable dead-letter record on `FORGE_DEFECTS` under
    /// [`ORCHESTRATOR_DLQ_SUBJECT`].
    pub fn record_dead_letter(&self, record: &OrchestratorDeadLetter) -> Result<(), K8sError> {
        let payload = serde_json::to_vec(record).map_err(|err| K8sError::Parse(err.to_string()))?;
        self.defects.execute(DefectRecord {
            stream: DEFECT_STREAM.into(),
            subject: ORCHESTRATOR_DLQ_SUBJECT.into(),
            payload,
        })
    }

    fn pending_roles(&self) -> BTreeSet<String> {
        self.pending.keys().cloned().collect()
    }

    fn discard_pending(&mut self, role: &str) {
        self.pending.remove(role);
    }

    fn drive_next_batch(
        &mut self,
        recovery: Option<&dyn RecoveryPort>,
        epochs: &BTreeMap<String, i64>,
        terminal_failures: &BTreeSet<String>,
    ) -> Option<BatchStepResult> {
        let batch = self.select_batch()?;
        let result = match recovery {
            Some(recovery) => self.run_claimed_batch(&batch, recovery, epochs, terminal_failures),
            None => self.run_batch(&batch),
        };
        match result {
            Ok(outcomes) => Some(BatchStepResult::Settled(outcomes)),
            Err(error) => {
                for role in &batch {
                    self.pending.remove(role);
                }
                Some(BatchStepResult::Failed {
                    roles: batch,
                    error,
                })
            }
        }
    }

    fn insert(&mut self, request: RestartRequest) {
        if self
            .activated
            .get(&request.service_role)
            .is_some_and(|row| row.version == request.target_version)
        {
            return;
        }
        if let Some(existing) = self.pending.get(&request.service_role) {
            if existing.event_id == request.event_id
                || seq(&existing.target_version) > seq(&request.target_version)
            {
                return;
            }
        }
        self.pending.insert(request.service_role.clone(), request);
    }

    fn select_batch(&self) -> Option<Vec<String>> {
        for role in RESTART_ORDER {
            let Some(request) = self.pending.get(role) else {
                continue;
            };
            if let Some(group) = self.coupled_group(role, request.abi_epoch) {
                if !self.group_ready(group, request.abi_epoch) {
                    return None;
                }
                if role != group[0] {
                    continue;
                }
                return Some(group.into_iter().map(str::to_string).collect());
            }
            if !self.predecessors_clear(role) {
                return None;
            }
            return Some(vec![role.to_string()]);
        }
        None
    }

    fn coupled_group(&self, role: &str, epoch: u32) -> Option<[&'static str; 2]> {
        let partner = coupled_partner(role)?;
        let bump = self.epoch_increments(role, epoch) || self.epoch_increments(partner, epoch);
        bump.then(|| ordered_pair(role, partner))
    }

    fn epoch_increments(&self, role: &str, epoch: u32) -> bool {
        self.activated
            .get(role)
            .is_some_and(|row| epoch > row.abi_epoch)
    }

    fn group_ready(&self, group: [&str; 2], epoch: u32) -> bool {
        group.iter().all(|role| {
            self.pending
                .get(*role)
                .is_some_and(|request| request.abi_epoch == epoch)
        }) && self.predecessors_clear(group[0])
    }

    fn predecessors_clear(&self, role: &str) -> bool {
        RESTART_ORDER
            .iter()
            .take_while(|candidate| **candidate != role)
            .all(|earlier| !self.pending.contains_key(*earlier))
    }

    fn run_claimed_batch(
        &mut self,
        roles: &[String],
        recovery: &dyn RecoveryPort,
        epochs: &BTreeMap<String, i64>,
        terminal_failures: &BTreeSet<String>,
    ) -> Result<Vec<OrchestratorOutcome>, K8sError> {
        let mut claims = Vec::with_capacity(roles.len());
        let acquire = (|| {
            for role in roles {
                let request = &self.pending[role];
                let event_id = &request.event_id;
                match recovery.call(RecoveryRequest::Claim {
                    event_id,
                    epoch: epochs.get(event_id).copied(),
                })? {
                    RecoveryResponse::Claimed { claim, input } if claim.event_id == *event_id => {
                        let epoch = claim.epoch;
                        claims.push((role.clone(), claim));
                        let staged = RecoveryRecord {
                            event_id: event_id.clone(),
                            epoch,
                            input,
                        };
                        if staged.restart_request()? != *request {
                            return Err(K8sError::Validation(
                                "delivery differs from staged restart".into(),
                            ));
                        }
                    }
                    RecoveryResponse::Terminal => return Ok(false),
                    _ => return Err(K8sError::NotReady("restart claim unavailable".into())),
                }
            }
            Ok(true)
        })();
        match acquire {
            Ok(true) => (),
            Ok(false) if roles.len() == 1 => {
                self.pending.remove(&roles[0]);
                return Ok(Vec::new());
            }
            other => {
                for (_, claim) in &claims {
                    recovery.transition(claim, RecoveryOutcome::Retry)?;
                }
                return other.and(Err(K8sError::NotReady(
                    "coupled restart claim unavailable".into(),
                )));
            }
        }

        let previous_activations = self.activated.clone();
        let result = self.run_batch(roles);
        for (role, claim) in &claims {
            let outcome = match &result {
                Ok(outcomes)
                    if outcomes.iter().any(|outcome| {
                        outcome.service_role == *role
                            && matches!(outcome.settlement, Settlement::Activated { .. })
                    }) =>
                {
                    RecoveryOutcome::Completed
                }
                Ok(_) => RecoveryOutcome::Failed,
                Err(error)
                    if terminal_failures.contains(&claim.event_id)
                        || classify_delivery_error(error) == DeliveryFailureClass::Validation =>
                {
                    RecoveryOutcome::Failed
                }
                Err(_) => RecoveryOutcome::Retry,
            };
            if let Err(error) = recovery.transition(claim, outcome) {
                self.activated = previous_activations;
                return Err(error);
            }
        }
        if result.is_err() {
            self.activated = previous_activations;
        }
        result
    }

    /// Reconcile stored restart requests before accepting ordinary deliveries.
    pub fn recover_restarts(&mut self, recovery: &RestartRecovery<'_>) -> Result<(), K8sError> {
        self.recover_restarts_impl(recovery)
    }

    fn recover_restarts_impl(&mut self, recovery: &dyn RecoveryPort) -> Result<(), K8sError> {
        self.pending.clear();
        let mut epochs = BTreeMap::new();
        let mut promotions = BTreeMap::<u64, Vec<RestartRequest>>::new();
        let mut after: Option<String> = None;
        loop {
            let reply = recovery.call(RecoveryRequest::Enumerate {
                after: after.as_deref(),
            })?;
            let RecoveryResponse::Records { records } = reply else {
                return Err(K8sError::NotReady("restart enumeration rejected".into()));
            };
            if records.is_empty() {
                break;
            }
            for record in records {
                if after
                    .as_ref()
                    .is_some_and(|after| after >= &record.event_id)
                {
                    return Err(K8sError::NotReady(
                        "restart enumeration did not advance".into(),
                    ));
                }
                after = Some(record.event_id.clone());
                epochs.insert(record.event_id.clone(), record.epoch);
                let request = record.restart_request()?;
                promotions
                    .entry(seq(&request.target_version))
                    .or_default()
                    .push(request);
            }
        }
        // A record is superseded when the same enumeration carries a newer
        // target for its role: the newer record drives the role, so the stale
        // one is terminalized through the responder protocol instead of being
        // replayed (its target may already be pruned, and replaying it would
        // roll the role backwards through superseded releases).
        let mut max_seq_by_role: BTreeMap<String, u64> = BTreeMap::new();
        for requests in promotions.values() {
            for request in requests {
                let top = max_seq_by_role
                    .entry(request.service_role.clone())
                    .or_default();
                *top = (*top).max(seq(&request.target_version));
            }
        }
        let mut live_promotions: BTreeMap<u64, Vec<RestartRequest>> = BTreeMap::new();
        for (wave, requests) in promotions {
            for request in requests {
                if seq(&request.target_version) < max_seq_by_role[&request.service_role] {
                    self.terminalize_superseded(recovery, &epochs, &request)?;
                    continue;
                }
                live_promotions.entry(wave).or_default().push(request);
            }
        }
        for requests in live_promotions.into_values() {
            for request in requests {
                self.insert(request);
            }
            self.drive_recovery_wave(recovery, &epochs)?;
        }
        Ok(())
    }

    /// Settle a restart record that a newer record for the same role has
    /// superseded, through the responder claim/transition protocol. The
    /// record is never processed: its target is not staged for activation.
    fn terminalize_superseded(
        &self,
        recovery: &dyn RecoveryPort,
        epochs: &BTreeMap<String, i64>,
        request: &RestartRequest,
    ) -> Result<(), K8sError> {
        let event_id = &request.event_id;
        match recovery.call(RecoveryRequest::Claim {
            event_id,
            epoch: epochs.get(event_id).copied(),
        })? {
            RecoveryResponse::Claimed { claim, input } => {
                let staged = RecoveryRecord {
                    event_id: event_id.clone(),
                    epoch: claim.epoch,
                    input,
                };
                if staged.restart_request()? != *request {
                    return Err(K8sError::Validation(
                        "recovery triage claim differs from enumerated restart".into(),
                    ));
                }
                recovery.transition(&claim, RecoveryOutcome::Failed)?;
                eprintln!(
                    "forge-release-orchestrator: release.orchestrator.recovery_superseded event_id={event_id} role={} target={}",
                    request.service_role, request.target_version
                );
                Ok(())
            }
            RecoveryResponse::Terminal => Ok(()),
            _ => Err(K8sError::NotReady(
                "restart triage claim unavailable".into(),
            )),
        }
    }

    fn drive_recovery_wave(
        &mut self,
        recovery: &dyn RecoveryPort,
        epochs: &BTreeMap<String, i64>,
    ) -> Result<(), K8sError> {
        let terminal_failures = BTreeSet::new();
        while let Some(step) = self.drive_next_batch(Some(recovery), epochs, &terminal_failures) {
            if let BatchStepResult::Failed { error, .. } = step {
                // A deterministic (validation-class) failure has already
                // terminalized the batch's records inside the claimed batch,
                // so the failure is settled: recovery continues with the
                // remaining records instead of aborting the boot on a record
                // that can never succeed. Transient failures keep the
                // fail-closed behavior.
                if classify_delivery_error(&error) == DeliveryFailureClass::Validation {
                    eprintln!(
                        "forge-release-orchestrator: release.orchestrator.recovery_terminal_failure: {error}"
                    );
                    continue;
                }
                return Err(error);
            }
        }
        if !self.pending.is_empty() {
            return Err(K8sError::NotReady(
                "recovering restart wave is incomplete".into(),
            ));
        }
        Ok(())
    }

    /// Gate readiness on recovery with a finite retry count and exponential backoff.
    pub fn recover_on_boot(
        &mut self,
        recovery: &RestartRecovery<'_>,
        sleep: impl FnMut(Duration),
    ) -> Result<(), K8sError> {
        self.recover_on_boot_impl(recovery, sleep)
    }

    fn recover_on_boot_impl(
        &mut self,
        recovery: &dyn RecoveryPort,
        mut sleep: impl FnMut(Duration),
    ) -> Result<(), K8sError> {
        const ATTEMPTS: usize = 3;
        for attempt in 1..=ATTEMPTS {
            let Err(error) = self.recover_restarts_impl(recovery) else {
                return Ok(());
            };
            eprintln!(
                "forge-release-orchestrator: release.orchestrator.boot_recovery_failed attempt={attempt}/{ATTEMPTS}: {error}"
            );
            if let Err(defect) = self.record_recovery_defect(attempt, &error) {
                eprintln!(
                    "forge-release-orchestrator: could not publish boot recovery defect: {defect}"
                );
            }
            if attempt == ATTEMPTS {
                return Err(error);
            }
            sleep(Duration::from_secs(1 << (attempt - 1)));
        }
        unreachable!("boot attempt loop always returns on its final attempt");
    }

    fn record_recovery_defect(&self, attempt: usize, error: &K8sError) -> Result<(), K8sError> {
        let payload = serde_json::to_vec(&serde_json::json!({
            "schema_version": 1,
            "kind": "release.orchestrator.boot_recovery_failed@1",
            "failed_tier": DEFECT_TIER,
            "attempt": attempt,
            "failure_reason": error.to_string(),
        }))
        .map_err(|error| K8sError::Parse(error.to_string()))?;
        self.defects.execute(DefectRecord {
            stream: DEFECT_STREAM.into(),
            subject: "forge.defects.release.recovery".into(),
            payload,
        })
    }

    fn run_batch(&mut self, roles: &[String]) -> Result<Vec<OrchestratorOutcome>, K8sError> {
        let requests: Vec<RestartRequest> = roles
            .iter()
            .map(|role| {
                self.pending.get(role).cloned().ok_or_else(|| {
                    K8sError::Validation(format!("missing pending request for {role}"))
                })
            })
            .collect::<Result<_, _>>()?;
        for request in &requests {
            let response = self.pointers.execute(PointerRequest::EnsureLatest {
                role: request.service_role.clone(),
                target_version: request.target_version.clone(),
            })?;
            if response != PointerResponse::LatestEnsured {
                return Err(K8sError::Io("pointer adapter did not ensure latest".into()));
            }
            self.restart(request)?;
        }
        let mut watches = Vec::with_capacity(requests.len());
        for request in &requests {
            watches.push(self.watch(request)?);
        }
        if watches.iter().all(|watch| watch.ready) {
            requests
                .iter()
                .map(|request| self.activate(request))
                .collect()
        } else {
            let mut outcomes = Vec::with_capacity(requests.len());
            for (request, watch) in requests.iter().zip(watches.iter()) {
                outcomes.push(self.rollback(request, &watch.startup_log)?);
            }
            Ok(outcomes)
        }
    }

    fn restart(&self, request: &RestartRequest) -> Result<(), K8sError> {
        match self.deploy.execute(DeployRequest::Restart {
            namespace: request.namespace.clone(),
            deployment: request.deployment.clone(),
        })? {
            DeployResponse::Restarted => Ok(()),
            DeployResponse::Readiness { .. } => Err(K8sError::Validation(
                "deployment restart port returned a readiness observation".into(),
            )),
        }
    }

    fn watch(&self, request: &RestartRequest) -> Result<Readiness, K8sError> {
        match self.deploy.execute(DeployRequest::WatchReadiness {
            namespace: request.namespace.clone(),
            deployment: request.deployment.clone(),
            bound: self.readiness_bound,
        })? {
            DeployResponse::Readiness { ready, startup_log } => {
                Ok(Readiness { ready, startup_log })
            }
            DeployResponse::Restarted => Err(K8sError::Validation(
                "readiness watch returned a restart acknowledgement".into(),
            )),
        }
    }

    fn activate(&mut self, request: &RestartRequest) -> Result<OrchestratorOutcome, K8sError> {
        let mut keep = vec![request.target_version.clone()];
        if let Some(previous) = &request.from_version {
            keep.push(previous.clone());
        }
        self.pointers.execute(PointerRequest::PruneExcept {
            role: request.service_role.clone(),
            keep,
        })?;
        self.activated.insert(
            request.service_role.clone(),
            Activated {
                version: request.target_version.clone(),
                abi_epoch: request.abi_epoch,
            },
        );
        self.pending.remove(&request.service_role);
        Ok(OrchestratorOutcome {
            service_role: request.service_role.clone(),
            settlement: Settlement::Activated {
                version: request.target_version.clone(),
            },
        })
    }

    fn rollback(
        &mut self,
        request: &RestartRequest,
        startup_log: &str,
    ) -> Result<OrchestratorOutcome, K8sError> {
        let previous_version = if request.from_version.is_none() {
            None
        } else {
            match self
                .pointers
                .execute(PointerRequest::RevertLatestToPrevious {
                    role: request.service_role.clone(),
                })? {
                PointerResponse::Reverted { previous_version } => Some(previous_version),
                PointerResponse::NoPrevious => None,
                PointerResponse::Pruned { .. } => {
                    return Err(K8sError::Validation(
                        "owned pointer revert returned a prune result".into(),
                    ))
                }
                PointerResponse::LatestEnsured => {
                    return Err(K8sError::Validation(
                        "owned pointer revert returned an ensure result".into(),
                    ))
                }
            }
        };
        if previous_version.is_some() {
            self.restart(request)?;
            let _ = self.watch(request)?;
        }
        self.file_defect(
            request,
            previous_version.as_deref(),
            startup_log,
            previous_version.is_some(),
        )?;
        self.pending.remove(&request.service_role);
        Ok(OrchestratorOutcome {
            service_role: request.service_role.clone(),
            settlement: Settlement::RolledBack { previous_version },
        })
    }

    fn file_defect(
        &self,
        request: &RestartRequest,
        previous_version: Option<&str>,
        startup_log: &str,
        reverted: bool,
    ) -> Result<(), K8sError> {
        let log = startup_log.chars().take(4096).collect::<String>();
        let body = DefectBody {
            schema_version: 1,
            failed_tier: DEFECT_TIER,
            service_role: request.service_role.clone(),
            namespace: request.namespace.clone(),
            deployment: request.deployment.clone(),
            target_version: request.target_version.clone(),
            previous_version: previous_version.map(str::to_string),
            abi_epoch: request.abi_epoch,
            staged_manifest_sha256: request.staged_manifest_sha256.clone(),
            rca: RollbackRcaEvidence {
                role: &request.service_role,
                version: &request.target_version,
                failure_signal: if log.is_empty() {
                    "release readiness failed"
                } else {
                    &log
                },
                restart_event_id: &request.event_id,
                caught_at_stage: "stage4_qa",
                discovery_source: "release_readiness",
            },
            startup_log: &log,
            reverted,
        };
        let payload = serde_json::to_vec(&body).map_err(|err| K8sError::Parse(err.to_string()))?;
        self.defects.execute(DefectRecord {
            stream: DEFECT_STREAM.into(),
            subject: format!("forge.defects.release.{}", request.service_role),
            payload,
        })?;
        Ok(())
    }
}

struct Readiness {
    ready: bool,
    startup_log: String,
}

enum BatchStepResult {
    Settled(Vec<OrchestratorOutcome>),
    Failed { roles: Vec<String>, error: K8sError },
}

struct ValidDelivery {
    delivery: forge_clients::jetstream::Delivery,
    request: RestartRequest,
    stream_sequence: u64,
    delivery_count: i64,
    settled: bool,
}

fn build_dead_letter(
    subject: &str,
    stream_sequence: u64,
    delivery_count: i64,
    max_deliver: i64,
    payload: &[u8],
    failure_class: DeadLetterReasonKind,
    failure_reason: &str,
    recorded_at_unix_secs: u64,
) -> OrchestratorDeadLetter {
    let reason: String = failure_reason
        .chars()
        .take(MAX_DEAD_LETTER_REASON_CHARS)
        .collect();
    OrchestratorDeadLetter {
        schema_version: 1,
        kind: ORCHESTRATOR_DLQ_KIND.into(),
        failed_tier: DEFECT_TIER.into(),
        stream: ORCHESTRATOR_STREAM.into(),
        consumer: ORCHESTRATOR_CONSUMER.into(),
        subject: subject.to_string(),
        stream_sequence,
        delivery_count,
        max_deliver,
        payload_sha256: payload_sha256_hex(payload),
        payload_bytes: payload.len(),
        failure_class,
        failure_reason: reason,
        recorded_at_unix_secs,
    }
}

fn settle_dead_letter<D, P, N>(
    session: &JetStreamSession,
    orchestrator: &ReleaseOrchestrator<D, P, N>,
    delivery: &forge_clients::jetstream::Delivery,
    record: OrchestratorDeadLetter,
    retry_backoff: Duration,
) -> DeliveryDisposition
where
    D: IoClient<Request = DeployRequest, Response = DeployResponse, Error = K8sError>,
    P: IoClient<Request = PointerRequest, Response = PointerResponse, Error = K8sError>,
    N: IoClient<Request = DefectRecord, Response = (), Error = K8sError>,
{
    let ack = AcknowledgeClient { session, delivery };
    // Durability before termination: only send +TERM after the dead-letter
    // record has been durably published to FORGE_DEFECTS.
    match orchestrator.record_dead_letter(&record) {
        Ok(()) => {
            if let Err(err) = ack.terminate() {
                return DeliveryDisposition::Retried {
                    subject: record.subject,
                    stream_sequence: record.stream_sequence,
                    delivery_count: record.delivery_count,
                    failure_reason: format!("dead-letter recorded but ack-term failed: {err}"),
                };
            }
            DeliveryDisposition::DeadLettered(record)
        }
        Err(err) => {
            let _ = ack.retry_after(retry_backoff);
            DeliveryDisposition::Retried {
                subject: record.subject,
                stream_sequence: record.stream_sequence,
                delivery_count: record.delivery_count,
                failure_reason: format!("failed to persist dead-letter record: {err}"),
            }
        }
    }
}

fn validate_delivery_subject_and_payload(
    subject: &str,
    payload: &[u8],
) -> Result<RestartRequest, K8sError> {
    if !subject.starts_with(ORCHESTRATOR_SUBJECT_PREFIX) {
        return Err(K8sError::Validation(format!(
            "unexpected orchestrator subject {subject}"
        )));
    }
    parse_restart_payload(payload)
}

/// Pull up to one wave (`RESTART_ORDER.len()`) of deliveries from
/// `FORGE_ORCHESTRATOR`, dead-letter and terminate deterministic poison
/// payloads immediately (without head-blocking subsequent valid payloads),
/// retry transient failures with backoff up to `config.max_deliver`, and
/// dead-letter + terminate deliveries that exhaust `config.max_deliver`.
pub fn consume_orchestrator_batch<D, P, N>(
    session: &JetStreamSession,
    orchestrator: &mut ReleaseOrchestrator<D, P, N>,
    recovery: &RestartRecovery<'_>,
    config: &ConsumerBatchConfig,
    now_unix_secs: u64,
) -> Result<BatchReport, K8sError>
where
    D: IoClient<Request = DeployRequest, Response = DeployResponse, Error = K8sError>,
    P: IoClient<Request = PointerRequest, Response = PointerResponse, Error = K8sError>,
    N: IoClient<Request = DefectRecord, Response = (), Error = K8sError>,
{
    consume_orchestrator_batch_inner(session, orchestrator, Some(recovery), config, now_unix_secs)
}

fn consume_orchestrator_batch_inner<D, P, N>(
    session: &JetStreamSession,
    orchestrator: &mut ReleaseOrchestrator<D, P, N>,
    recovery: Option<&RestartRecovery<'_>>,
    config: &ConsumerBatchConfig,
    now_unix_secs: u64,
) -> Result<BatchReport, K8sError>
where
    D: IoClient<Request = DeployRequest, Response = DeployResponse, Error = K8sError>,
    P: IoClient<Request = PointerRequest, Response = PointerResponse, Error = K8sError>,
    N: IoClient<Request = DefectRecord, Response = (), Error = K8sError>,
{
    let max_deliver = config.max_deliver.clamp(2, 100);
    let mut deliveries = Vec::new();
    let mut wait = config.initial_wait;
    while deliveries.len() < RESTART_ORDER.len() {
        let pull = PullClient(session);
        let delivery = pull
            .execute(PullRequest {
                stream: ORCHESTRATOR_STREAM,
                consumer: ORCHESTRATOR_CONSUMER.into(),
                wait,
            })
            .map_err(|err| K8sError::NotReady(err.to_string()))?;
        let Some(delivery) = delivery else {
            break;
        };
        deliveries.push(delivery);
        wait = config.drain_wait;
    }

    let pulled = deliveries.len();
    if pulled == 0 {
        return Ok(BatchReport::default());
    }

    let mut report = BatchReport {
        pulled,
        outcomes: Vec::new(),
        dispositions: Vec::with_capacity(pulled),
    };
    let mut valid_deliveries = Vec::with_capacity(pulled);

    // Phase 1: Deterministic admission/validation per delivery. Any poison
    // payload is immediately dead-lettered to FORGE_DEFECTS and terminated
    // (+TERM) without aborting or head-blocking valid payloads in the wave.
    for delivery in deliveries {
        let subject = delivery.subject().to_string();
        let stream_sequence = delivery.stream_sequence().unwrap_or(0);
        let delivery_count = delivery.delivery_count().unwrap_or(1);
        match validate_delivery_subject_and_payload(&subject, delivery.payload()) {
            Ok(request) => {
                valid_deliveries.push(ValidDelivery {
                    delivery,
                    request,
                    stream_sequence,
                    delivery_count,
                    settled: false,
                });
            }
            Err(err) => {
                debug_assert_eq!(
                    classify_delivery_error(&err),
                    DeliveryFailureClass::Validation
                );
                let record = build_dead_letter(
                    &subject,
                    stream_sequence,
                    delivery_count,
                    max_deliver,
                    delivery.payload(),
                    DeadLetterReasonKind::DeterministicValidation,
                    &err.to_string(),
                    now_unix_secs,
                );
                let disposition = settle_dead_letter(
                    session,
                    orchestrator,
                    &delivery,
                    record,
                    config.retry_backoff,
                );
                report.dispositions.push(disposition);
            }
        }
    }

    if valid_deliveries.is_empty() {
        return Ok(report);
    }

    // Phase 2: Enqueue validated requests and execute ready batches in
    // dependency order, isolating transient retries from permanent dead-letters.
    let pre_existing_pending = orchestrator.pending_roles();
    for entry in &valid_deliveries {
        orchestrator.insert(entry.request.clone());
    }

    let epochs = BTreeMap::new();
    let terminal_failures = valid_deliveries
        .iter()
        .filter(|entry| entry.delivery_count >= max_deliver)
        .map(|entry| entry.request.event_id.clone())
        .collect();
    while let Some(step) = orchestrator.drive_next_batch(
        recovery.map(|port| port as &dyn RecoveryPort),
        &epochs,
        &terminal_failures,
    ) {
        match step {
            BatchStepResult::Settled(batch_outcomes) => {
                for entry in &mut valid_deliveries {
                    if entry.settled
                        || !batch_outcomes
                            .iter()
                            .any(|outcome| outcome.service_role == entry.request.service_role)
                    {
                        continue;
                    }
                    AcknowledgeClient {
                        session,
                        delivery: &entry.delivery,
                    }
                    .execute(())
                    .map_err(|err| K8sError::NotReady(err.to_string()))?;
                    entry.settled = true;
                    report.dispositions.push(DeliveryDisposition::Acked {
                        subject: entry.delivery.subject().to_string(),
                        stream_sequence: entry.stream_sequence,
                        service_role: entry.request.service_role.clone(),
                    });
                }
                report.outcomes.extend(batch_outcomes);
            }
            BatchStepResult::Failed { roles, error } => {
                let class = classify_delivery_error(&error);
                let reason = error.to_string();
                let mut any_retried = false;
                for entry in &mut valid_deliveries {
                    if entry.settled
                        || !roles.iter().any(|role| role == &entry.request.service_role)
                    {
                        continue;
                    }
                    let should_dead_letter = class == DeliveryFailureClass::Validation
                        || entry.delivery_count >= max_deliver;
                    if should_dead_letter {
                        let kind = if class == DeliveryFailureClass::Validation {
                            DeadLetterReasonKind::DeterministicValidation
                        } else {
                            DeadLetterReasonKind::MaxDeliverExhausted
                        };
                        let record = build_dead_letter(
                            entry.delivery.subject(),
                            entry.stream_sequence,
                            entry.delivery_count,
                            max_deliver,
                            entry.delivery.payload(),
                            kind,
                            &reason,
                            now_unix_secs,
                        );
                        let disposition = settle_dead_letter(
                            session,
                            orchestrator,
                            &entry.delivery,
                            record,
                            config.retry_backoff,
                        );
                        if matches!(disposition, DeliveryDisposition::Retried { .. }) {
                            any_retried = true;
                        }
                        entry.settled = true;
                        report.dispositions.push(disposition);
                    } else {
                        let _ = AcknowledgeClient {
                            session,
                            delivery: &entry.delivery,
                        }
                        .retry_after(config.retry_backoff);
                        entry.settled = true;
                        any_retried = true;
                        report.dispositions.push(DeliveryDisposition::Retried {
                            subject: entry.delivery.subject().to_string(),
                            stream_sequence: entry.stream_sequence,
                            delivery_count: entry.delivery_count,
                            failure_reason: reason.clone(),
                        });
                    }
                }
                if any_retried {
                    // Preserve dependency order when a prerequisite is being
                    // retried: defer remaining unsettled deliveries from this
                    // wave instead of running downstream roles ahead of it.
                    for entry in &mut valid_deliveries {
                        if entry.settled {
                            continue;
                        }
                        if !pre_existing_pending.contains(&entry.request.service_role) {
                            orchestrator.discard_pending(&entry.request.service_role);
                        }
                        let _ = AcknowledgeClient {
                            session,
                            delivery: &entry.delivery,
                        }
                        .retry_after(config.retry_backoff);
                        entry.settled = true;
                        report.dispositions.push(DeliveryDisposition::Retried {
                            subject: entry.delivery.subject().to_string(),
                            stream_sequence: entry.stream_sequence,
                            delivery_count: entry.delivery_count,
                            failure_reason: format!(
                                "deferred behind transient batch failure: {reason}"
                            ),
                        });
                    }
                    break;
                }
            }
        }
    }

    // Settle any remaining valid deliveries (idempotent replays already
    // activated, superseded versions, or ABI-coupled holds).
    for entry in &mut valid_deliveries {
        if entry.settled {
            continue;
        }
        if orchestrator.is_pending(&entry.request.service_role) {
            report
                .dispositions
                .push(DeliveryDisposition::PendingCoupled {
                    subject: entry.delivery.subject().to_string(),
                    stream_sequence: entry.stream_sequence,
                    service_role: entry.request.service_role.clone(),
                });
        } else {
            AcknowledgeClient {
                session,
                delivery: &entry.delivery,
            }
            .execute(())
            .map_err(|err| K8sError::NotReady(err.to_string()))?;
            entry.settled = true;
            report.dispositions.push(DeliveryDisposition::Acked {
                subject: entry.delivery.subject().to_string(),
                stream_sequence: entry.stream_sequence,
                service_role: entry.request.service_role.clone(),
            });
        }
    }

    Ok(report)
}

#[derive(Serialize)]
struct DefectBody<'a> {
    schema_version: u16,
    failed_tier: &'static str,
    service_role: String,
    namespace: String,
    deployment: String,
    target_version: String,
    previous_version: Option<String>,
    abi_epoch: u32,
    staged_manifest_sha256: String,
    startup_log: &'a str,
    reverted: bool,
    rca: RollbackRcaEvidence<'a>,
}

#[derive(Serialize)]
struct RollbackRcaEvidence<'a> {
    role: &'a str,
    version: &'a str,
    failure_signal: &'a str,
    restart_event_id: &'a str,
    caught_at_stage: &'static str,
    discovery_source: &'static str,
}

/// Parse the `release.service.restart_request@1` broker payload.
///
/// The payload carries ten required fields. The forge-work DeliveryEvent
/// envelope that the kernel outbox relay publishes additionally carries
/// `promotion_seq` and `coupled_roles`; those are accepted and ignored
/// here (ordering and coupling are the publisher/stager side's concern),
/// so the bare form and the envelope form parse identically.
pub fn parse_restart_payload(bytes: &[u8]) -> Result<RestartRequest, K8sError> {
    if bytes.len() > 8 * 1024 {
        return Err(K8sError::Validation("restart payload exceeds 8 KiB".into()));
    }
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|err| K8sError::Parse(err.to_string()))?;
    let object = value
        .as_object()
        .ok_or_else(|| K8sError::Validation("restart payload must be a JSON object".into()))?;
    // Closed field set: the ten required fields plus the two DeliveryEvent
    // envelope fields. Anything else is a contract violation.
    const ALLOWED_FIELDS: [&str; 12] = [
        "schema_version",
        "kind",
        "event_id",
        "service_role",
        "namespace",
        "deployment",
        "from_version",
        "target_version",
        "promotion_seq",
        "abi_epoch",
        "staged_manifest_sha256",
        "coupled_roles",
    ];
    for key in object.keys() {
        if !ALLOWED_FIELDS.contains(&key.as_str()) {
            return Err(K8sError::Validation(format!(
                "unexpected restart payload field {key}"
            )));
        }
    }
    let field = |name: &str| {
        object
            .get(name)
            .ok_or_else(|| K8sError::Validation(format!("missing {name}")))
    };
    if field("schema_version")?.as_u64() != Some(1)
        || field("kind")?.as_str() != Some("release.service.restart_request@1")
    {
        return Err(K8sError::Validation("unsupported restart payload".into()));
    }
    let event_id = required_str(field("event_id")?)?;
    if !is_uuid(&event_id) {
        return Err(K8sError::Validation(
            "restart event_id is not a uuid".into(),
        ));
    }
    let from_version = match field("from_version")? {
        serde_json::Value::Null => None,
        serde_json::Value::String(text) => Some(text.clone()),
        _ => {
            return Err(K8sError::Validation(
                "from_version must be a string or null".into(),
            ))
        }
    };
    let request = RestartRequest {
        event_id,
        service_role: required_str(field("service_role")?)?,
        namespace: required_str(field("namespace")?)?,
        deployment: required_str(field("deployment")?)?,
        from_version,
        target_version: required_str(field("target_version")?)?,
        abi_epoch: field("abi_epoch")?
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .ok_or_else(|| K8sError::Validation("abi_epoch must be a u32".into()))?,
        staged_manifest_sha256: required_str(field("staged_manifest_sha256")?)?,
    };
    validate_request(&request)?;
    Ok(request)
}

fn required_str(value: &serde_json::Value) -> Result<String, K8sError> {
    value
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .ok_or_else(|| K8sError::Validation("expected a non-empty string".into()))
}

pub fn validate_request(request: &RestartRequest) -> Result<(), K8sError> {
    let identity = SERVICES
        .iter()
        .find(|(role, _, _)| *role == request.service_role)
        .ok_or_else(|| K8sError::Validation("unknown service role".into()))?;
    if request.namespace != identity.1 || request.deployment != identity.2 {
        return Err(K8sError::Validation(
            "restart request deployment does not match the role allowlist".into(),
        ));
    }
    if !valid_version(&request.target_version)
        || request.abi_epoch == 0
        || !is_hex(&request.staged_manifest_sha256, 64)
        || !is_uuid(&request.event_id)
        || request
            .from_version
            .as_deref()
            .is_some_and(|previous| !valid_version(previous) || previous == request.target_version)
    {
        return Err(K8sError::Validation(
            "invalid service restart request".into(),
        ));
    }
    Ok(())
}

fn valid_version(value: &str) -> bool {
    let Some((seq_text, short_commit)) = value.split_once('-') else {
        return false;
    };
    (6..=20).contains(&seq_text.len())
        && seq_text.bytes().all(|byte| byte.is_ascii_digit())
        && short_commit.len() == 8
        && is_hex(short_commit, 8)
}

fn is_uuid(value: &str) -> bool {
    let mut parts = value.split('-');
    let widths = [8, 4, 4, 4, 12];
    widths
        .iter()
        .all(|width| parts.next().is_some_and(|part| is_hex(part, *width)))
        && parts.next().is_none()
}

fn is_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn seq(version: &str) -> u64 {
    version
        .split_once('-')
        .and_then(|(seq_text, _)| seq_text.parse().ok())
        .unwrap_or(0)
}

fn coupled_partner(role: &str) -> Option<&'static str> {
    COUPLED_ON_EPOCH.iter().find_map(|pair| {
        if pair[0] == role {
            Some(pair[1])
        } else if pair[1] == role {
            Some(pair[0])
        } else {
            None
        }
    })
}

fn ordered_pair(left: &str, right: &str) -> [&'static str; 2] {
    let left_at = RESTART_ORDER
        .iter()
        .position(|role| *role == left)
        .unwrap_or(0);
    let right_at = RESTART_ORDER
        .iter()
        .position(|role| *role == right)
        .unwrap_or(0);
    if left_at <= right_at {
        [RESTART_ORDER[left_at], RESTART_ORDER[right_at]]
    } else {
        [RESTART_ORDER[right_at], RESTART_ORDER[left_at]]
    }
}

/// Filesystem adapter that rewrites `/owned/latest` onto `/owned/previous`.
pub struct FsOwnedPointer<F> {
    fs: F,
    roots: BTreeMap<String, PathBuf>,
}

impl<F> FsOwnedPointer<F> {
    pub fn new(fs: F, roots: BTreeMap<String, PathBuf>) -> Self {
        Self { fs, roots }
    }

    fn root(&self, role: &str) -> Result<&Path, K8sError> {
        self.roots
            .get(role)
            .map(PathBuf::as_path)
            .ok_or_else(|| K8sError::Validation(format!("no owned root configured for {role}")))
    }
}

impl<F> IoClient for FsOwnedPointer<F>
where
    F: FsOps,
{
    type Request = PointerRequest;
    type Response = PointerResponse;
    type Error = K8sError;

    fn execute(&self, request: PointerRequest) -> Result<PointerResponse, K8sError> {
        match request {
            PointerRequest::EnsureLatest {
                role,
                target_version,
            } => {
                if !valid_version(&target_version) {
                    return Err(K8sError::Validation("invalid owned release version".into()));
                }
                let root = self.root(&role)?;
                let latest = root.join("latest");
                let target = Path::new("versions").join(target_version);
                let existing = read_link_optional(&self.fs, &latest)?;
                if existing.as_ref() != Some(&target) {
                    if !self.fs.is_dir(root.join(&target)).map_err(fs_err)? {
                        // A missing owned target is deterministic: no retry
                        // can stage it, so classify it as validation and let
                        // the caller terminalize the restart record instead
                        // of retrying it on every boot.
                        return Err(K8sError::Validation(
                            "target owned release is absent".into(),
                        ));
                    }
                    let FsResponse::Path(staging) = self
                        .fs
                        .execute(FsRequest::CreateTempDir {
                            parent: Some(root.to_path_buf()),
                            prefix: ".ensure-latest".into(),
                        })
                        .map_err(fs_err)?
                    else {
                        return Err(K8sError::Io("pointer staging returned no path".into()));
                    };
                    let pending = staging.join("latest");
                    let replace = self
                        .fs
                        .execute(FsRequest::SymlinkDir {
                            target,
                            link: pending.clone(),
                        })
                        .and_then(|_| {
                            self.fs.execute(FsRequest::Rename {
                                from: pending,
                                to: latest,
                            })
                        });
                    let cleanup = self.fs.execute(FsRequest::RemoveDirAll(staging));
                    replace.map_err(fs_err)?;
                    cleanup.map_err(fs_err)?;
                }
                Ok(PointerResponse::LatestEnsured)
            }
            PointerRequest::RevertLatestToPrevious { role } => {
                let root = self.root(&role)?;
                let previous_link = root.join("previous");
                if !is_symlink(&self.fs, &previous_link)? && !exists(&self.fs, &previous_link)? {
                    return Ok(PointerResponse::NoPrevious);
                }
                let Some(previous) = read_link_optional(&self.fs, &previous_link)? else {
                    return Ok(PointerResponse::NoPrevious);
                };
                let version = previous
                    .file_name()
                    .and_then(|name| name.to_str())
                    .filter(|name| valid_version(name))
                    .ok_or_else(|| {
                        K8sError::Validation(
                            "previous owned pointer is not a release version".into(),
                        )
                    })?;
                let latest = root.join("latest");
                if is_symlink(&self.fs, &latest)? || exists(&self.fs, &latest)? {
                    self.fs
                        .execute(FsRequest::RemoveFile(latest.clone()))
                        .map_err(fs_err)?;
                }
                self.fs
                    .execute(FsRequest::SymlinkDir {
                        target: previous.clone(),
                        link: latest,
                    })
                    .map_err(fs_err)?;
                Ok(PointerResponse::Reverted {
                    previous_version: version.to_string(),
                })
            }
            PointerRequest::PruneExcept { role, keep } => {
                let versions = self.root(&role)?.join("versions");
                let entries = match self.fs.execute(FsRequest::ListDir(versions.clone())) {
                    Ok(FsResponse::Entries(entries)) => entries,
                    Ok(_) => {
                        return Err(K8sError::Io(
                            "owned version listing was not a directory".into(),
                        ))
                    }
                    Err(FsError::NotFound(_)) => Vec::new(),
                    Err(err) => return Err(fs_err(err)),
                };
                let mut removed = Vec::new();
                for entry in entries {
                    if keep.iter().any(|kept| kept == &entry) || !valid_version(&entry) {
                        continue;
                    }
                    self.fs
                        .execute(FsRequest::RemoveDirAll(versions.join(&entry)))
                        .map_err(fs_err)?;
                    removed.push(entry);
                }
                removed.sort();
                Ok(PointerResponse::Pruned { removed })
            }
        }
    }
}

fn is_symlink<F: FsOps>(fs: &F, path: &Path) -> Result<bool, K8sError> {
    match fs
        .execute(FsRequest::IsSymlink(path.to_path_buf()))
        .map_err(fs_err)?
    {
        FsResponse::Bool(flag) => Ok(flag),
        _ => Err(K8sError::Io(format!(
            "is_symlink {} returned non-boolean",
            path.display()
        ))),
    }
}

fn exists<F: FsOps>(fs: &F, path: &Path) -> Result<bool, K8sError> {
    match fs
        .execute(FsRequest::Exists(path.to_path_buf()))
        .map_err(fs_err)?
    {
        FsResponse::Bool(flag) => Ok(flag),
        _ => Err(K8sError::Io(format!(
            "exists {} returned non-boolean",
            path.display()
        ))),
    }
}

fn read_link_optional<F: FsOps>(fs: &F, path: &Path) -> Result<Option<PathBuf>, K8sError> {
    match fs.execute(FsRequest::ReadLink(path.to_path_buf())) {
        Ok(FsResponse::Path(target)) => Ok(Some(target)),
        Ok(_) => Err(K8sError::Io(format!(
            "read_link {} returned no path",
            path.display()
        ))),
        Err(FsError::NotFound(_)) => Ok(None),
        Err(err) => Err(fs_err(err)),
    }
}

fn fs_err(err: FsError) -> K8sError {
    K8sError::Io(err.to_string())
}

#[cfg(test)]
#[path = "orchestrator_tests.rs"]
mod tests;
