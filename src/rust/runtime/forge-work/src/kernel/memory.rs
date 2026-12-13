//! Deterministic in-memory `IoClient` implementation of the FSM Event-Store Kernel.

use super::fsm::{evaluate_start, evaluate_transition, TransitionAction, TransitionCommand};
use super::port::{ClaimSpec, CommittedEvent, KernelStoreRequest, KernelStoreResponse};
use super::stage1_evidence::{Stage1EvidenceAppendInput, Stage1EvidenceRule};
use super::types::{
    ArtifactBlob, KernelError, OrchestrationHead, OrchestrationStatus, OutboxRecord, OutboxWakeup,
    SubEventPayload, SubEventRecord, VisibilityBoundary,
};
use forge_core::io_client::IoClient;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[path = "memory_stage1.rs"]
mod memory_stage1;
use memory_stage1::{
    MemoryCapabilityGrant, MemoryPrincipal, MemorySessionBinding, MemoryStage1Attestation,
    MemoryWorkItemBinding,
};

const MAX_OUTBOX_BATCH: usize = 256;

#[derive(Default)]
struct Backing {
    orchestrations: BTreeMap<Uuid, OrchestrationHead>,
    events: BTreeMap<Uuid, Vec<SubEventRecord>>,
    artifacts: BTreeMap<String, ArtifactBlob>,
    outbox: Vec<OutboxRecord>,
    next_outbox_seq: i64,
    frozen_policies: BTreeMap<String, (String, Value)>,
    principals: BTreeMap<String, MemoryPrincipal>,
    capability_grants: Vec<MemoryCapabilityGrant>,
    session_bindings: BTreeMap<String, MemorySessionBinding>,
    stage1_attestations: Vec<MemoryStage1Attestation>,
    work_items: BTreeMap<Uuid, MemoryWorkItemBinding>,
}

/// Thread-safe in-memory `IoClient` honoring identical CAS, idempotency, and RLS rules as Postgres.
#[derive(Clone)]
pub struct MemoryKernelStore {
    owner_id: String,
    visibility_boundary: VisibilityBoundary,
    session_role: Option<String>,
    backing: Arc<Mutex<Backing>>,
}

impl MemoryKernelStore {
    pub fn new(owner_id: impl Into<String>, visibility_boundary: VisibilityBoundary) -> Self {
        Self {
            owner_id: owner_id.into(),
            visibility_boundary,
            session_role: None,
            backing: Arc::new(Mutex::new(Backing::default())),
        }
    }

    /// Share the same backing state under a different caller `VisibilityBoundary`.
    pub fn with_boundary(&self, visibility_boundary: VisibilityBoundary) -> Self {
        Self {
            owner_id: self.owner_id.clone(),
            visibility_boundary,
            session_role: self.session_role.clone(),
            backing: Arc::clone(&self.backing),
        }
    }

    /// Share the same underlying state under a different `owner_id` and `VisibilityBoundary`.
    pub fn with_scope(
        &self,
        owner_id: impl Into<String>,
        visibility_boundary: VisibilityBoundary,
    ) -> Self {
        Self {
            owner_id: owner_id.into(),
            visibility_boundary,
            session_role: self.session_role.clone(),
            backing: Arc::clone(&self.backing),
        }
    }

