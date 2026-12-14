//! In-memory `IoClient` double (`MemoryWorkQueueStore`) faithful to migrations `0090` & `0091`.
//!
//! Enforces:
//! - Per-`(owner_id, project_alias)` monotonic `claim_seq` counter (`project_claim_sequences`)
//! - Pure virtual-round aging (`compute_dynamic_rank`)
//! - `FOR UPDATE SKIP LOCKED` contention skipping (via per-item row locks)
//! - Principal enrollment + capability grant coverage + boundary isolation
//! - `touched_files` overlap auto-dependency insertion (`required_stage_fact = 'merged'`)
//! - DAG acyclicity + stage-fact-keyed satisfaction (never `work_state = 'done'`)
//! - Append-only `stage_facts`
//! - Stage-fact-gated forward advancement + atomic 0090 terminal closure biconditional
//! - `transition_block_decisions` (`authorization_gate`, `resolved_at = None`) without state change

use super::port::{WorkQueueRequest, WorkQueueResponse};
use super::telemetry::{compute_dora_metrics, compute_toc_telemetry, TelemetryDefectRcaRecord};
use super::types::{
    compute_dynamic_rank, required_stage_facts_for_advance, touched_files_intersect,
    validate_owner_id, validate_project_alias, validate_terminal_closure, AdvanceStageInput,
    BacklogEnqueueInput, ClaimWorkInput, ClaimedWorkItem, EnqueuedWorkItem, ExplicitDependencySpec,
    IntakeKind, OpenBlockDecisionInput, PacketSettleIntakeInput, RecordStageFactInput,
    ResolveBlockDecisionInput, StageFact, StageFactRecord, TerminalOutcome, TerminalSettleInput,
    TransitionBlockDecision, WorkClaimWorkspaceBinding, WorkDependencyEdge, WorkItemKind,
    WorkItemRecord, WorkQueueError, WorkState,
};
use crate::kernel::VisibilityBoundary;
use forge_core::io_client::IoClient;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Clone, Debug)]
struct PrincipalEntry {
    owner_id: String,
    visibility_boundary: VisibilityBoundary,
    active: bool,
}

#[derive(Clone, Debug)]
struct CapabilityGrantEntry {
    owner_id: String,
    project_alias: String,
    capability: String,
    visibility_boundary: VisibilityBoundary,
    expires_at_ms: Option<i64>,
    revoked: bool,
}

#[derive(Default)]
struct State {
    principals: HashMap<String, PrincipalEntry>,
    grants: HashMap<(String, String, String, String), CapabilityGrantEntry>,
    claim_sequences: HashMap<(String, String), i64>,
    work_items: HashMap<Uuid, WorkItemRecord>,
    dependencies: Vec<WorkDependencyEdge>,
    stage_facts: Vec<StageFactRecord>,
    block_decisions: HashMap<Uuid, TransitionBlockDecision>,
    claim_workspace_bindings: HashMap<Uuid, WorkClaimWorkspaceBinding>,
    defect_rcas: Vec<TelemetryDefectRcaRecord>,
    superseded_workspace_claims: BTreeSet<Uuid>,
    locked_work_items: HashSet<Uuid>,
}

/// Thread-safe in-memory `IoClient` double for the mechanical `WorkState` queue.
#[derive(Clone)]
pub struct MemoryWorkQueueStore {
    owner_id: String,
    visibility_boundary: VisibilityBoundary,
    state: Arc<Mutex<State>>,
}

