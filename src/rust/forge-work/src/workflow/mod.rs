//! work_workflow.py's WorkflowStore + WorkflowCoordinator: the
//! DB-only autonomous workflow coordinator. Native tasks run
//! through the ordinary worker; this service owns delegated state
//! transitions over WorkflowTx, including base resume/plan/review writes on
//! the same locked SQL transaction through closed typed capabilities.
//!
//! Error mapping: Python's process() catches (Rejected,
//! ValueError, KeyError) around the savepoint block. Here,
//! WorkError::Rejected is the Rejected path, PeerReviewError
//! carries its own diagnostics, and WorkError::Store stands in
//! for the ValueError/KeyError class (DTO validation raises Store
//! with the Python message). A genuine database failure therefore
//! also escalates rather than propagating; in practice the
//! escalation writes then fail too and the transaction rolls
//! back, converging with Python's outcome.

use std::cell::RefCell;

use serde_json::{json, Value};
use uuid::Uuid;

use crate::decision_requests::{PlanDecideRequest, ReviewDecideRequest};
use crate::peer_review::{IncompleteApproval, PeerReviewError};
use crate::pinned_recipe::PinnedRecipe;
use crate::work_actors::{Actor, ActorKind};
use crate::work_error::WorkError;
use crate::work_requests::ResumeRequest;
use crate::workflow_policy::{CatalogProfile, ProjectWorkflowPolicy, WorkflowCatalog};
use crate::workflow_tx::{WorkflowTx, WorkflowTxFactory};

pub const MAX_TARGET_BYTES: usize = 64 * 1024 * 1024 + 65536;

/// work_workflow.py's recovery-ingress constants.
pub const NATIVE_DEADLINE_POLICY: &str = "forge-native-deadline-recovery-v1";
pub const NATIVE_DEADLINE_EVENT_POLICY: &str = "forge-native-deadline-event-recovery-v1";
pub const NATIVE_DEADLINE_RETRIES: i64 = 1;
pub const PEER_WIRE_REPLAY_POLICY: &str = "forge-peer-wire-replay-v1";
pub const PEER_CORRECTION_POLICY: &str = "forge-peer-correction-v1";
pub const PEER_WIRE_ERROR: &str = "Peer review could not safely continue: PeerReviewError";
pub const NATIVE_DEADLINE_NOTE: &str = "The previous writer stopped at its deadline; the reconciled workspace is preserved. Continue the SAME approved Plan. Inspect existing files and retained evidence, preserve completed work, finish focused checks and publish the final report promptly. Do not repeat full cold repository CI in this native turn: the independent verifier still runs ALL required fixed CI afterwards. Do not weaken checks, add skips, commit, push or change scope.";

/// work_policy.NATIVE_POLICIES digests (the readiness probe's
/// policy filter). The canonical definitions live in
/// forge-work-worker's policy module and are pinned there by
/// tests; the worker crate is a sibling forge-work cannot
/// import, so the values are mirrored here.
pub const NATIVE_POLICY_DIGESTS: [&str; 2] = [
    "58a3f1c876630627ee01220b0d45524557cf3f4f685993f027ee31d9fe52d523",
    "223cba6fa54a1d6c809ed8ab84d7b96b140962e5dbe026bc28cc3a42a29b3130",
];

/// work_workflow._ready_for_recipe: a fresh readiness row
/// covers the project and carries a profile entry whose
/// backend/model/mode match the pinned recipe exactly.
pub(crate) fn ready_for_recipe(
    rows: &[Value],
    project: &str,
    profile: &str,
    mode: &str,
    recipe: &crate::pinned_recipe::PinnedRecipe,
) -> bool {
    if recipe.version != 2 {
        return false;
    }
    rows.iter().any(|row| {
        let projects = row["projects"].as_array().cloned().unwrap_or_default();
        if !projects.iter().any(|entry| entry.as_str() == Some(project)) {
            return false;
        }
        let profiles = row["profiles"].as_array().cloned().unwrap_or_default();
        profiles.iter().any(|entry| {
            entry["alias"].as_str() == Some(profile)
                && entry["backend"].as_str() == Some(recipe.backend.as_str())
                && entry["model"].as_str() == Some(recipe.model.as_str())
                && entry["modes"]
                    .as_array()
                    .map(|modes| modes.iter().any(|m| m.as_str() == Some(mode)))
                    .unwrap_or(false)
        })
    })
}

pub fn coordinator_actor() -> Actor {
    Actor::new(ActorKind::Coordinator, "forge-coordinator")
}

pub fn operator_actor(owner: &str) -> Actor {
    Actor::new(ActorKind::Operator, owner)
}