    /// Share the same backing state under a specific authenticated DB session role (`session_user`).
    pub fn with_session_role(&self, db_role: impl Into<String>) -> Self {
        Self {
            owner_id: self.owner_id.clone(),
            visibility_boundary: self.visibility_boundary,
            session_role: Some(db_role.into()),
            backing: Arc::clone(&self.backing),
        }
    }

    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }

    pub const fn visibility_boundary(&self) -> VisibilityBoundary {
        self.visibility_boundary
    }

    fn can_see(&self, head: &OrchestrationHead) -> bool {
        head.owner_id == self.owner_id
            && self
                .visibility_boundary
                .can_observe(head.visibility_boundary)
    }

    fn can_see_outbox(
        &self,
        orchestrations: &BTreeMap<Uuid, OrchestrationHead>,
        row: &OutboxRecord,
    ) -> bool {
        row.owner_id == self.owner_id
            && orchestrations
                .get(&row.correlation_id)
                .is_some_and(|head| self.can_see(head))
    }

    fn can_see_artifact(&self, backing: &Backing, sha256: &str) -> bool {
        backing.events.iter().any(|(corr_id, list)| {
            backing
                .orchestrations
                .get(corr_id)
                .is_some_and(|head| self.can_see(head))
                && list
                    .iter()
                    .any(|ev| ev.artifact_sha256.as_deref() == Some(sha256))
        })
    }

    fn validate_artifact_binding(
        referenced_sha: Option<&str>,
        supplied: Option<&ArtifactBlob>,
    ) -> Result<(), KernelError> {
        if let Some(art) = supplied {
            art.validate()?;
            if let Some(digest) = referenced_sha {
                if art.sha256 != digest {
                    return Err(KernelError::Validation(format!(
                        "supplied artifact sha256 `{}` does not match command artifact_sha256 `{digest}`",
                        art.sha256
                    )));
                }
            }
        }
        Ok(())
    }

    fn verify_artifact_entitlement(
        &self,
        backing: &Backing,
        referenced_sha: Option<&str>,
        supplied: Option<&ArtifactBlob>,
    ) -> Result<(), KernelError> {
        Self::validate_artifact_binding(referenced_sha, supplied)?;
        if let Some(digest) = referenced_sha {
            if supplied.is_none() && !self.can_see_artifact(backing, digest) {
                return Err(KernelError::Unauthorized(format!(
                    "caller ({}, {}) is not entitled to reference artifact `{digest}` without supplying matching bytes",
                    self.owner_id,
                    self.visibility_boundary.as_str()
                )));
            }
        }
        Ok(())
    }

    fn claim_matches_event(spec: &ClaimSpec, existing: &SubEventRecord) -> bool {
        existing.idempotency_key == spec.idempotency_key
            && matches!(
                &existing.payload,
                SubEventPayload::StageLeased {
                    queue,
                    holder,
                    lease_token,
                    ..
                } if queue == &spec.queue
                    && holder == &spec.holder
                    && *lease_token == spec.lease_token
            )
    }

    fn claim_lease_still_active(head: &OrchestrationHead, spec: &ClaimSpec) -> bool {
        head.status == OrchestrationStatus::Leased
            && head.assigned_queue.as_deref() == Some(spec.queue.as_str())
            && head.lease_holder.as_deref() == Some(spec.holder.as_str())
            && head.lease_token == Some(spec.lease_token)
            && head
                .lease_expires_at_ms
                .is_some_and(|exp| exp > spec.now_unix_ms)
    }

    fn check_write_scope(
        &self,
        owner_id: &str,
        row_boundary: VisibilityBoundary,
    ) -> Result<(), KernelError> {
        if owner_id != self.owner_id || !self.visibility_boundary.can_observe(row_boundary) {
            return Err(KernelError::Unauthorized(format!(
                "caller ({}, {}) cannot write ({owner_id}, {})",
                self.owner_id,
                self.visibility_boundary.as_str(),
                row_boundary.as_str()
            )));
        }
        Ok(())
    }

    fn enqueue_outbox(
        backing: &mut Backing,
        owner_id: &str,
        correlation_id: Uuid,
        sub_event_id: Uuid,
        wakeup: &OutboxWakeup,
        now_unix_ms: i64,
    ) {
        backing.next_outbox_seq += 1;
        backing.outbox.push(OutboxRecord {
            outbox_seq: backing.next_outbox_seq,
            owner_id: owner_id.to_string(),
            correlation_id,
            sub_event_id,
            stream_name: wakeup.stream_name.clone(),
            subject: wakeup.subject.clone(),
            payload: wakeup.payload.clone(),
            relay_session: None,
            reserved_until_ms: None,
            confirmed_at_ms: None,
            created_at_ms: now_unix_ms,
        });
    }

    fn apply_claim_locked(
        guard: &mut Backing,
        chosen_id: Uuid,
        spec: ClaimSpec,
    ) -> Result<KernelStoreResponse, KernelError> {
        let current = guard.orchestrations[&chosen_id].clone();
        if let Some(existing) = guard
            .events
            .get(&chosen_id)
            .and_then(|list| {
                list.iter()
                    .find(|e| e.idempotency_key == spec.idempotency_key)
            })
            .cloned()
        {
            if !Self::claim_matches_event(&spec, &existing) {
                return Err(KernelError::Conflict(format!(
                    "claim idempotency_key `{}` already committed for a different event",
                    spec.idempotency_key
                )));
            }
            if !Self::claim_lease_still_active(&current, &spec) {
                return Err(KernelError::Conflict(format!(
                    "claim `{}` for orchestration `{}` is expired or superseded",
                    spec.idempotency_key, current.correlation_id
                )));
            }
            return Ok(KernelStoreResponse::Claimed(Some(CommittedEvent {
                head: current,
                event: existing,
                replayed: true,
            })));
        }

        let cmd = TransitionCommand {
            sub_event_id: spec.sub_event_id,
            node_name: spec.node_name,
            actor_id: spec.holder.clone(),
            idempotency_key: spec.idempotency_key,
            causation_ids: Vec::new(),
            artifact_sha256: None,
            action: TransitionAction::AcquireLease {
                stage: current.current_stage.clone(),
                queue: spec.queue,
                holder: spec.holder,
                lease_token: spec.lease_token,
                lease_ttl_secs: spec.lease_ttl_secs,
            },
        };
        let (next_head, event) = evaluate_transition(&current, &cmd, spec.now_unix_ms)?;
        if guard
            .events
            .values()
            .any(|list| list.iter().any(|ev| ev.sub_event_id == event.sub_event_id))
        {
            return Err(KernelError::Conflict(format!(
                "sub_event_id `{}` already committed",
                event.sub_event_id
            )));
        }
        guard.orchestrations.insert(chosen_id, next_head.clone());
        guard
            .events
            .entry(chosen_id)
            .or_default()
            .push(event.clone());
        Ok(KernelStoreResponse::Claimed(Some(CommittedEvent {
            head: next_head,
            event,
            replayed: false,
        })))
    }

    fn execute_claim(&self, spec: ClaimSpec) -> Result<KernelStoreResponse, KernelError> {
        let mut guard = self
            .backing
            .lock()
            .map_err(|_| KernelError::Store("memory kernel lock poisoned".into()))?;

        // First check if this exact claim sub_event_id already committed in the caller's visible
        // scope (matching Postgres RLS on forge_kernel.sub_events) so lost-claim retries recover
        // deterministically before lease expiry without double-claiming another candidate.
        if let Some((head, existing)) = guard.events.iter().find_map(|(corr_id, list)| {
            let head = guard
                .orchestrations
                .get(corr_id)
                .filter(|h| self.can_see(h))?;
            list.iter()
                .find(|ev| ev.sub_event_id == spec.sub_event_id)
                .map(|ev| (head.clone(), ev.clone()))
        }) {
            if !Self::claim_matches_event(&spec, &existing) {
                return Err(KernelError::Conflict(format!(
                    "sub_event_id `{}` already committed for a different event",
                    spec.sub_event_id
                )));
            }
            if !Self::claim_lease_still_active(&head, &spec) {
                return Err(KernelError::Conflict(format!(
                    "claim `{}` for orchestration `{}` is expired or superseded",
                    spec.idempotency_key, head.correlation_id
                )));
            }
            return Ok(KernelStoreResponse::Claimed(Some(CommittedEvent {
                head,
                event: existing,
                replayed: true,
            })));
        }

        let is_same_active_lease = |h: &OrchestrationHead| {
            h.status == OrchestrationStatus::Leased
                && h.lease_holder.as_deref() == Some(spec.holder.as_str())
                && h.lease_token == Some(spec.lease_token)
        };

        let mut candidates: Vec<Uuid> = guard
            .orchestrations
            .values()
            .filter(|h| {
                self.can_see(h)
                    && h.assigned_queue.as_deref() == Some(spec.queue.as_str())
                    && (is_same_active_lease(h)
                        || h.status == OrchestrationStatus::Queued
                        || (h.status == OrchestrationStatus::Leased
                            && h.lease_expires_at_ms
                                .is_some_and(|exp| exp <= spec.now_unix_ms)))
            })
            .map(|h| h.correlation_id)
            .collect();
        candidates.sort_by(|a, b| {
            let ha = &guard.orchestrations[a];
            let hb = &guard.orchestrations[b];
            (!is_same_active_lease(ha))
                .cmp(&(!is_same_active_lease(hb)))
                .then_with(|| ha.updated_at_ms.cmp(&hb.updated_at_ms))
                .then_with(|| ha.correlation_id.cmp(&hb.correlation_id))
        });

        let Some(chosen_id) = candidates.first().copied() else {
            return Ok(KernelStoreResponse::Claimed(None));
        };
        Self::apply_claim_locked(&mut guard, chosen_id, spec)
    }

    fn execute_claim_by_id(
        &self,
        correlation_id: Uuid,
        spec: ClaimSpec,
    ) -> Result<KernelStoreResponse, KernelError> {
        let mut guard = self
            .backing
            .lock()
            .map_err(|_| KernelError::Store("memory kernel lock poisoned".into()))?;
        let exists_and_visible = guard
            .orchestrations
            .get(&correlation_id)
            .is_some_and(|h| self.can_see(h));
        if !exists_and_visible {
            return Err(KernelError::NotFound(format!(
                "orchestration `{correlation_id}` not found"
            )));
        }
        Self::apply_claim_locked(&mut guard, correlation_id, spec)
    }

    fn execute_renew_lease(
        &self,
        correlation_id: Uuid,
        lease_token: Uuid,
        lease_ttl_secs: u64,
        now_unix_ms: i64,
    ) -> Result<KernelStoreResponse, KernelError> {
        if !(1..=86_400).contains(&lease_ttl_secs) {
            return Err(KernelError::Validation(
                "lease_ttl_secs must be between 1 and 86400 seconds".into(),
            ));
        }
        let ttl_ms = i64::try_from(lease_ttl_secs)
            .map_err(|_| KernelError::Validation("lease ttl overflow".into()))?
            .saturating_mul(1000);
        let mut guard = self
            .backing
            .lock()
            .map_err(|_| KernelError::Store("memory kernel lock poisoned".into()))?;
        let Some(head) = guard.orchestrations.get_mut(&correlation_id) else {
            return Ok(KernelStoreResponse::LeaseRenewed(None));
        };
        let Some(current_exp) = head.lease_expires_at_ms else {
            return Ok(KernelStoreResponse::LeaseRenewed(None));
        };
        if !self.can_see(head)
            || head.status != OrchestrationStatus::Leased
            || head.lease_token != Some(lease_token)
            || current_exp <= now_unix_ms.max(head.updated_at_ms)
        {
            return Ok(KernelStoreResponse::LeaseRenewed(None));
        }
        let next_exp = now_unix_ms.saturating_add(ttl_ms);
        head.lease_expires_at_ms = Some(current_exp.max(next_exp));
        head.updated_at_ms = head.updated_at_ms.max(now_unix_ms);
        Ok(KernelStoreResponse::LeaseRenewed(Some(head.clone())))
    }
}

