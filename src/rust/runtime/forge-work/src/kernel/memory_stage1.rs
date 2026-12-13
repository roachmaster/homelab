//! In-memory mirror of migration 0092's authenticated Stage-1 evidence authority
//! (`principal_session_bindings`, `stage1_evidence_attestations`, `append_stage1_evidence`,
//! and guardian `EvidenceResolver`).

use super::{Backing, MemoryKernelStore};
use crate::branch_guardian::feature_merge::{
    EvidenceResolver, FeatureMergePolicy, ResolvedArtifact,
};
use crate::branch_guardian::GuardianError;
use crate::event_delivery::{StageOneArtifactRef, WorkspacePrReady};
use crate::kernel::fsm::{evaluate_transition, TransitionAction, TransitionCommand};
use crate::kernel::port::CommittedEvent;
use crate::kernel::stage1_evidence::{
    frozen_feature_merge_policy_json, is_excluded_shared_db_role,
    parse_frozen_feature_merge_policy, Stage1EvidenceAppendInput, Stage1EvidenceReceipt,
    Stage1EvidenceRule, MAX_STAGE1_REPORT_BYTES, STAGE1_EVIDENCE_NODE_KIND,
    STAGE1_FEATURE_MERGE_POLICY_KIND, STAGE1_VERIFY_CAPABILITY,
};
use crate::kernel::types::{KernelError, OutboxWakeup, VisibilityBoundary};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub(super) struct MemoryPrincipal {
    pub(super) owner_id: String,
    pub(super) visibility_boundary: VisibilityBoundary,
    pub(super) active: bool,
}

#[derive(Clone, Debug)]
pub(super) struct MemoryCapabilityGrant {
    pub(super) principal_id: String,
    pub(super) owner_id: String,
    pub(super) project_alias: String,
    pub(super) capability: String,
    pub(super) visibility_boundary: VisibilityBoundary,
    pub(super) revoked: bool,
}

#[derive(Clone, Debug)]
pub(super) struct MemorySessionBinding {
    pub(super) db_role: String,
    pub(super) principal_id: String,
    pub(super) owner_id: String,
    pub(super) visibility_boundary: VisibilityBoundary,
    pub(super) active: bool,
}

#[derive(Clone, Debug)]
pub(super) struct MemoryStage1Attestation {
    pub(super) sub_event_id: Uuid,
    pub(super) correlation_id: Uuid,
    pub(super) seq: i64,
    pub(super) owner_id: String,
    pub(super) project_alias: String,
    pub(super) visibility_boundary: VisibilityBoundary,
    pub(super) locator: String,
    pub(super) artifact_sha256: String,
    pub(super) policy_digest: String,
    pub(super) policy_version: String,
    pub(super) evidence_rule: Stage1EvidenceRule,
    pub(super) suite: String,
    pub(super) execution_profile: String,
    pub(super) candidate_tree_sha: String,
    pub(super) authenticated_db_role: String,
    pub(super) authenticated_principal: String,
}

#[derive(Clone, Debug)]
pub(super) struct MemoryWorkItemBinding {
    pub(super) owner_id: String,
    pub(super) project_alias: String,
    pub(super) owner_agent: String,
    pub(super) candidate_tree_sha: String,
    pub(super) correlation_id: Uuid,
    pub(super) policy_digest: String,
}

impl MemoryKernelStore {
    pub fn enroll_principal(
        &self,
        principal_id: impl Into<String>,
        owner_id: impl Into<String>,
        visibility_boundary: VisibilityBoundary,
        active: bool,
    ) {
        let mut guard = self.backing.lock().expect("memory kernel lock");
        guard.principals.insert(
            principal_id.into(),
            MemoryPrincipal {
                owner_id: owner_id.into(),
                visibility_boundary,
                active,
            },
        );
    }