pub(crate) fn actor_json(actor: &Actor) -> Value {
    json!({"kind": actor.kind.as_str(), "id": actor.id})
}

/// work_config.prepare_title: a bounded single-line title from
/// the first non-blank prompt line.
pub fn prepare_title(prompt: &str) -> Result<String, WorkError> {
    let first = prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or_else(|| WorkError::store("Prompt must contain a non-blank line"))?;
    let collapsed = first.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut trimmed: String = collapsed.chars().take(128).collect();
    while trimmed.len() > 512 {
        trimmed.pop();
    }
    let trimmed = trimmed.trim_end().to_string();
    if trimmed.is_empty() {
        return Err(WorkError::store("Prepared title is empty"));
    }
    Ok(trimmed)
}

pub(crate) fn native_deadline_phase(task_id: Uuid) -> String {
    format!("native_execution.deadline.{task_id}")
}

pub(crate) fn text<'a>(row: &'a Value, key: &str) -> &'a str {
    row.get(key).and_then(Value::as_str).unwrap_or_default()
}

pub(crate) fn uuid_of(row: &Value, key: &str) -> Uuid {
    row.get(key)
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .unwrap_or_default()
}

pub(crate) fn int_of(row: &Value, key: &str) -> i64 {
    row.get(key).and_then(Value::as_i64).unwrap_or_default()
}

pub(crate) fn bool_of(row: &Value, key: &str) -> bool {
    row.get(key).and_then(Value::as_bool).unwrap_or(false)
}

pub(crate) fn present(row: &Value, key: &str) -> bool {
    row.get(key).map(|value| !value.is_null()).unwrap_or(false)
}

pub(crate) fn truncate_chars(value: &str, limit: usize) -> String {
    value.chars().take(limit).collect()
}

/// The service's internal error: WorkError for domain rejections
/// and store failures, PeerReviewError where process() needs the
/// diagnostics.
#[derive(Debug)]
pub(crate) enum FlowError {
    Work(WorkError),
    Peer(PeerReviewError),
}

impl From<WorkError> for FlowError {
    fn from(error: WorkError) -> Self {
        FlowError::Work(error)
    }
}

impl From<PeerReviewError> for FlowError {
    fn from(error: PeerReviewError) -> Self {
        FlowError::Peer(error)
    }
}

impl From<String> for FlowError {
    fn from(message: String) -> Self {
        FlowError::Work(WorkError::store(message))
    }
}

pub(crate) type FlowResult<T> = Result<T, FlowError>;

pub(crate) fn denied() -> WorkError {
    WorkError::rejected(403, "denied")
}

pub(crate) fn mismatch() -> WorkError {
    WorkError::rejected(409, "result_mismatch")
}