impl IoClient for MemoryKernelStore {
    type Request = KernelStoreRequest;
    type Response = KernelStoreResponse;
    type Error = KernelError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            KernelStoreRequest::Start {
                command,
                artifact,
                wakeup,
                now_unix_ms,
            } => {
                self.check_write_scope(&command.owner_id, command.visibility_boundary)?;
                Self::validate_artifact_binding(
                    command.artifact_sha256.as_deref(),
                    artifact.as_ref(),
                )?;
                if let Some(w) = &wakeup {
                    super::relay::validate_outbox_delivery(command.sub_event_id, w)?;
                }
                let mut guard = self
                    .backing
                    .lock()
                    .map_err(|_| KernelError::Store("memory kernel lock poisoned".into()))?;
                if let Some(parent_id) = command.parent_correlation_id {
                    let parent_ok = guard
                        .orchestrations
                        .get(&parent_id)
                        .is_some_and(|p| self.can_see(p));
                    if !parent_ok {
                        return Err(KernelError::NotFound(format!(
                            "parent orchestration `{parent_id}` not visible"
                        )));
                    }
                }
                if let Some(existing_head) = guard.orchestrations.get(&command.correlation_id) {
                    if !self.can_see(existing_head) {
                        return Err(KernelError::Conflict(format!(
                            "orchestration `{}` already exists",
                            command.correlation_id
                        )));
                    }
                    if let Some(first) = guard
                        .events
                        .get(&command.correlation_id)
                        .and_then(|ev| ev.first())
                        .filter(|e| e.idempotency_key == command.idempotency_key)
                        .cloned()
                    {
                        return Ok(KernelStoreResponse::Committed(CommittedEvent {
                            head: existing_head.clone(),
                            event: first,
                            replayed: true,
                        }));
                    }
                    return Err(KernelError::Conflict(format!(
                        "orchestration `{}` already exists with a different idempotency_key",
                        command.correlation_id
                    )));
                }

                let (head, event) = evaluate_start(&command, now_unix_ms)?;
                self.verify_artifact_entitlement(
                    &guard,
                    event.artifact_sha256.as_deref(),
                    artifact.as_ref(),
                )?;
                if let Some(art) = artifact {
                    guard.artifacts.entry(art.sha256.clone()).or_insert(art);
                }
                guard
                    .orchestrations
                    .insert(command.correlation_id, head.clone());
                guard
                    .events
                    .insert(command.correlation_id, vec![event.clone()]);
                if let Some(w) = &wakeup {
                    Self::enqueue_outbox(
                        &mut guard,
                        &head.owner_id,
                        head.correlation_id,
                        event.sub_event_id,
                        w,
                        now_unix_ms,
                    );
                }
                Ok(KernelStoreResponse::Committed(CommittedEvent {
                    head,
                    event,
                    replayed: false,
                }))
            }
            KernelStoreRequest::ClaimNext(spec) => self.execute_claim(spec),
            KernelStoreRequest::ClaimById {
                correlation_id,
                spec,
            } => self.execute_claim_by_id(correlation_id, spec),
            KernelStoreRequest::RenewLease {
                correlation_id,
                lease_token,
                lease_ttl_secs,
                now_unix_ms,
            } => self.execute_renew_lease(correlation_id, lease_token, lease_ttl_secs, now_unix_ms),
            KernelStoreRequest::Transition {
                correlation_id,
                expected_version,
                expected_last_seq,
                command,
                artifact,
                wakeup,
                now_unix_ms,
            } => {
                Self::validate_artifact_binding(
                    command.artifact_sha256.as_deref(),
                    artifact.as_ref(),
                )?;
                if let Some(w) = &wakeup {
                    super::relay::validate_outbox_delivery(command.sub_event_id, w)?;
                }
                if let TransitionAction::RecordStageOneEvidence {
                    stage,
                    locator,
                    evidence_rule,
                    suite,
                    execution_profile,
                    policy_version,
                    candidate_tree_sha,
                } = &command.action
                {
                    let art = artifact.ok_or_else(|| {
                        KernelError::Validation(
                            "Stage-1 evidence transition requires matching artifact bytes".into(),
                        )
                    })?;
                    let rule = Stage1EvidenceRule::parse(evidence_rule)?;
                    let input = Stage1EvidenceAppendInput {
                        correlation_id,
                        expected_version,
                        expected_last_seq,
                        sub_event_id: command.sub_event_id,
                        node_name: command.node_name.clone(),
                        claimed_actor_id: Some(command.actor_id.clone()),
                        idempotency_key: command.idempotency_key.clone(),
                        causation_ids: command.causation_ids.clone(),
                        stage: stage.clone(),
                        locator: locator.clone(),
                        evidence_rule: rule,
                        suite: suite.clone(),
                        execution_profile: execution_profile.clone(),
                        policy_version: policy_version.clone(),
                        candidate_tree_sha: candidate_tree_sha.clone(),
                        artifact: art,
                        now_unix_ms,
                    };
                    let committed =
                        self.append_stage1_evidence_committed(&input, wakeup.as_ref())?;
                    return Ok(KernelStoreResponse::Committed(committed));
                }

                let mut guard = self
                    .backing
                    .lock()
                    .map_err(|_| KernelError::Store("memory kernel lock poisoned".into()))?;
                self.check_actor_not_reserved(&guard, &command.actor_id)?;
                let current = guard
                    .orchestrations
                    .get(&correlation_id)
                    .filter(|h| self.can_see(h))
                    .cloned()
                    .ok_or_else(|| {
                        KernelError::NotFound(format!("orchestration `{correlation_id}` not found"))
                    })?;

                if let Some(existing) = guard
                    .events
                    .get(&correlation_id)
                    .and_then(|list| {
                        list.iter()
                            .find(|e| e.idempotency_key == command.idempotency_key)
                    })
                    .cloned()
                {
                    return Ok(KernelStoreResponse::Committed(CommittedEvent {
                        head: current,
                        event: existing,
                        replayed: true,
                    }));
                }

                if current.version != expected_version || current.last_seq != expected_last_seq {
                    return Err(KernelError::Conflict(format!(
                        "stale CAS version on `{correlation_id}` (v{expected_version})",
                    )));
                }

                let (next_head, event) = evaluate_transition(&current, &command, now_unix_ms)?;
                self.verify_artifact_entitlement(
                    &guard,
                    event.artifact_sha256.as_deref(),
                    artifact.as_ref(),
                )?;
                if let Some(art) = artifact {
                    guard.artifacts.entry(art.sha256.clone()).or_insert(art);
                }
                guard
                    .orchestrations
                    .insert(correlation_id, next_head.clone());
                guard
                    .events
                    .entry(correlation_id)
                    .or_default()
                    .push(event.clone());
                if let Some(w) = &wakeup {
                    Self::enqueue_outbox(
                        &mut guard,
                        &next_head.owner_id,
                        correlation_id,
                        event.sub_event_id,
                        w,
                        now_unix_ms,
                    );
                }
                Ok(KernelStoreResponse::Committed(CommittedEvent {
                    head: next_head,
                    event,
                    replayed: false,
                }))
            }
            KernelStoreRequest::LoadTimeline {
                correlation_id,
                after_seq,
            } => {
                let guard = self
                    .backing
                    .lock()
                    .map_err(|_| KernelError::Store("memory kernel lock poisoned".into()))?;
                let head = guard
                    .orchestrations
                    .get(&correlation_id)
                    .filter(|h| self.can_see(h))
                    .cloned()
                    .ok_or_else(|| {
                        KernelError::NotFound(format!("orchestration `{correlation_id}` not found"))
                    })?;
                let events = guard
                    .events
                    .get(&correlation_id)
                    .map(|list| list.iter().filter(|e| e.seq > after_seq).cloned().collect())
                    .unwrap_or_default();
                Ok(KernelStoreResponse::Timeline { head, events })
            }
            KernelStoreRequest::ListChildren {
                parent_correlation_id,
            } => {
                let guard = self
                    .backing
                    .lock()
                    .map_err(|_| KernelError::Store("memory kernel lock poisoned".into()))?;
                let mut children: Vec<OrchestrationHead> = guard
                    .orchestrations
                    .values()
                    .filter(|h| {
                        self.can_see(h) && h.parent_correlation_id == Some(parent_correlation_id)
                    })
                    .cloned()
                    .collect();
                children.sort_by(|a, b| {
                    a.created_at_ms
                        .cmp(&b.created_at_ms)
                        .then_with(|| a.correlation_id.cmp(&b.correlation_id))
                });
                Ok(KernelStoreResponse::Children(children))
            }
            KernelStoreRequest::StoreArtifact(artifact) => {
                artifact.validate()?;
                let sha = artifact.sha256.clone();
                let mut guard = self
                    .backing
                    .lock()
                    .map_err(|_| KernelError::Store("memory kernel lock poisoned".into()))?;
                guard.artifacts.entry(sha.clone()).or_insert(artifact);
                Ok(KernelStoreResponse::ArtifactStored { sha256: sha })
            }
            KernelStoreRequest::LoadArtifact { sha256 } => {
                let guard = self
                    .backing
                    .lock()
                    .map_err(|_| KernelError::Store("memory kernel lock poisoned".into()))?;
                let loaded = if self.can_see_artifact(&guard, &sha256) {
                    guard.artifacts.get(&sha256).cloned()
                } else {
                    None
                };
                Ok(KernelStoreResponse::ArtifactLoaded(loaded))
            }
            KernelStoreRequest::ReserveOutbox {
                relay_session,
                limit,
                lease_ttl_secs,
                now_unix_ms,
            } => {
                if !(1..=MAX_OUTBOX_BATCH).contains(&limit) {
                    return Err(KernelError::Validation(format!(
                        "outbox batch limit must be 1..={MAX_OUTBOX_BATCH}"
                    )));
                }
                let ttl_ms = i64::try_from(lease_ttl_secs)
                    .unwrap_or(30)
                    .saturating_mul(1000);
                let reserved_until = now_unix_ms.saturating_add(ttl_ms);
                let mut guard = self
                    .backing
                    .lock()
                    .map_err(|_| KernelError::Store("memory kernel lock poisoned".into()))?;
                let backing = &mut *guard;
                let mut reserved = Vec::new();
                for row in &mut backing.outbox {
                    if !self.can_see_outbox(&backing.orchestrations, row)
                        || row.confirmed_at_ms.is_some()
                    {
                        continue;
                    }
                    let available = row.reserved_until_ms.is_none_or(|exp| exp <= now_unix_ms)
                        || row.relay_session == Some(relay_session);
                    if available {
                        row.relay_session = Some(relay_session);
                        row.reserved_until_ms = Some(reserved_until);
                        reserved.push(row.clone());
                        if reserved.len() == limit {
                            break;
                        }
                    }
                }
                Ok(KernelStoreResponse::OutboxReserved(reserved))
            }
            KernelStoreRequest::ConfirmOutbox {
                relay_session,
                outbox_seqs,
                now_unix_ms,
            } => {
                let mut guard = self
                    .backing
                    .lock()
                    .map_err(|_| KernelError::Store("memory kernel lock poisoned".into()))?;
                let backing = &mut *guard;
                let mut confirmed_count = 0usize;
                for row in &mut backing.outbox {
                    if self.can_see_outbox(&backing.orchestrations, row)
                        && row.confirmed_at_ms.is_none()
                        && row.relay_session == Some(relay_session)
                        && outbox_seqs.contains(&row.outbox_seq)
                    {
                        row.confirmed_at_ms = Some(now_unix_ms);
                        confirmed_count += 1;
                    }
                }
                Ok(KernelStoreResponse::OutboxConfirmed { confirmed_count })
            }
            KernelStoreRequest::PruneOutbox { limit } => {
                if !(1..=MAX_OUTBOX_BATCH).contains(&limit) {
                    return Err(KernelError::Validation(format!(
                        "outbox prune limit must be 1..={MAX_OUTBOX_BATCH}"
                    )));
                }
                let mut guard = self
                    .backing
                    .lock()
                    .map_err(|_| KernelError::Store("memory kernel lock poisoned".into()))?;
                let backing = &mut *guard;
                let orchestrations = &backing.orchestrations;
                let mut pruned_count = 0usize;
                backing.outbox.retain(|row| {
                    if pruned_count < limit
                        && self.can_see_outbox(orchestrations, row)
                        && row.confirmed_at_ms.is_some()
                    {
                        pruned_count += 1;
                        false
                    } else {
                        true
                    }
                });
                Ok(KernelStoreResponse::OutboxPruned { pruned_count })
            }
        }
    }
}