    pub fn grant_capability(
        &self,
        principal_id: impl Into<String>,
        owner_id: impl Into<String>,
        project_alias: impl Into<String>,
        capability: impl Into<String>,
        visibility_boundary: VisibilityBoundary,
    ) {
        let principal_id = principal_id.into();
        let owner_id = owner_id.into();
        let project_alias = project_alias.into();
        let capability = capability.into();
        let mut guard = self.backing.lock().expect("memory kernel lock");
        if let Some(existing) = guard.capability_grants.iter_mut().find(|g| {
            g.principal_id == principal_id
                && g.owner_id == owner_id
                && g.project_alias == project_alias
                && g.capability == capability
        }) {
            existing.visibility_boundary = visibility_boundary;
            existing.revoked = false;
            return;
        }
        guard.capability_grants.push(MemoryCapabilityGrant {
            principal_id,
            owner_id,
            project_alias,
            capability,
            visibility_boundary,
            revoked: false,
        });
    }

    pub fn revoke_capability(
        &self,
        principal_id: &str,
        owner_id: &str,
        project_alias: &str,
        capability: &str,
    ) {
        let mut guard = self.backing.lock().expect("memory kernel lock");
        for g in &mut guard.capability_grants {
            if g.principal_id == principal_id
                && g.owner_id == owner_id
                && g.project_alias == project_alias
                && g.capability == capability
            {
                g.revoked = true;
            }
        }
    }

    /// Mirror `forge_kernel.principal_session_bindings` constraints (1:1 bijection,
    /// shared-role exclusion, and FK to `principals`).
    pub fn bind_session_role(
        &self,
        db_role: impl Into<String>,
        principal_id: impl Into<String>,
        owner_id: impl Into<String>,
        visibility_boundary: VisibilityBoundary,
        active: bool,
    ) -> Result<(), KernelError> {
        let db_role = db_role.into();
        let principal_id = principal_id.into();
        let owner_id = owner_id.into();
        if db_role.is_empty() || db_role.len() > 63 || is_excluded_shared_db_role(&db_role) {
            return Err(KernelError::Validation(format!(
                "db_role `{db_role}` is excluded or invalid for principal_session_bindings"
            )));
        }
        let mut guard = self
            .backing
            .lock()
            .map_err(|_| KernelError::Store("memory kernel lock poisoned".into()))?;
        if !guard.principals.contains_key(&principal_id) {
            return Err(KernelError::Validation(format!(
                "principal `{principal_id}` must exist before binding session role"
            )));
        }
        if guard
            .session_bindings
            .values()
            .any(|b| b.principal_id == principal_id && b.db_role != db_role)
        {
            return Err(KernelError::Conflict(format!(
                "principal `{principal_id}` is already bound to another db_role"
            )));
        }
        guard.session_bindings.insert(
            db_role.clone(),
            MemorySessionBinding {
                db_role,
                principal_id,
                owner_id,
                visibility_boundary,
                active,
            },
        );
        Ok(())
    }

    pub fn freeze_feature_merge_policy(
        &self,
        policy: &FeatureMergePolicy,
    ) -> Result<String, KernelError> {
        let (digest, spec) = frozen_feature_merge_policy_json(policy)?;
        let mut guard = self
            .backing
            .lock()
            .map_err(|_| KernelError::Store("memory kernel lock poisoned".into()))?;
        guard
            .frozen_policies
            .entry(digest.clone())
            .or_insert_with(|| (STAGE1_FEATURE_MERGE_POLICY_KIND.to_string(), spec));
        Ok(digest)
    }