/// Legacy standalone decision adapter retained for constructor compatibility.
/// Managed workflow decisions use WorkflowTx::transition so authority checks,
/// task/control writes and workflow/action updates share one transaction.
pub trait WorkflowDecisionPort {
    fn plan_decide(&self, request: &PlanDecideRequest) -> Result<Value, WorkError>;
    fn review_decide(&self, request: &ReviewDecideRequest) -> Result<Value, WorkError>;
    fn resume(&self, request: &ResumeRequest) -> Result<Value, WorkError>;
    /// WorkStore.handoff_author under a BoundAuthorHandoffAuthority
    /// minted by the handoff service (F5a): re-queues the stopped
    /// task under the delegated profile/recipe and returns the
    /// Python receipt document.
    /// WorkStore.resume under a BoundReviewerCorrectionAuthority
    /// (F5b): the adapter validates the authority against the
    /// locked task and the workflow/peer rows, then delegates
    /// to the S0 resume and returns the Python receipt
    /// document (with recipe_digest).
    fn resume_corrected(
        &self,
        request: &ResumeRequest,
        authority: &crate::reviewer_correction::BoundReviewerCorrectionAuthority,
    ) -> Result<Value, WorkError>;
    /// WorkStore.resume under a BoundNativeRetryAuthority
    /// (F5c feedback recovery): the adapter validates the
    /// authority against the locked task, then delegates to
    /// the S0 resume and returns the Python receipt document.
    fn resume_native_retry(
        &self,
        request: &ResumeRequest,
        authority: &crate::workflow_ingress::BoundNativeRetryAuthority,
    ) -> Result<Value, WorkError>;
    /// WorkStore.resume under a BoundPlanLineageAuthority
    /// (main delta 4c2ba8b, Plan lineage recovery): the
    /// adapter validates the authority against the locked
    /// task, then delegates to the S0 resume and returns the
    /// Python receipt document (with recipe_digest).
    fn resume_plan_lineage(
        &self,
        request: &ResumeRequest,
        authority: &crate::plan_lineage::BoundPlanLineageAuthority,
    ) -> Result<Value, WorkError>;
    /// WorkStore.review_decide under a BoundPreparationRetryAuthority
    /// (F5d owner verification v1): the adapter re-validates the
    /// authority against the locked task and review rows inside
    /// the decision transaction; the automatic infrastructure
    /// cap applies. Returns the Python result document.
    fn review_decide_preparation(
        &self,
        request: &ReviewDecideRequest,
        authority: &crate::workflow_ingress::BoundPreparationRetryAuthority,
    ) -> Result<Value, WorkError>;
    /// WorkStore.review_decide under a
    /// BoundOwnerVerificationAuthority (F5d): the adapter
    /// re-validates the authority and runs its validate_append
    /// inside the decision transaction; the automatic cap is
    /// skipped for this manual authority (the policy row must
    /// still exist). Returns the Python result document.
    fn review_decide_owner(
        &self,
        request: &ReviewDecideRequest,
        authority: &crate::owner_reverification::BoundOwnerVerificationAuthority,
    ) -> Result<Value, WorkError>;
    /// WorkStore.review_decide under a
    /// BoundPostfixVerificationAuthority (the M38 native-CI
    /// post-fix exception): the adapter re-validates the
    /// authority and runs its validate_append inside the
    /// decision transaction; the automatic cap is skipped for
    /// this manual authority (the policy row must still
    /// exist). Returns the Python result document.
    fn review_decide_postfix(
        &self,
        request: &ReviewDecideRequest,
        authority: &crate::native_ci_postfix::BoundPostfixVerificationAuthority,
    ) -> Result<Value, WorkError>;
    fn handoff_author(
        &self,
        command: &crate::operator_dtos::AuthorHandoff,
        target_profile: &str,
        recipe: &PinnedRecipe,
        workspace_digest: Option<&str>,
        authority: &crate::agent_handoff::BoundAuthorHandoffAuthority,
    ) -> Result<Value, WorkError>;
}

/// The execution-policy overlay (work_provider_model_route's
/// services implement this in F4e): selects future execution
/// only; historical authority remains in the frozen snapshot.
/// run_once receives the store because the Python provider's
/// scan drives store services (the fused split passes it
/// explicitly instead of holding a back-reference).
pub trait ExecutionPolicyHook {
    fn run_once(&self, flow: &WorkflowStore) -> Result<(), WorkError>;
    fn effective(&self, workflow: &Value) -> Result<Value, WorkError>;
    fn handles_quota(&self, workflow: &Value, task: &Value) -> bool;
}

/// A run_once recovery service (feedback recovery, delivery
/// repair).
pub trait RunOnceHook {
    fn run_once(&self) -> Result<(), WorkError>;
}

/// The external workflow pass in the coordinator loop.
pub trait ExternalWorkflowHook {
    fn run_once(&self) -> Result<bool, WorkError>;
}

/// Everything a correction hook needs, borrowed from the verdict
/// path's locked rows.
pub struct CorrectionContext<'a> {
    pub tx: &'a mut dyn WorkflowTx,
    pub workflow: &'a Value,
    pub review: &'a Value,
    pub task: &'a Value,
    pub critic: &'a Value,
    pub result: &'a Value,
    pub action: &'a Value,
}

/// reviewer_correction (F5): repairs an incomplete approval.
pub trait ReviewerCorrectionHook {
    fn correct(
        &self,
        ctx: CorrectionContext,
        error: &IncompleteApproval,
    ) -> Result<Value, WorkError>;
}

/// superseding_review (F5): recovers superseded reviews and
/// corrects transcription-defect verdicts.
pub trait SupersedingHook {
    fn recover(&self) -> Result<(), WorkError>;
    fn root_review_id(&self, tx: &mut dyn WorkflowTx, review: &Value) -> Result<Uuid, WorkError>;
    fn correct(
        &self,
        ctx: CorrectionContext,
        error: &PeerReviewError,
    ) -> Result<Option<Value>, WorkError>;
}

/// The coordinator's configuration (work_config.WorkConfig's
/// workflow-facing fields).
#[derive(Debug, Clone)]
pub struct CoordinatorConfig {
    pub owner: String,
    pub allowed_projects: Vec<String>,
    pub allowed_modes: Vec<String>,
    pub max_pending: i64,
    pub profiles: Vec<(String, CatalogProfile)>,
    pub project_workflows: Vec<(String, ProjectWorkflowPolicy)>,
    pub repair_policy: Value,
    pub workflow_policy_compatibility: String,
}