impl MemoryWorkQueueStore {
    pub fn new(owner_id: impl Into<String>, visibility_boundary: VisibilityBoundary) -> Self {
        Self {
            owner_id: owner_id.into(),
            visibility_boundary,
            state: Arc::new(Mutex::new(State::default())),
        }
    }

    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }

    pub const fn visibility_boundary(&self) -> VisibilityBoundary {
        self.visibility_boundary
    }

    /// Share the same backing store under a different `(owner_id, visibility_boundary)` lens
    /// to test fail-closed RLS isolation.
    pub fn scoped_view(
        &self,
        owner_id: impl Into<String>,
        visibility_boundary: VisibilityBoundary,
    ) -> Self {
        Self {
            owner_id: owner_id.into(),
            visibility_boundary,
            state: Arc::clone(&self.state),
        }
    }

    /// Seed a `DefectRca` projection for in-memory DORA-5 / defect-escape telemetry tests.
    pub fn seed_defect_rca(&self, record: TelemetryDefectRcaRecord) {
        let mut st = self.state.lock().expect("memory work queue mutex");
        st.defect_rcas.push(record);
    }

    /// Enroll or update a principal (`forge_kernel.principals`).
    pub fn enroll_principal(
        &self,
        principal_id: impl Into<String>,
        owner_id: impl Into<String>,
        visibility_boundary: VisibilityBoundary,
        active: bool,
    ) {
        let mut st = self.state.lock().expect("memory work queue mutex");
        st.principals.insert(
            principal_id.into(),
            PrincipalEntry {
                owner_id: owner_id.into(),
                visibility_boundary,
                active,
            },
        );
    }

    /// Grant a capability to a principal (`forge_kernel.capability_grants`).
    pub fn grant_capability(
        &self,
        principal_id: impl Into<String>,
        owner_id: impl Into<String>,
        project_alias: impl Into<String>,
        capability: impl Into<String>,
        visibility_boundary: VisibilityBoundary,
        expires_at_ms: Option<i64>,
    ) {
        let principal_id = principal_id.into();
        let owner_id = owner_id.into();
        let project_alias = project_alias.into();
        let capability = capability.into();
        let mut st = self.state.lock().expect("memory work queue mutex");
        st.grants.insert(
            (
                principal_id,
                owner_id.clone(),
                project_alias.clone(),
                capability.clone(),
            ),
            CapabilityGrantEntry {
                owner_id,
                project_alias,
                capability,
                visibility_boundary,
                expires_at_ms,
                revoked: false,
            },
        );
    }

    /// Revoke an existing capability grant.
    pub fn revoke_capability(
        &self,
        principal_id: &str,
        owner_id: &str,
        project_alias: &str,
        capability: &str,
    ) {
        let mut st = self.state.lock().expect("memory work queue mutex");
        if let Some(grant) = st.grants.get_mut(&(
            principal_id.to_string(),
            owner_id.to_string(),
            project_alias.to_string(),
            capability.to_string(),
        )) {
            grant.revoked = true;
        }
    }

    /// Seed or advance `project_claim_sequences.claim_seq` directly (useful for boundary tests).
    pub fn set_claim_seq(&self, owner_id: &str, project_alias: &str, claim_seq: i64) {
        let mut st = self.state.lock().expect("memory work queue mutex");
        st.claim_sequences
            .insert((owner_id.to_string(), project_alias.to_string()), claim_seq);
    }

    /// Simulate an in-flight peer transaction holding a row lock on `work_item_id`
    /// so `ClaimNext` exercises `FOR UPDATE SKIP LOCKED` skipping.
    pub fn hold_row_lock(&self, work_item_id: Uuid) {
        let mut st = self.state.lock().expect("memory work queue mutex");
        st.locked_work_items.insert(work_item_id);
    }

    /// Release a simulated row lock on `work_item_id`.
    pub fn release_row_lock(&self, work_item_id: Uuid) {
        let mut st = self.state.lock().expect("memory work queue mutex");
        st.locked_work_items.remove(&work_item_id);
    }

    fn visible_item(&self, item: &WorkItemRecord) -> bool {
        item.owner_id == self.owner_id
            && self
                .visibility_boundary
                .can_observe(item.visibility_boundary)
    }

    fn visible_block(&self, block: &TransitionBlockDecision) -> bool {
        block.owner_id == self.owner_id
            && self
                .visibility_boundary
                .can_observe(block.visibility_boundary)
    }

    fn visible_binding(&self, binding: &WorkClaimWorkspaceBinding) -> bool {
        binding.owner_id == self.owner_id
            && self
                .visibility_boundary
                .can_observe(binding.visibility_boundary)
    }

    fn has_stage_fact(
        st: &State,
        owner_id: &str,
        project_alias: &str,
        candidate_tree_sha: &str,
        fact: StageFact,
    ) -> bool {
        st.stage_facts.iter().any(|sf| {
            sf.owner_id == owner_id
                && sf.project_alias == project_alias
                && sf.candidate_tree_sha == candidate_tree_sha
                && sf.stage_fact == fact
        })
    }

    fn principal_covers_capability(
        &self,
        st: &State,
        project_alias: &str,
        principal_id: &str,
        required_capability: &str,
        now_unix_ms: i64,
    ) -> bool {
        let Some(p) = st.principals.get(principal_id) else {
            return false;
        };
        if !p.active || p.owner_id != self.owner_id {
            return false;
        }
        if !self.visibility_boundary.can_observe(p.visibility_boundary) {
            return false;
        }
        let Some(g) = st.grants.get(&(
            principal_id.to_string(),
            self.owner_id.clone(),
            project_alias.to_string(),
            required_capability.to_string(),
        )) else {
            return false;
        };
        if g.revoked
            || g.owner_id != self.owner_id
            || g.project_alias != project_alias
            || g.capability != required_capability
            || !self.visibility_boundary.can_observe(g.visibility_boundary)
        {
            return false;
        }
        g.expires_at_ms.is_none_or(|exp| exp > now_unix_ms)
    }

    fn has_unsatisfied_dependency(st: &State, item: &WorkItemRecord) -> bool {
        st.dependencies
            .iter()
            .filter(|d| {
                d.owner_id == item.owner_id
                    && d.project_alias == item.project_alias
                    && d.work_item_id == item.work_item_id
            })
            .any(|d| {
                let Some(upstream) = st.work_items.get(&d.depends_on_work_item_id) else {
                    return true;
                };
                let Some(tree) = upstream.candidate_tree_sha.as_deref() else {
                    return true;
                };
                !Self::has_stage_fact(
                    st,
                    &d.owner_id,
                    &d.project_alias,
                    tree,
                    d.required_stage_fact,
                )
            })
    }

    fn first_open_block<'a>(
        st: &'a State,
        owner_id: &str,
        project_alias: &str,
        work_item_id: Uuid,
    ) -> Option<&'a TransitionBlockDecision> {
        st.block_decisions
            .values()
            .filter(|b| {
                b.owner_id == owner_id
                    && b.project_alias == project_alias
                    && b.work_item_id == work_item_id
                    && b.resolved_at_ms.is_none()
            })
            .min_by_key(|b| (b.blocked_at_ms, b.decision_id))
    }

    fn would_create_cycle(
        st: &State,
        owner_id: &str,
        project_alias: &str,
        work_item_id: Uuid,
        depends_on_work_item_id: Uuid,
    ) -> bool {
        if work_item_id == depends_on_work_item_id {
            return true;
        }
        let mut stack = vec![depends_on_work_item_id];
        let mut visited = HashSet::new();
        while let Some(node) = stack.pop() {
            if !visited.insert(node) {
                continue;
            }
            for edge in &st.dependencies {
                if edge.owner_id == owner_id
                    && edge.project_alias == project_alias
                    && edge.work_item_id == node
                {
                    if edge.depends_on_work_item_id == work_item_id {
                        return true;
                    }
                    stack.push(edge.depends_on_work_item_id);
                }
            }
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_work_item_in_state(
        &self,
        st: &mut State,
        work_item_id: Option<Uuid>,
        project_alias: &str,
        visibility_boundary: VisibilityBoundary,
        correlation_id: Option<Uuid>,
        parent_work_item_id: Option<Uuid>,
        work_key: Option<String>,
        work_kind: WorkItemKind,
        title: String,
        base_rank: i32,
        required_capability: String,
        touched_files: Vec<String>,
        explicit_dependencies: Vec<ExplicitDependencySpec>,
        policy_digest: Option<String>,
        intake_kind: IntakeKind,
        idempotency_key: Option<String>,
        metadata: Value,
        now_unix_ms: i64,
    ) -> Result<EnqueuedWorkItem, WorkQueueError> {
        if !self.visibility_boundary.can_observe(visibility_boundary) {
            return Err(WorkQueueError::Unauthorized(format!(
                "store boundary `{}` cannot write `{}` item",
                self.visibility_boundary.as_str(),
                visibility_boundary.as_str()
            )));
        }

        // Idempotent replay check on (owner_id, project_alias, idempotency_key).
        if let Some(idem) = idempotency_key.as_deref() {
            if let Some(existing) = st.work_items.values().find(|item| {
                item.owner_id == self.owner_id
                    && item.project_alias == project_alias
                    && item.idempotency_key.as_deref() == Some(idem)
            }) {
                let existing = existing.clone();
                let deps = st
                    .dependencies
                    .iter()
                    .filter(|e| e.work_item_id == existing.work_item_id)
                    .map(|e| e.depends_on_work_item_id)
                    .collect();
                return Ok(EnqueuedWorkItem {
                    item: existing,
                    auto_dependency_ids: deps,
                    replayed: true,
                });
            }
        }

        if let Some(wk) = work_key.as_deref() {
            if st.work_items.values().any(|item| {
                item.owner_id == self.owner_id
                    && item.project_alias == project_alias
                    && item.work_key.as_deref() == Some(wk)
            }) {
                return Err(WorkQueueError::Conflict(format!(
                    "work_key `{wk}` already exists in project `{project_alias}`"
                )));
            }
        }

        let id = work_item_id.unwrap_or_else(Uuid::new_v4);
        if st.work_items.contains_key(&id) {
            return Err(WorkQueueError::Conflict(format!(
                "work_item_id `{id}` already exists"
            )));
        }

        if let Some(parent_id) = parent_work_item_id {
            if parent_id == id || !st.work_items.contains_key(&parent_id) {
                return Err(WorkQueueError::Validation(format!(
                    "invalid parent_work_item_id `{parent_id}`"
                )));
            }
        }

        let current_claim_seq = *st
            .claim_sequences
            .entry((self.owner_id.clone(), project_alias.to_string()))
            .or_insert(0);

        let record = WorkItemRecord {
            work_item_id: id,
            owner_id: self.owner_id.clone(),
            project_alias: project_alias.to_string(),
            visibility_boundary,
            correlation_id,
            parent_work_item_id,
            work_key,
            work_kind,
            title,
            work_state: WorkState::Queued,
            terminal_outcome: None,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            owner_agent: None,
            policy_digest,
            base_rank,
            enqueued_at_claim_seq: current_claim_seq,
            required_capability,
            claimed_by: None,
            claimed_at_ms: None,
            lease_token: None,
            lease_expires_at_ms: None,
            touched_files: touched_files.clone(),
            intake_kind: Some(intake_kind),
            idempotency_key,
            version: 1,
            state_entered_at_ms: now_unix_ms,
            created_at_ms: now_unix_ms,
            updated_at_ms: now_unix_ms,
            settled_at_ms: None,
            metadata,
        };

        // Determine overlapping existing active, unmerged items in the same project.
        let mut auto_dep_ids: Vec<Uuid> = Vec::new();
        if !touched_files.is_empty() {
            let mut overlapping: Vec<(i64, Uuid)> = st
                .work_items
                .values()
                .filter(|existing| {
                    existing.owner_id == self.owner_id
                        && existing.project_alias == project_alias
                        && existing.work_item_id != id
                        && existing.work_state != WorkState::Done
                        && !existing.candidate_tree_sha.as_deref().is_some_and(|tree| {
                            Self::has_stage_fact(
                                st,
                                &existing.owner_id,
                                &existing.project_alias,
                                tree,
                                StageFact::Merged,
                            )
                        })
                        && touched_files_intersect(&existing.touched_files, &touched_files)
                })
                .map(|existing| (existing.created_at_ms, existing.work_item_id))
                .collect();
            overlapping.sort();
            auto_dep_ids = overlapping.into_iter().map(|(_, dep_id)| dep_id).collect();
        }

        // Collect all edges (explicit + auto-derived 'merged' edges, deduplicated).
        let mut edges_to_insert: BTreeMap<Uuid, StageFact> = BTreeMap::new();
        for dep_id in &auto_dep_ids {
            edges_to_insert.insert(*dep_id, StageFact::Merged);
        }
        for explicit in explicit_dependencies {
            let Some(upstream) = st.work_items.get(&explicit.depends_on_work_item_id) else {
                return Err(WorkQueueError::NotFound(format!(
                    "explicit dependency `{}` not found",
                    explicit.depends_on_work_item_id
                )));
            };
            if upstream.owner_id != self.owner_id || upstream.project_alias != project_alias {
                return Err(WorkQueueError::Validation(
                    "dependency must belong to the same (owner_id, project_alias)".into(),
                ));
            }
            edges_to_insert.insert(
                explicit.depends_on_work_item_id,
                explicit.required_stage_fact,
            );
        }

        for &dep_id in edges_to_insert.keys() {
            if Self::would_create_cycle(st, &self.owner_id, project_alias, id, dep_id) {
                return Err(WorkQueueError::Validation(format!(
                    "work_dependencies cycle detected for `{id}` -> `{dep_id}`"
                )));
            }
        }

        st.work_items.insert(id, record.clone());
        for (dep_id, required_fact) in edges_to_insert {
            st.dependencies.push(WorkDependencyEdge {
                owner_id: self.owner_id.clone(),
                project_alias: project_alias.to_string(),
                work_item_id: id,
                depends_on_work_item_id: dep_id,
                required_stage_fact: required_fact,
                created_at_ms: now_unix_ms,
            });
        }

        Ok(EnqueuedWorkItem {
            item: record,
            auto_dependency_ids: auto_dep_ids,
            replayed: false,
        })
    }

    fn handle_enqueue(
        &self,
        input: BacklogEnqueueInput,
    ) -> Result<EnqueuedWorkItem, WorkQueueError> {
        let input = input.normalize_and_validate()?;
        let mut st = self.state.lock().expect("memory work queue mutex");
        self.insert_work_item_in_state(
            &mut st,
            input.work_item_id,
            &input.project_alias,
            input.visibility_boundary,
            input.correlation_id,
            input.parent_work_item_id,
            input.work_key,
            input.work_kind,
            input.title,
            input.base_rank,
            input.required_capability,
            input.touched_files,
            input.explicit_dependencies,
            input.policy_digest,
            IntakeKind::WorkBacklogEnqueue,
            input.idempotency_key,
            input.metadata,
            input.now_unix_ms,
        )
    }

    fn handle_packet_intake(
        &self,
        input: PacketSettleIntakeInput,
    ) -> Result<Vec<EnqueuedWorkItem>, WorkQueueError> {
        let input = input.normalize_and_validate()?;
        let mut st = self.state.lock().expect("memory work queue mutex");
        // Snapshot for atomic rollback if any slice fails validation/uniqueness.
        let backup_items = st.work_items.clone();
        let backup_deps = st.dependencies.clone();
        let backup_seqs = st.claim_sequences.clone();

        let mut results = Vec::with_capacity(input.slices.len());
        for slice in input.slices {
            match self.insert_work_item_in_state(
                &mut st,
                slice.work_item_id,
                &input.project_alias,
                input.visibility_boundary,
                input.correlation_id,
                None,
                slice.work_key,
                slice.work_kind,
                slice.title,
                slice.base_rank,
                slice.required_capability,
                slice.touched_files,
                slice.explicit_dependencies,
                input.policy_digest.clone(),
                IntakeKind::DrivePacketSettle,
                slice.idempotency_key,
                slice.metadata,
                input.now_unix_ms,
            ) {
                Ok(enqueued) => results.push(enqueued),
                Err(err) => {
                    st.work_items = backup_items;
                    st.dependencies = backup_deps;
                    st.claim_sequences = backup_seqs;
                    return Err(err);
                }
            }
        }
        Ok(results)
    }

    fn handle_claim(
        &self,
        input: ClaimWorkInput,
    ) -> Result<Option<ClaimedWorkItem>, WorkQueueError> {
        input.validate()?;
        let mut st = self.state.lock().expect("memory work queue mutex");
        let current_claim_seq = *st
            .claim_sequences
            .entry((self.owner_id.clone(), input.project_alias.clone()))
            .or_insert(0);

        let correlation_id = input
            .workspace_binding
            .as_ref()
            .and_then(|b| b.correlation_id);
        let selected = if let Some(correlation_id) = correlation_id {
            let matches: Vec<_> = st
                .work_items
                .values()
                .filter(|item| {
                    self.visible_item(item)
                        && item.project_alias == input.project_alias
                        && item.correlation_id == Some(correlation_id)
                        && matches!(item.work_state, WorkState::Queued | WorkState::InProgress)
                })
                .take(2)
                .collect();
            let [matched] = matches.as_slice() else {
                return Err(WorkQueueError::ClaimSelection {
                    correlation_id,
                    matches: matches.len(),
                });
            };
            Some(matched.work_item_id)
        } else {
            None
        };

        let mut best: Option<(i64, i64, i64, Uuid)> = None;
        for item in st.work_items.values() {
            if !self.visible_item(item)
                || item.project_alias != input.project_alias
                || selected.is_some_and(|id| id != item.work_item_id)
                || !(item.work_state == WorkState::Queued
                    || (selected.is_some()
                        && item.work_state == WorkState::InProgress
                        && item
                            .lease_expires_at_ms
                            .is_some_and(|expires| expires <= input.now_unix_ms)))
                || st.locked_work_items.contains(&item.work_item_id)
            {
                continue;
            }
            if !self.principal_covers_capability(
                &st,
                &input.project_alias,
                &input.principal_id,
                &item.required_capability,
                input.now_unix_ms,
            ) {
                continue;
            }
            if Self::has_unsatisfied_dependency(&st, item) {
                continue;
            }
            if Self::first_open_block(&st, &self.owner_id, &input.project_alias, item.work_item_id)
                .is_some()
            {
                continue;
            }
            let dyn_rank = compute_dynamic_rank(
                item.base_rank,
                item.enqueued_at_claim_seq,
                current_claim_seq,
            );
            let key = (
                dyn_rank,
                item.enqueued_at_claim_seq,
                item.created_at_ms,
                item.work_item_id,
            );
            if best.is_none_or(|cur| key < cur) {
                best = Some(key);
            }
        }

        let Some((dynamic_rank, _, _, selected_id)) = best else {
            return Ok(None);
        };

        let lease_ttl_ms = i64::try_from(input.lease_ttl_secs)
            .map_err(|_| WorkQueueError::Validation("lease_ttl_secs overflow".into()))?
            .saturating_mul(1000);
        let lease_expires_at_ms = input.now_unix_ms.saturating_add(lease_ttl_ms);

        // Enforce immutable binding uniqueness BEFORE mutating work_items or claim_sequences
        // so conflicts roll back atomically like the PostgreSQL transaction.
        let mut superseded_claim = None;
        let pending_binding = if let Some(binding_input) = input.workspace_binding {
            let claim_id = binding_input.resolved_claim_id(input.lease_token);
            if st.claim_workspace_bindings.contains_key(&claim_id) {
                return Err(WorkQueueError::Conflict(format!(
                    "claim workspace binding already exists for claim_id `{claim_id}`"
                )));
            }
            if let Some(prior) = st.claim_workspace_bindings.values().find(|b| {
                b.workspace_order_lease == binding_input.workspace_order_lease
                    && !st.superseded_workspace_claims.contains(&b.claim_id)
            }) {
                let live = st.work_items.get(&prior.work_item_id).is_some_and(|item| {
                    item.work_state == WorkState::InProgress
                        && item.lease_token == Some(prior.claim_id)
                        && item
                            .lease_expires_at_ms
                            .is_some_and(|expires| expires > input.now_unix_ms)
                });
                if correlation_id.is_none() || prior.writer_job_uid.is_some() || live {
                    return Err(WorkQueueError::Conflict(format!(
                        "claim workspace binding already exists for workspace_order_lease `{}`",
                        binding_input.workspace_order_lease
                    )));
                }
                superseded_claim = Some(prior.claim_id);
            }
            if st.claim_workspace_bindings.values().any(|b| {
                b.writer_job_uid.is_some() && b.writer_job_uid == binding_input.writer_job_uid
            }) {
                return Err(WorkQueueError::Conflict(format!(
                    "claim workspace binding already exists for writer_job_uid `{:?}`",
                    binding_input.writer_job_uid
                )));
            }
            let item_boundary = st
                .work_items
                .get(&selected_id)
                .expect("selected item exists")
                .visibility_boundary;
            Some(WorkClaimWorkspaceBinding {
                claim_id,
                owner_id: self.owner_id.clone(),
                project_alias: input.project_alias.clone(),
                visibility_boundary: item_boundary,
                work_item_id: selected_id,
                claimed_by: input.principal_id.clone(),
                workspace_order_lease: binding_input.workspace_order_lease,
                writer_job_uid: binding_input.writer_job_uid,
                claimed_at_ms: input.now_unix_ms,
            })
        } else {
            None
        };

        let item = st
            .work_items
            .get_mut(&selected_id)
            .expect("selected item exists");
        item.work_state = WorkState::InProgress;
        item.claimed_by = Some(input.principal_id);
        item.claimed_at_ms = Some(input.now_unix_ms);
        item.lease_token = Some(input.lease_token);
        item.lease_expires_at_ms = Some(lease_expires_at_ms);
        item.state_entered_at_ms = input.now_unix_ms;
        item.updated_at_ms = input.now_unix_ms;
        item.version += 1;
        let updated = item.clone();

        let claim_seq_after = current_claim_seq + 1;
        st.claim_sequences.insert(
            (self.owner_id.clone(), input.project_alias),
            claim_seq_after,
        );

        if let Some(claim_id) = superseded_claim {
            st.superseded_workspace_claims.insert(claim_id);
        }
        if let Some(binding) = &pending_binding {
            st.claim_workspace_bindings
                .insert(binding.claim_id, binding.clone());
        }

        Ok(Some(ClaimedWorkItem {
            item: updated,
            dynamic_rank,
            claim_seq_before: current_claim_seq,
            claim_seq_after,
            workspace_binding: pending_binding,
        }))
    }

    fn handle_record_stage_fact(
        &self,
        input: RecordStageFactInput,
    ) -> Result<(StageFactRecord, bool), WorkQueueError> {
        input.validate()?;
        if !self
            .visibility_boundary
            .can_observe(input.visibility_boundary)
        {
            return Err(WorkQueueError::Unauthorized(
                "store boundary cannot write stage_fact".into(),
            ));
        }
        let mut st = self.state.lock().expect("memory work queue mutex");
        if let Some(work_item_id) = input.work_item_id {
            let Some(item) = st.work_items.get(&work_item_id) else {
                return Err(WorkQueueError::NotFound(format!(
                    "work_item `{work_item_id}` not found"
                )));
            };
            if item.owner_id != self.owner_id || item.project_alias != input.project_alias {
                return Err(WorkQueueError::Validation(
                    "stage_fact work_item_id scope mismatch".into(),
                ));
            }
        }
        if let Some(existing) = st.stage_facts.iter().find(|sf| {
            sf.owner_id == self.owner_id
                && sf.project_alias == input.project_alias
                && sf.candidate_tree_sha == input.candidate_tree_sha
                && sf.stage_fact == input.stage_fact
        }) {
            return Ok((existing.clone(), true));
        }
        let rec = StageFactRecord {
            fact_id: Uuid::new_v4(),
            owner_id: self.owner_id.clone(),
            project_alias: input.project_alias,
            visibility_boundary: input.visibility_boundary,
            candidate_tree_sha: input.candidate_tree_sha,
            candidate_commit_oid: input.candidate_commit_oid,
            work_item_id: input.work_item_id,
            stage_fact: input.stage_fact,
            actor_id: input.actor_id,
            evidence_ref: input.evidence_ref,
            artifact_sha256: input.artifact_sha256,
            correlation_id: input.correlation_id,
            metadata: input.metadata,
            recorded_at_ms: input.now_unix_ms,
        };
        st.stage_facts.push(rec.clone());
        Ok((rec, false))
    }

    fn handle_advance_stage(
        &self,
        input: AdvanceStageInput,
    ) -> Result<WorkItemRecord, WorkQueueError> {
        input.validate()?;
        let mut st = self.state.lock().expect("memory work queue mutex");
        let current = st
            .work_items
            .get(&input.work_item_id)
            .filter(|item| self.visible_item(item))
            .cloned()
            .ok_or_else(|| {
                WorkQueueError::NotFound(format!("work_item `{}` not found", input.work_item_id))
            })?;

        if current.version != input.expected_version {
            return Err(WorkQueueError::Conflict(format!(
                "stale version on `{}`: expected {}, actual {}",
                current.work_item_id, input.expected_version, current.version
            )));
        }

        let required_facts = required_stage_facts_for_advance(
            current.work_item_id,
            current.work_state,
            input.target_state,
        )?;

        if let Some(open_block) = Self::first_open_block(
            &st,
            &current.owner_id,
            &current.project_alias,
            current.work_item_id,
        ) {
            return Err(WorkQueueError::Blocked {
                work_item_id: current.work_item_id,
                decision_id: open_block.decision_id,
                block_kind: open_block.block_kind,
                rule_id: open_block.rule_id.clone(),
            });
        }

        let next_tree = input
            .candidate_tree_sha
            .clone()
            .or_else(|| current.candidate_tree_sha.clone());
        let next_oid = input
            .candidate_commit_oid
            .clone()
            .or_else(|| current.candidate_commit_oid.clone());

        if input.target_state == WorkState::Stage1Verify && next_tree.is_none() {
            return Err(WorkQueueError::Validation(
                "candidate_tree_sha is required when advancing to stage1_verify".into(),
            ));
        }

        if !required_facts.is_empty() {
            let tree = next_tree
                .as_deref()
                .ok_or_else(|| WorkQueueError::MissingStageFact {
                    work_item_id: current.work_item_id,
                    target_state: input.target_state,
                    missing_fact: required_facts[0],
                })?;
            for &fact in required_facts {
                if !Self::has_stage_fact(&st, &current.owner_id, &current.project_alias, tree, fact)
                {
                    return Err(WorkQueueError::MissingStageFact {
                        work_item_id: current.work_item_id,
                        target_state: input.target_state,
                        missing_fact: fact,
                    });
                }
            }
        }

        let (outcome, settled_at_ms) = if input.target_state == WorkState::Done {
            (Some(TerminalOutcome::Completed), Some(input.now_unix_ms))
        } else {
            (None, None)
        };
        validate_terminal_closure(input.target_state, outcome, settled_at_ms)?;

        let item = st
            .work_items
            .get_mut(&input.work_item_id)
            .expect("item exists");
        item.work_state = input.target_state;
        item.candidate_tree_sha = next_tree;
        item.candidate_commit_oid = next_oid;
        item.terminal_outcome = outcome;
        item.settled_at_ms = settled_at_ms;
        // Release active execution lease when leaving in_progress (keep claimed_by/claimed_at).
        item.lease_token = None;
        item.lease_expires_at_ms = None;
        item.state_entered_at_ms = input.now_unix_ms;
        item.updated_at_ms = input.now_unix_ms;
        item.version += 1;
        Ok(item.clone())
    }

    fn handle_settle_terminal(
        &self,
        input: TerminalSettleInput,
    ) -> Result<WorkItemRecord, WorkQueueError> {
        input.validate()?;
        let mut st = self.state.lock().expect("memory work queue mutex");
        let current = st
            .work_items
            .get(&input.work_item_id)
            .filter(|item| self.visible_item(item))
            .cloned()
            .ok_or_else(|| {
                WorkQueueError::NotFound(format!("work_item `{}` not found", input.work_item_id))
            })?;

        if current.version != input.expected_version {
            return Err(WorkQueueError::Conflict(format!(
                "stale version on `{}`: expected {}, actual {}",
                current.work_item_id, input.expected_version, current.version
            )));
        }
        if current.work_state.is_terminal() {
            return Err(WorkQueueError::InvalidTransition {
                work_item_id: current.work_item_id,
                from: current.work_state,
                to: WorkState::Done,
                reason: "work_item is already in terminal state `done`".into(),
            });
        }
        if input.outcome == TerminalOutcome::Completed {
            if current.work_state != WorkState::Stage4Qa {
                return Err(WorkQueueError::InvalidTransition {
                    work_item_id: current.work_item_id,
                    from: current.work_state,
                    to: WorkState::Done,
                    reason: "terminal `completed` requires work_state='stage4_qa' with deployed + qa_passed stage facts".into(),
                });
            }
            if let Some(open_block) = Self::first_open_block(
                &st,
                &current.owner_id,
                &current.project_alias,
                current.work_item_id,
            ) {
                return Err(WorkQueueError::Blocked {
                    work_item_id: current.work_item_id,
                    decision_id: open_block.decision_id,
                    block_kind: open_block.block_kind,
                    rule_id: open_block.rule_id.clone(),
                });
            }
            let tree =
                current
                    .candidate_tree_sha
                    .as_deref()
                    .ok_or(WorkQueueError::MissingStageFact {
                        work_item_id: current.work_item_id,
                        target_state: WorkState::Done,
                        missing_fact: StageFact::Deployed,
                    })?;
            for fact in [StageFact::Deployed, StageFact::QaPassed] {
                if !Self::has_stage_fact(&st, &current.owner_id, &current.project_alias, tree, fact)
                {
                    return Err(WorkQueueError::MissingStageFact {
                        work_item_id: current.work_item_id,
                        target_state: WorkState::Done,
                        missing_fact: fact,
                    });
                }
            }
        }

        validate_terminal_closure(
            WorkState::Done,
            Some(input.outcome),
            Some(input.now_unix_ms),
        )?;

        let item = st
            .work_items
            .get_mut(&input.work_item_id)
            .expect("item exists");
        item.work_state = WorkState::Done;
        item.terminal_outcome = Some(input.outcome);
        item.settled_at_ms = Some(input.now_unix_ms);
        item.lease_token = None;
        item.lease_expires_at_ms = None;
        item.state_entered_at_ms = input.now_unix_ms;
        item.updated_at_ms = input.now_unix_ms;
        item.version += 1;
        Ok(item.clone())
    }

    fn handle_open_block(
        &self,
        input: OpenBlockDecisionInput,
    ) -> Result<TransitionBlockDecision, WorkQueueError> {
        input.validate()?;
        let mut st = self.state.lock().expect("memory work queue mutex");
        let item = st
            .work_items
            .get(&input.work_item_id)
            .filter(|item| self.visible_item(item))
            .cloned()
            .ok_or_else(|| {
                WorkQueueError::NotFound(format!("work_item `{}` not found", input.work_item_id))
            })?;
        if item.work_state.is_terminal() {
            return Err(WorkQueueError::InvalidTransition {
                work_item_id: item.work_item_id,
                from: item.work_state,
                to: item.work_state,
                reason: "cannot open block decision on terminal work_item".into(),
            });
        }
        let decision_id = input.decision_id.unwrap_or_else(Uuid::new_v4);
        if st.block_decisions.contains_key(&decision_id) {
            return Err(WorkQueueError::Conflict(format!(
                "decision_id `{decision_id}` already exists"
            )));
        }
        // Notice: work_items.work_state is NEVER mutated when opening a block decision.
        let decision = TransitionBlockDecision {
            decision_id,
            owner_id: item.owner_id,
            project_alias: item.project_alias,
            visibility_boundary: item.visibility_boundary,
            work_item_id: item.work_item_id,
            correlation_id: input.correlation_id.or(item.correlation_id),
            transition: input.transition,
            from_state: Some(item.work_state),
            to_state: input.to_state,
            block_kind: input.block_kind,
            rule_id: input.rule_id,
            policy_version: input.policy_version,
            evidence_ref: input.evidence_ref,
            resolution: input.resolution,
            blocked_at_ms: input.now_unix_ms,
            resolved_at_ms: None,
            resolved_by: None,
            metadata: input.metadata,
        };
        st.block_decisions.insert(decision_id, decision.clone());
        Ok(decision)
    }

    fn handle_resolve_block(
        &self,
        input: ResolveBlockDecisionInput,
    ) -> Result<TransitionBlockDecision, WorkQueueError> {
        input.validate()?;
        let mut st = self.state.lock().expect("memory work queue mutex");
        let existing = st
            .block_decisions
            .get(&input.decision_id)
            .filter(|b| self.visible_block(b))
            .cloned()
            .ok_or_else(|| {
                WorkQueueError::NotFound(format!(
                    "block decision `{}` not found",
                    input.decision_id
                ))
            })?;
        if existing.resolved_at_ms.is_some() {
            return Err(WorkQueueError::Conflict(format!(
                "block decision `{}` is already resolved",
                input.decision_id
            )));
        }
        if input.now_unix_ms < existing.blocked_at_ms {
            return Err(WorkQueueError::Validation(
                "resolved_at cannot precede blocked_at".into(),
            ));
        }
        let block = st
            .block_decisions
            .get_mut(&input.decision_id)
            .expect("block exists");
        block.resolved_at_ms = Some(input.now_unix_ms);
        block.resolved_by = Some(input.resolved_by);
        if let Some(res) = input.resolution {
            block.resolution = Some(res);
        }
        Ok(block.clone())
    }
}

impl IoClient for MemoryWorkQueueStore {
    type Request = WorkQueueRequest;
    type Response = WorkQueueResponse;
    type Error = WorkQueueError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        validate_owner_id(&self.owner_id)?;
        match request {
            WorkQueueRequest::EnqueueBacklog(input) => {
                self.handle_enqueue(input).map(WorkQueueResponse::Enqueued)
            }
            WorkQueueRequest::IntakeSettledPacket(input) => self
                .handle_packet_intake(input)
                .map(WorkQueueResponse::PacketEnqueued),
            WorkQueueRequest::ClaimNext(input) => {
                self.handle_claim(input).map(WorkQueueResponse::Claimed)
            }
            WorkQueueRequest::RecordStageFact(input) => {
                let (fact, already_recorded) = self.handle_record_stage_fact(input)?;
                Ok(WorkQueueResponse::StageFactRecorded {
                    fact,
                    already_recorded,
                })
            }
            WorkQueueRequest::AdvanceStage(input) => self
                .handle_advance_stage(input)
                .map(WorkQueueResponse::Advanced),
            WorkQueueRequest::SettleTerminal(input) => self
                .handle_settle_terminal(input)
                .map(WorkQueueResponse::Settled),
            WorkQueueRequest::OpenBlockDecision(input) => self
                .handle_open_block(input)
                .map(WorkQueueResponse::BlockOpened),
            WorkQueueRequest::ResolveBlockDecision(input) => self
                .handle_resolve_block(input)
                .map(WorkQueueResponse::BlockResolved),
            WorkQueueRequest::GetWorkItem { work_item_id } => {
                let st = self.state.lock().expect("memory work queue mutex");
                let found = st
                    .work_items
                    .get(&work_item_id)
                    .filter(|item| self.visible_item(item))
                    .cloned();
                Ok(WorkQueueResponse::WorkItem(found))
            }
            WorkQueueRequest::ListDependencies { work_item_id } => {
                let st = self.state.lock().expect("memory work queue mutex");
                let mut deps: Vec<WorkDependencyEdge> = st
                    .dependencies
                    .iter()
                    .filter(|e| {
                        e.owner_id == self.owner_id
                            && e.work_item_id == work_item_id
                            && st
                                .work_items
                                .get(&e.work_item_id)
                                .is_some_and(|item| self.visible_item(item))
                    })
                    .cloned()
                    .collect();
                deps.sort_by_key(|e| (e.created_at_ms, e.depends_on_work_item_id));
                Ok(WorkQueueResponse::Dependencies(deps))
            }
            WorkQueueRequest::ListOpenBlocks { work_item_id } => {
                let st = self.state.lock().expect("memory work queue mutex");
                let mut blocks: Vec<TransitionBlockDecision> = st
                    .block_decisions
                    .values()
                    .filter(|b| {
                        self.visible_block(b)
                            && b.work_item_id == work_item_id
                            && b.resolved_at_ms.is_none()
                    })
                    .cloned()
                    .collect();
                blocks.sort_by_key(|b| (b.blocked_at_ms, b.decision_id));
                Ok(WorkQueueResponse::OpenBlocks(blocks))
            }
            WorkQueueRequest::CurrentClaimSeq { project_alias } => {
                validate_project_alias(&project_alias)?;
                let st = self.state.lock().expect("memory work queue mutex");
                let seq = st
                    .claim_sequences
                    .get(&(self.owner_id.clone(), project_alias))
                    .copied()
                    .unwrap_or(0);
                Ok(WorkQueueResponse::ClaimSeq(seq))
            }
            WorkQueueRequest::GetClaimWorkspaceBinding { claim_id } => {
                let st = self.state.lock().expect("memory work queue mutex");
                let found = st
                    .claim_workspace_bindings
                    .get(&claim_id)
                    .filter(|b| self.visible_binding(b))
                    .cloned();
                Ok(WorkQueueResponse::ClaimWorkspaceBinding(found))
            }
            WorkQueueRequest::FindClaimBindingByWorkspaceOrder {
                workspace_order_lease,
            } => {
                let st = self.state.lock().expect("memory work queue mutex");
                let found = st
                    .claim_workspace_bindings
                    .values()
                    .find(|b| {
                        self.visible_binding(b)
                            && b.workspace_order_lease == workspace_order_lease
                            && b.writer_job_uid.is_some()
                    })
                    .cloned();
                Ok(WorkQueueResponse::ClaimWorkspaceBinding(found))
            }
            WorkQueueRequest::FindClaimBindingByWriterJobUid { writer_job_uid } => {
                let st = self.state.lock().expect("memory work queue mutex");
                let found = st
                    .claim_workspace_bindings
                    .values()
                    .find(|b| self.visible_binding(b) && b.writer_job_uid == Some(writer_job_uid))
                    .cloned();
                Ok(WorkQueueResponse::ClaimWorkspaceBinding(found))
            }
            WorkQueueRequest::ListClaimWorkspaceBindings { work_item_id } => {
                let st = self.state.lock().expect("memory work queue mutex");
                let mut rows: Vec<WorkClaimWorkspaceBinding> = st
                    .claim_workspace_bindings
                    .values()
                    .filter(|b| self.visible_binding(b) && b.work_item_id == work_item_id)
                    .cloned()
                    .collect();
                rows.sort_by(|a, b| {
                    b.claimed_at_ms
                        .cmp(&a.claimed_at_ms)
                        .then_with(|| a.claim_id.cmp(&b.claim_id))
                });
                Ok(WorkQueueResponse::ClaimWorkspaceBindings(rows))
            }
            WorkQueueRequest::ReadDoraMetrics(query) => {
                query.validate()?;
                let st = self.state.lock().expect("memory work queue mutex");
                let items: Vec<&WorkItemRecord> = st
                    .work_items
                    .values()
                    .filter(|w| self.visible_item(w) && w.project_alias == query.project_alias)
                    .collect();
                let facts: Vec<&StageFactRecord> = st
                    .stage_facts
                    .iter()
                    .filter(|f| {
                        f.owner_id == self.owner_id
                            && self.visibility_boundary.can_observe(f.visibility_boundary)
                            && f.project_alias == query.project_alias
                    })
                    .collect();
                let blocks: Vec<&TransitionBlockDecision> = st
                    .block_decisions
                    .values()
                    .filter(|b| self.visible_block(b) && b.project_alias == query.project_alias)
                    .collect();
                let rcas: Vec<&TelemetryDefectRcaRecord> = st
                    .defect_rcas
                    .iter()
                    .filter(|r| {
                        r.owner_id == self.owner_id && r.project_alias == query.project_alias
                    })
                    .collect();
                Ok(WorkQueueResponse::DoraMetrics(compute_dora_metrics(
                    &self.owner_id,
                    &query.project_alias,
                    &items,
                    &facts,
                    &blocks,
                    &rcas,
                )))
            }
            WorkQueueRequest::ReadTocTelemetry(query) => {
                query.validate()?;
                let st = self.state.lock().expect("memory work queue mutex");
                let items: Vec<&WorkItemRecord> = st
                    .work_items
                    .values()
                    .filter(|w| self.visible_item(w) && w.project_alias == query.project_alias)
                    .collect();
                let blocks: Vec<&TransitionBlockDecision> = st
                    .block_decisions
                    .values()
                    .filter(|b| self.visible_block(b) && b.project_alias == query.project_alias)
                    .collect();
                let rcas: Vec<&TelemetryDefectRcaRecord> = st
                    .defect_rcas
                    .iter()
                    .filter(|r| {
                        r.owner_id == self.owner_id && r.project_alias == query.project_alias
                    })
                    .collect();
                Ok(WorkQueueResponse::TocTelemetry(compute_toc_telemetry(
                    &self.owner_id,
                    &query.project_alias,
                    &items,
                    &blocks,
                    &rcas,
                    query.include_resolved_gates,
                    query.now_unix_ms,
                )))
            }
        }
    }
}

/// Helper to query whether two work items share any dependency edge in tests.
pub fn dependency_targets(edges: &[WorkDependencyEdge]) -> BTreeSet<Uuid> {
    edges.iter().map(|e| e.depends_on_work_item_id).collect()
}