    pub fn load_frozen_feature_merge_policy(
        &self,
        policy_digest: &str,
    ) -> Result<Option<FeatureMergePolicy>, KernelError> {
        let guard = self
            .backing
            .lock()
            .map_err(|_| KernelError::Store("memory kernel lock poisoned".into()))?;
        match guard.frozen_policies.get(policy_digest) {
            None => Ok(None),
            Some((kind, spec)) => parse_frozen_feature_merge_policy(kind, spec).map(Some),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn bind_work_item(
        &self,
        work_item_id: Uuid,
        owner_id: impl Into<String>,
        project_alias: impl Into<String>,
        owner_agent: impl Into<String>,
        candidate_tree_sha: impl Into<String>,
        correlation_id: Uuid,
        policy_digest: impl Into<String>,
    ) {
        let mut guard = self.backing.lock().expect("memory kernel lock");
        guard.work_items.insert(
            work_item_id,
            MemoryWorkItemBinding {
                owner_id: owner_id.into(),
                project_alias: project_alias.into(),
                owner_agent: owner_agent.into(),
                candidate_tree_sha: candidate_tree_sha.into(),
                correlation_id,
                policy_digest: policy_digest.into(),
            },
        );
    }

    pub(super) fn check_actor_not_reserved(
        &self,
        backing: &Backing,
        actor_id: &str,
    ) -> Result<(), KernelError> {
        if let Some(binding) = backing.session_bindings.values().find(|b| {
            b.principal_id == actor_id
                && b.active
                && b.owner_id == self.owner_id
                && self.visibility_boundary.can_observe(b.visibility_boundary)
        }) {
            if self.session_role.as_deref() != Some(binding.db_role.as_str()) {
                return Err(KernelError::Unauthorized(format!(
                    "actor_id `{actor_id}` is exclusively bound to session role `{}`",
                    binding.db_role
                )));
            }
        }
        Ok(())
    }

    /// Mirror `forge_kernel.append_stage1_evidence(...)` atomically with zero partial state on error.
    pub fn append_stage1_evidence(
        &self,
        input: &Stage1EvidenceAppendInput,
    ) -> Result<Stage1EvidenceReceipt, KernelError> {
        let committed = self.append_stage1_evidence_committed(input, None)?;
        let db_role = self.session_role.clone().unwrap_or_default();
        Ok(Stage1EvidenceReceipt {
            correlation_id: committed.head.correlation_id,
            version: committed.head.version,
            seq: committed.event.seq,
            sub_event_id: committed.event.sub_event_id,
            authenticated_principal: committed.event.actor_id,
            authenticated_db_role: db_role,
            policy_digest: committed.head.policy_digest.unwrap_or_default(),
            artifact_sha256: input.artifact.sha256.clone(),
        })
    }

    pub(super) fn append_stage1_evidence_committed(
        &self,
        input: &Stage1EvidenceAppendInput,
        wakeup: Option<&OutboxWakeup>,
    ) -> Result<CommittedEvent, KernelError> {
        input.validate()?;
        if let Some(w) = wakeup {
            crate::kernel::relay::validate_outbox_delivery(input.sub_event_id, w)?;
        }
        let session_role = self.session_role.as_deref().ok_or_else(|| {
            KernelError::Unauthorized(
                "Stage-1 evidence append requires an authenticated non-shared DB session role"
                    .into(),
            )
        })?;
        if is_excluded_shared_db_role(session_role) {
            return Err(KernelError::Unauthorized(format!(
                "shared DB role `{session_role}` cannot append Stage-1 evidence"
            )));
        }

        let mut guard = self
            .backing
            .lock()
            .map_err(|_| KernelError::Store("memory kernel lock poisoned".into()))?;

        // 1. Resolve authenticated principal strictly from session_role.
        let binding = guard
            .session_bindings
            .get(session_role)
            .filter(|b| {
                b.active
                    && b.owner_id == self.owner_id
                    && self.visibility_boundary.can_observe(b.visibility_boundary)
            })
            .cloned()
            .ok_or_else(|| {
                KernelError::Unauthorized(format!(
                    "authenticated database role `{session_role}` is not bound to an active Stage-1 verifier principal"
                ))
            })?;

        if let Some(claimed) = input.claimed_actor_id.as_deref() {
            if claimed != binding.principal_id {
                return Err(KernelError::Unauthorized(format!(
                    "supplied actor_id `{claimed}` does not match authenticated principal `{}` for session role `{session_role}`",
                    binding.principal_id
                )));
            }
        }

        // 2. Load visible non-terminal orchestration with frozen policy_digest.
        let current = guard
            .orchestrations
            .get(&input.correlation_id)
            .filter(|h| self.can_see(h))
            .cloned()
            .ok_or_else(|| {
                KernelError::Unauthorized(format!(
                    "orchestration `{}` is not visible for Stage-1 evidence append",
                    input.correlation_id
                ))
            })?;
        if current.status.is_terminal() {
            return Err(KernelError::Conflict(format!(
                "orchestration `{}` is already terminal",
                input.correlation_id
            )));
        }
        let policy_digest = current.policy_digest.clone().ok_or_else(|| {
            KernelError::Unauthorized(format!(
                "orchestration `{}` has no frozen policy_digest",
                input.correlation_id
            ))
        })?;

        // 3. Verify active principal + active ci.verify.execute capability grant.
        let principal_ok = guard
            .principals
            .get(&binding.principal_id)
            .is_some_and(|p| {
                p.active
                    && p.owner_id == current.owner_id
                    && (current.visibility_boundary == VisibilityBoundary::Internal
                        || p.visibility_boundary == VisibilityBoundary::External)
            });
        let grant_ok = guard.capability_grants.iter().any(|g| {
            g.principal_id == binding.principal_id
                && g.owner_id == current.owner_id
                && g.project_alias == current.project_alias
                && g.capability == STAGE1_VERIFY_CAPABILITY
                && !g.revoked
                && (current.visibility_boundary == VisibilityBoundary::Internal
                    || g.visibility_boundary == VisibilityBoundary::External)
        });
        if !principal_ok || !grant_ok {
            return Err(KernelError::Unauthorized(format!(
                "authenticated principal `{}` lacks active `{STAGE1_VERIFY_CAPABILITY}` grant for `{}`",
                binding.principal_id, current.project_alias
            )));
        }

        // 4. Verify entitlement under the kernel's frozen Stage-1 merge policy.
        let (policy_kind, policy_spec) =
            guard.frozen_policies.get(&policy_digest).ok_or_else(|| {
                KernelError::Unauthorized(format!("frozen policy `{policy_digest}` is missing"))
            })?;
        let policy = parse_frozen_feature_merge_policy(policy_kind, policy_spec)
            .map_err(|_| KernelError::Unauthorized("invalid frozen Stage-1 policy".into()))?;
        let rule = match input.evidence_rule {
            Stage1EvidenceRule::UnitTestRun => &policy.unit_test_run,
            Stage1EvidenceRule::ComponentTestReport => &policy.component_test_report,
        };
        if policy.version != input.policy_version
            || rule.verifier != binding.principal_id
            || rule.suite != input.suite
            || rule.execution_profile != input.execution_profile
        {
            return Err(KernelError::Unauthorized(format!(
                "authenticated principal `{}` is not entitled under frozen policy `{policy_digest}`",
                binding.principal_id
            )));
        }

        // 5. Reject replayed sub_event_id, idempotency_key, or locator+sha256 attestation.
        let sub_event_replayed = guard.events.values().any(|list| {
            list.iter().any(|ev| {
                ev.sub_event_id == input.sub_event_id
                    || (ev.correlation_id == input.correlation_id
                        && ev.idempotency_key == input.idempotency_key)
            })
        });
        let attestation_replayed = guard.stage1_attestations.iter().any(|att| {
            att.owner_id == current.owner_id
                && att.project_alias == current.project_alias
                && att.locator == input.locator
                && att.artifact_sha256 == input.artifact.sha256
        });
        if sub_event_replayed || attestation_replayed {
            return Err(KernelError::Conflict(
                "replayed Stage-1 evidence sub-event or attestation".into(),
            ));
        }

        // 6. CAS version/seq check.
        if current.version != input.expected_version || current.last_seq != input.expected_last_seq
        {
            return Err(KernelError::Conflict(format!(
                "stale CAS version/seq on `{}`",
                input.correlation_id
            )));
        }

        // 7. Evaluate transition strictly using DB-authenticated `binding.principal_id`.
        let cmd = TransitionCommand {
            sub_event_id: input.sub_event_id,
            node_name: input.node_name.clone(),
            actor_id: binding.principal_id.clone(),
            idempotency_key: input.idempotency_key.clone(),
            causation_ids: input.causation_ids.clone(),
            artifact_sha256: Some(input.artifact.sha256.clone()),
            action: TransitionAction::RecordStageOneEvidence {
                stage: input.stage.clone(),
                locator: input.locator.clone(),
                evidence_rule: input.evidence_rule.as_str().to_string(),
                suite: input.suite.clone(),
                execution_profile: input.execution_profile.clone(),
                policy_version: input.policy_version.clone(),
                candidate_tree_sha: input.candidate_tree_sha.clone(),
            },
        };
        let (next_head, event) = evaluate_transition(&current, &cmd, input.now_unix_ms)?;

        // 8. Commit atomically (all fallible checks passed above).
        guard
            .artifacts
            .entry(input.artifact.sha256.clone())
            .or_insert_with(|| input.artifact.clone());
        guard
            .orchestrations
            .insert(input.correlation_id, next_head.clone());
        guard
            .events
            .entry(input.correlation_id)
            .or_default()
            .push(event.clone());
        guard.stage1_attestations.push(MemoryStage1Attestation {
            sub_event_id: event.sub_event_id,
            correlation_id: input.correlation_id,
            seq: event.seq,
            owner_id: current.owner_id.clone(),
            project_alias: current.project_alias.clone(),
            visibility_boundary: current.visibility_boundary,
            locator: input.locator.clone(),
            artifact_sha256: input.artifact.sha256.clone(),
            policy_digest,
            policy_version: input.policy_version.clone(),
            evidence_rule: input.evidence_rule,
            suite: input.suite.clone(),
            execution_profile: input.execution_profile.clone(),
            candidate_tree_sha: input.candidate_tree_sha.clone(),
            authenticated_db_role: binding.db_role,
            authenticated_principal: binding.principal_id,
        });
        if let Some(w) = wakeup {
            Self::enqueue_outbox(
                &mut guard,
                &next_head.owner_id,
                input.correlation_id,
                event.sub_event_id,
                w,
                input.now_unix_ms,
            );
        }

        Ok(CommittedEvent {
            head: next_head,
            event,
            replayed: false,
        })
    }

    pub fn resolve_stage1_evidence_for_orchestration(
        &self,
        project_alias: &str,
        correlation_id: Uuid,
        candidate_tree_sha: &str,
        reference: &StageOneArtifactRef,
    ) -> Result<Option<ResolvedArtifact>, KernelError> {
        let guard = self
            .backing
            .lock()
            .map_err(|_| KernelError::Store("memory kernel lock poisoned".into()))?;
        Ok(self.resolve_attestation_locked(
            &guard,
            &self.owner_id,
            project_alias,
            correlation_id,
            None,
            candidate_tree_sha,
            reference,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_attestation_locked(
        &self,
        backing: &Backing,
        owner_id: &str,
        project_alias: &str,
        correlation_id: Uuid,
        required_policy_digest: Option<&str>,
        candidate_tree_sha: &str,
        reference: &StageOneArtifactRef,
    ) -> Option<ResolvedArtifact> {
        let att = backing.stage1_attestations.iter().find(|a| {
            a.owner_id == owner_id
                && a.project_alias == project_alias
                && a.correlation_id == correlation_id
                && a.candidate_tree_sha == candidate_tree_sha
                && a.locator == reference.locator
                && a.artifact_sha256 == reference.sha256
                && self.visibility_boundary.can_observe(a.visibility_boundary)
                && required_policy_digest.is_none_or(|d| a.policy_digest == d)
        })?;

        let orch = backing
            .orchestrations
            .get(&att.correlation_id)
            .filter(|o| {
                self.can_see(o)
                    && o.owner_id == att.owner_id
                    && o.project_alias == att.project_alias
                    && o.policy_digest.as_deref() == Some(att.policy_digest.as_str())
            })?;

        let _sub_event = backing.events.get(&att.correlation_id)?.iter().find(|se| {
            se.sub_event_id == att.sub_event_id
                && se.seq == att.seq
                && se.node_kind == STAGE1_EVIDENCE_NODE_KIND
                && se.actor_id == att.authenticated_principal
                && se.artifact_sha256.as_deref() == Some(att.artifact_sha256.as_str())
        })?;

        let (policy_kind, policy_spec) = backing.frozen_policies.get(&att.policy_digest)?;
        let policy = parse_frozen_feature_merge_policy(policy_kind, policy_spec).ok()?;
        let rule = match att.evidence_rule {
            Stage1EvidenceRule::UnitTestRun => &policy.unit_test_run,
            Stage1EvidenceRule::ComponentTestReport => &policy.component_test_report,
        };
        if policy.version != att.policy_version
            || rule.verifier != att.authenticated_principal
            || rule.suite != att.suite
            || rule.execution_profile != att.execution_profile
        {
            return None;
        }

        let binding = backing.session_bindings.get(&att.authenticated_db_role)?;
        if !binding.active
            || binding.principal_id != att.authenticated_principal
            || binding.owner_id != att.owner_id
            || !self
                .visibility_boundary
                .can_observe(binding.visibility_boundary)
        {
            return None;
        }

        let principal = backing.principals.get(&att.authenticated_principal)?;
        if !principal.active
            || principal.owner_id != att.owner_id
            || (orch.visibility_boundary == VisibilityBoundary::External
                && principal.visibility_boundary != VisibilityBoundary::External)
        {
            return None;
        }

        let has_grant = backing.capability_grants.iter().any(|g| {
            g.principal_id == att.authenticated_principal
                && g.owner_id == att.owner_id
                && g.project_alias == att.project_alias
                && g.capability == STAGE1_VERIFY_CAPABILITY
                && !g.revoked
                && (orch.visibility_boundary == VisibilityBoundary::Internal
                    || g.visibility_boundary == VisibilityBoundary::External)
        });
        if !has_grant {
            return None;
        }

        let blob = backing.artifacts.get(&att.artifact_sha256)?;
        if blob.body.len() > MAX_STAGE1_REPORT_BYTES
            || format!("{:x}", Sha256::digest(&blob.body)) != att.artifact_sha256
        {
            return None;
        }

        Some(ResolvedArtifact {
            authenticated_verifier: att.authenticated_principal.clone(),
            body: blob.body.clone(),
        })
    }
}

impl EvidenceResolver for MemoryKernelStore {
    fn resolve(
        &self,
        ready: &WorkspacePrReady,
        reference: &StageOneArtifactRef,
    ) -> Result<Option<ResolvedArtifact>, GuardianError> {
        if ready.validate().is_err() || ready.workspace.owner != self.owner_id {
            return Err(GuardianError::InvalidEvent);
        }
        let guard = self.backing.lock().map_err(|_| GuardianError::Port)?;
        let Some(wi) = guard.work_items.get(&ready.work_item_id) else {
            return Ok(None);
        };
        if wi.owner_id != ready.workspace.owner
            || wi.project_alias != ready.workspace.project
            || wi.owner_agent != ready.workspace.agent
            || wi.candidate_tree_sha != ready.candidate_tree_sha
        {
            return Ok(None);
        }
        Ok(self.resolve_attestation_locked(
            &guard,
            &ready.workspace.owner,
            &ready.workspace.project,
            wi.correlation_id,
            Some(&wi.policy_digest),
            &ready.candidate_tree_sha,
            reference,
        ))
    }
}