impl CoordinatorConfig {
    pub fn profile(&self, alias: &str) -> Option<&CatalogProfile> {
        self.profiles
            .iter()
            .find(|(name, _)| name == alias)
            .map(|(_, profile)| profile)
    }

    pub fn project_workflow(&self, alias: &str) -> Option<&ProjectWorkflowPolicy> {
        self.project_workflows
            .iter()
            .find(|(name, _)| name == alias)
            .map(|(_, policy)| policy)
    }
}

/// BoundDelegatedAuthority: an unserializable server-only
/// capability valid inside one locked transaction. The Python
/// checks cursor identity; here the transaction's scope_id
/// stands in for it.
pub struct BoundDelegatedAuthority {
    scope: u64,
    workflow: Value,
    action: Value,
    review: Value,
    verdict: Value,
}

impl BoundDelegatedAuthority {
    pub fn new(
        tx: &dyn WorkflowTx,
        workflow: &Value,
        action: &Value,
        review: &Value,
        verdict: &Value,
    ) -> BoundDelegatedAuthority {
        BoundDelegatedAuthority {
            scope: tx.scope_id(),
            workflow: workflow.clone(),
            action: action.clone(),
            review: review.clone(),
            verdict: verdict.clone(),
        }
    }

    pub fn validate(
        &self,
        tx: &mut dyn WorkflowTx,
        task: &Value,
        kind: &str,
    ) -> Result<(), WorkError> {
        if tx.scope_id() != self.scope
            || task["workflow_id"] != self.workflow["workflow_id"]
            || self.review["source_task_id"] != task["id"]
            || text(&self.review, "target_kind") != kind
        {
            return Err(denied());
        }
        let action_id = uuid_of(&self.action, "action_id");
        let state = tx
            .action_lease_state(action_id)?
            .ok_or_else(|| WorkError::rejected(409, "reconcile_required"))?;
        if state.0 != "leased"
            || state.1.as_deref() != self.action["lease_token"].as_str()
            || !state.2
        {
            return Err(WorkError::rejected(409, "reconcile_required"));
        }
        if text(task, "status") != "awaiting_review"
            || task["revision"] != self.review["source_revision"]
            || task["latest_attempt_id"] != self.review["source_attempt_id"]
        {
            return Err(mismatch());
        }
        let workflow_id = uuid_of(&self.workflow, "workflow_id");
        let state = tx.workflow_state(workflow_id)?.ok_or_else(denied)?;
        if !state.0 || ["cancelled", "completed", "escalated"].contains(&state.1.as_str()) {
            return Err(denied());
        }
        if self.verdict["source_result_sha256"] != self.review["source_result_sha256"] {
            return Err(mismatch());
        }
        Ok(())
    }

    pub fn attestation(&self) -> Value {
        json!({
            "workflow_id": text(&self.workflow, "workflow_id"),
            "workflow_review_id": text(&self.review, "workflow_review_id"),
            "reviewer_task_id": text(&self.review, "reviewer_task_id"),
            "reviewer_attempt_id": text(&self.review, "reviewer_attempt_id"),
            "reviewer_result_sha256": text(&self.review, "reviewer_result_sha256"),
            "policy_digest": text(&self.workflow, "policy_digest"),
        })
    }
}

/// WorkflowStore: the coordinator service.
pub struct WorkflowStore {
    config: CoordinatorConfig,
    catalog: Box<dyn WorkflowCatalog>,
    tx_factory: Box<dyn WorkflowTxFactory>,
    _legacy_decisions: Box<dyn WorkflowDecisionPort>,
    native_policy_matches: crate::workflow_policy::SharedNativePolicyMatcher,
    /// Mirrors Python's `self.retry_events is not None`: the
    /// transaction itself implements RetryEvents; this flag says
    /// the durable retry-event accounting is engaged (vs. the
    /// legacy budget path).
    retry_events_enabled: bool,
    execution_policy: RefCell<Option<Box<dyn ExecutionPolicyHook>>>,
    feedback_recovery: RefCell<Option<Box<dyn RunOnceHook>>>,
    peer_feedback_recovery: RefCell<Option<Box<dyn RunOnceHook>>>,
    superseding_review: RefCell<Option<Box<dyn SupersedingHook>>>,
    reviewer_correction: RefCell<Option<Box<dyn ReviewerCorrectionHook>>>,
    retry_allowance_position: RefCell<Option<(String, Uuid)>>,
    manual_allowance_position: RefCell<Option<(String, Uuid)>>,
}

mod coordinator;
mod store_core;
mod store_process;
mod store_recovery;
mod store_revival;
mod store_verdict;

pub use coordinator::WorkflowCoordinator;

#[cfg(test)]
mod tests;
